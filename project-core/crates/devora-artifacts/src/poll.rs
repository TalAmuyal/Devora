//! One poll of a profile's due artifacts: at most two runs of the CLI, the first for the list of artifacts and every
//! due artifact's threads, the second for each thread in full that has moved since it was last read. What it finds to
//! deliver is stored in the outbox in the same write that marks its comments seen, and the caller delivers from there,
//! so a comment is found once and never lost on the way.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde_json::{json, Value};

use crate::comments::{self, Comment, ThreadSummary};
use crate::pace::unix_millis;
use crate::store::{self, Store, ThreadState, Watched};
use crate::watch::{self, Delivery};
use crate::{run, Call, Cli, ConnectorError, Outcome, LISTING_LIMIT};

/// A delivery a poll found, with where it was found, as the outbox keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub slug: String,
    pub title: String,
    pub url: String,
    pub thread: String,
    pub delivery: Delivery,
}

impl Found {
    pub fn to_json(&self) -> String {
        let comment = |comment: &Comment| {
            json!({"id": comment.id, "author_id": comment.author_id, "author": comment.author, "access": comment.access, "text": comment.text,
                   "created_at": comment.created_at, "by_user": comment.by_user, "by_claude": comment.by_claude,
                   "claude_reply": comment.claude_reply})
        };
        let delivery = match &self.delivery {
            Delivery::Agent {
                agent,
                comment: said,
                may_reply,
            } => {
                json!({"to": "agent", "agent": agent, "may_reply": may_reply, "comment": comment(said)})
            }
            Delivery::User { comment: said } => json!({"to": "user", "comment": comment(said)}),
        };
        json!({"slug": self.slug, "title": self.title, "url": self.url, "thread": self.thread, "delivery": delivery})
            .to_string()
    }

    pub fn from_json(text: &str) -> Option<Found> {
        let found: Value = serde_json::from_str(text).ok()?;
        let text = |value: &Value, name: &str| value[name].as_str().map(str::to_owned);
        let said = &found["delivery"]["comment"];
        let comment = Comment {
            id: text(said, "id")?,
            author_id: text(said, "author_id")?,
            author: text(said, "author")?,
            access: text(said, "access")?,
            text: text(said, "text")?,
            created_at: text(said, "created_at")?,
            by_user: said["by_user"].as_bool()?,
            by_claude: said["by_claude"].as_bool()?,
            claude_reply: said["claude_reply"].as_bool()?,
        };
        let delivery = match found["delivery"]["to"].as_str()? {
            "agent" => Delivery::Agent {
                agent: text(&found["delivery"], "agent")?,
                comment,
                may_reply: found["delivery"]["may_reply"].as_bool()?,
            },
            "user" => Delivery::User { comment },
            _ => return None,
        };
        Some(Found {
            slug: text(&found, "slug")?,
            title: text(&found, "title")?,
            url: text(&found, "url")?,
            thread: text(&found, "thread")?,
            delivery,
        })
    }
}

/// How a poll went.
#[derive(Debug, PartialEq, Eq)]
pub enum Polled {
    /// It read what it could: what it found is in the outbox, `read` being how many artifacts were in fact read.
    /// Artifacts whose read failed are backed off and are in `failures`, with why; `gone` are those claude.ai no
    /// longer has, which are no longer watched.
    Read {
        read: usize,
        failures: Vec<(String, String)>,
        gone: Vec<String>,
    },
    /// The reader itself doesn't work: no connector, or tools it needs are gone. Nothing was recorded.
    Broken(ConnectorError),
    /// The poll was stopped; nothing was recorded.
    Stopped,
}

const RUN_LIMIT: Duration = Duration::from_secs(180);
/// The most artifacts one poll reads, the most overdue first, so that a run stays well within its limit; the rest
/// stay due for the next poll.
const PER_POLL: usize = 20;
/// Polls in a row that must find an artifact gone before it is no longer watched, so that one odd answer can't drop
/// its followers and what was seen of it.
const GONE_POLLS: u32 = 2;

/// Reads `profile`'s artifacts that are due at `now` (Unix milliseconds), `agents` being the names of its agents.
pub fn poll(
    store: &Store,
    cli: &Cli,
    profile: &str,
    agents: &[String],
    now: u64,
    stop: &AtomicBool,
) -> Result<Polled, store::Error> {
    let mut due: Vec<Watched> = store
        .watched()?
        .into_iter()
        .filter(|watched| watched.profile == profile && watched.due_at <= now)
        .collect();
    due.sort_by_key(|watched| watched.due_at);
    due.truncate(PER_POLL);
    let mut failures = Vec::new();
    let mut gone = Vec::new();
    if due.is_empty() {
        return Ok(Polled::Read {
            read: 0,
            failures,
            gone,
        });
    }
    let calls = std::iter::once(Call::list_artifacts())
        .chain(due.iter().map(|watched| Call::read_threads(&watched.slug)))
        .collect();
    let outcomes = match run(cli, calls, RUN_LIMIT, stop) {
        Ok(outcomes) => outcomes,
        Err(error) => return failed_run(store, &due, error, now),
    };
    let listed = match &outcomes[0] {
        Outcome::Answered(text) => Listing::parse(text),
        Outcome::Refused(_) => Listing::default(),
    };

    // Each artifact's threads, and which of them need a read in full.
    let mut read = Vec::new();
    for (watched, outcome) in due.iter().zip(&outcomes[1..]) {
        // Deleted by the user, or refused and missing from the user's whole list: claude.ai no longer has it.
        if listed.complete
            && (listed.deleted.contains(&watched.slug)
                || (matches!(outcome, Outcome::Refused(_))
                    && !listed.present.contains(&watched.slug)))
        {
            if watched.missing + 1 >= GONE_POLLS {
                store.unwatch(profile, &watched.slug)?;
                gone.push(watched.slug.clone());
            } else {
                back_off(store, watched, watched.missing + 1, now)?;
                failures.push((
                    watched.slug.clone(),
                    "claude.ai seems not to have it".to_owned(),
                ));
            }
            continue;
        }
        let threads = match outcome {
            Outcome::Answered(text) => comments::parse_threads(text),
            Outcome::Refused(text) => Err(text.clone()),
        };
        match threads {
            Ok(threads) => read.push((watched, threads)),
            Err(error) => {
                back_off(store, watched, 0, now)?;
                failures.push((watched.slug.clone(), error));
            }
        }
    }
    let mut moved: Vec<(usize, ThreadSummary)> = Vec::new();
    for (index, (watched, threads)) in read.iter().enumerate() {
        for thread in threads {
            let known = store.thread_state(&watched.profile, &watched.slug, &thread.id)?;
            if known.as_ref() != Some(&state(thread)) {
                moved.push((index, thread.clone()));
            }
        }
    }
    let in_full: Vec<&(usize, ThreadSummary)> = moved
        .iter()
        .filter(|(_, thread)| thread.comment_count > 1)
        .collect();
    let mut full: BTreeMap<(usize, String), Vec<Comment>> = BTreeMap::new();
    let mut unread: BTreeSet<usize> = BTreeSet::new();
    if !in_full.is_empty() {
        let calls = in_full
            .iter()
            .map(|(index, thread)| Call::read_thread(&read[*index].0.slug, &thread.id))
            .collect();
        match run(cli, calls, RUN_LIMIT, stop) {
            Ok(outcomes) => {
                for ((index, thread), outcome) in in_full.iter().zip(outcomes) {
                    let comments = match outcome {
                        Outcome::Answered(text) => comments::parse_thread(&text),
                        Outcome::Refused(text) => Err(text),
                    };
                    match comments {
                        Ok(comments) => {
                            full.insert((*index, thread.id.clone()), comments);
                        }
                        Err(error) => {
                            if unread.insert(*index) {
                                failures.push((read[*index].0.slug.clone(), error));
                            }
                        }
                    }
                }
            }
            Err(ConnectorError::Stopped) => return Ok(Polled::Stopped),
            Err(error) => {
                for (index, _) in &in_full {
                    if unread.insert(*index) {
                        failures.push((read[*index].0.slug.clone(), error.to_string()));
                    }
                }
            }
        }
    }

    // The user's name, for `@First` mentions: from any comment of theirs this poll read, else as last known.
    let found_name = read
        .iter()
        .flat_map(|(_, threads)| threads.iter().map(|thread| &thread.first))
        .chain(full.values().flatten())
        .find(|comment| comment.by_user)
        .map(|comment| comment.author.clone());
    let user_name = match found_name {
        Some(name) => {
            store.set_user_name(profile, &name)?;
            Some(name)
        }
        None => store.user_name(profile)?,
    };

    for (index, (watched, threads)) in read.iter().enumerate() {
        if unread.contains(&index) {
            back_off(store, watched, 0, now)?;
            continue;
        }
        let (title, url, opened) = listed
            .artifacts
            .get(&watched.slug)
            .cloned()
            .unwrap_or_else(|| (watched.title.clone(), watched.url.clone(), None));
        let seen = store.seen(&watched.profile, &watched.slug)?;
        for (_, thread) in moved.iter().filter(|(at, _)| *at == index) {
            let comments = full
                .remove(&(index, thread.id.clone()))
                .unwrap_or_else(|| vec![thread.first.clone()]);
            let ids: BTreeSet<String> = comments.iter().map(|comment| comment.id.clone()).collect();
            let new: BTreeSet<String> = ids.difference(&seen).cloned().collect();
            let followers = store.followers(&watched.profile, &watched.slug, &thread.id)?;
            let (deliveries, followers) =
                watch::route(&comments, &new, &followers, agents, user_name.as_deref());
            // The first read sets the followers from every mention there, and delivers only what came since the watch
            // began: what was there before is the past the user moved on from.
            let deliveries: Vec<String> = deliveries
                .into_iter()
                .filter(|delivery| {
                    watched.baselined
                        || unix_millis(&delivered(delivery).created_at)
                            .is_some_and(|at| at >= watched.watched_at)
                })
                .map(|delivery| {
                    Found {
                        slug: watched.slug.clone(),
                        title: title.clone(),
                        url: url.clone(),
                        thread: thread.id.clone(),
                        delivery,
                    }
                    .to_json()
                })
                .collect();
            store.thread_read(
                &watched.profile,
                &watched.slug,
                &thread.id,
                &state(thread),
                &ids,
                &followers,
                &deliveries,
            )?;
        }
        let kept = threads.iter().map(|thread| thread.id.clone()).collect();
        store.threads_gone(&watched.profile, &watched.slug, &kept)?;
        let last_comment = threads
            .iter()
            .filter_map(|thread| unix_millis(&thread.last_comment_at))
            .max();
        let mut pace = watched.pace;
        let wait = pace.succeeded(now, opened.max(last_comment));
        store.read(
            &watched.profile,
            &watched.slug,
            &title,
            &url,
            pace,
            now + wait.as_millis() as u64,
        )?;
    }
    Ok(Polled::Read {
        read: read.len() - unread.len(),
        failures,
        gone,
    })
}

fn delivered(delivery: &Delivery) -> &Comment {
    match delivery {
        Delivery::Agent { comment, .. } | Delivery::User { comment } => comment,
    }
}

/// A first run that gave nothing: the reader is broken, the poll was stopped, or every due artifact backs off.
fn failed_run(
    store: &Store,
    due: &[Watched],
    error: ConnectorError,
    now: u64,
) -> Result<Polled, store::Error> {
    match error {
        ConnectorError::NotConnected | ConnectorError::ToolsMissing(_) => Ok(Polled::Broken(error)),
        ConnectorError::Stopped => Ok(Polled::Stopped),
        error => {
            for watched in due {
                back_off(store, watched, watched.missing, now)?;
            }
            Ok(Polled::Read {
                read: 0,
                failures: due
                    .iter()
                    .map(|watched| (watched.slug.clone(), error.to_string()))
                    .collect(),
                gone: Vec::new(),
            })
        }
    }
}

/// Backs off an artifact that wasn't read, found gone by the last `missing` polls in a row.
fn back_off(store: &Store, watched: &Watched, missing: u32, now: u64) -> Result<(), store::Error> {
    let mut pace = watched.pace;
    let wait = pace.failed();
    store.failed(
        &watched.profile,
        &watched.slug,
        pace,
        now + wait.as_millis() as u64,
        missing,
    )
}

fn state(thread: &ThreadSummary) -> ThreadState {
    ThreadState {
        comment_count: thread.comment_count,
        last_comment_at: thread.last_comment_at.clone(),
    }
}

/// A listed artifact's title, link and when the user last opened it.
type Listed = (String, String, Option<u64>);

/// What the user's list of artifacts says.
#[derive(Default)]
struct Listing {
    /// Each listed artifact's title, link and when the user last opened it, by slug.
    artifacts: BTreeMap<String, Listed>,
    /// Every listed artifact the user hasn't deleted, whatever its entry lacks.
    present: BTreeSet<String>,
    /// The user's own artifacts listed as deleted (`soft_deleted`).
    deleted: BTreeSet<String>,
    /// Whether it is the user's whole list, so that what it lacks is gone.
    complete: bool,
}

impl Listing {
    /// The listing in the connector's answer; an empty, incomplete one for an answer that isn't a listing.
    fn parse(text: &str) -> Listing {
        let Ok(answer) = crate::json_answer(text) else {
            return Listing::default();
        };
        let Some(entries) = answer["artifacts"].as_array() else {
            return Listing::default();
        };
        let mut listing = Listing {
            complete: entries.len() < LISTING_LIMIT,
            ..Listing::default()
        };
        for artifact in entries {
            let Some(slug) = artifact["slug"].as_str() else {
                continue;
            };
            if artifact["soft_deleted"].as_bool() == Some(true) {
                listing.deleted.insert(slug.to_owned());
                continue;
            }
            listing.present.insert(slug.to_owned());
            if let (Some(title), Some(url)) = (artifact["title"].as_str(), artifact["url"].as_str())
            {
                let opened = artifact["last_opened_by_you"]
                    .as_str()
                    .and_then(unix_millis);
                listing
                    .artifacts
                    .insert(slug.to_owned(), (title.to_owned(), url.to_owned(), opened));
            }
        }
        listing
    }
}
