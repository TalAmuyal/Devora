//! One poll of a profile's due artifacts: at most two runs of the CLI, the first for the list of artifacts and every
//! due artifact's threads, the second for each thread in full that has moved since it was last read. What it finds is
//! recorded before it is returned, so a comment is found once, and the caller delivers it.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use crate::comments::{self, Comment, ThreadSummary};
use crate::pace::unix_millis;
use crate::store::{self, Store, ThreadState, Watched};
use crate::watch::{self, Delivery};
use crate::{run, Call, Cli, ConnectorError, Outcome};

/// A delivery a poll found, with where it was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub slug: String,
    pub title: String,
    pub url: String,
    pub thread: String,
    pub delivery: Delivery,
}

/// How a poll went.
#[derive(Debug, PartialEq, Eq)]
pub enum Polled {
    /// What it found; artifacts whose read failed are backed off and are in `failures`, with why.
    Read {
        found: Vec<Found>,
        failures: Vec<(String, String)>,
    },
    /// The reader itself doesn't work: no connector, or tools it needs are gone. Nothing was recorded.
    Broken(ConnectorError),
    /// The poll was stopped; nothing was recorded.
    Stopped,
}

const RUN_LIMIT: Duration = Duration::from_secs(180);

/// Reads `profile`'s artifacts that are due at `now` (Unix milliseconds), `agents` being the names of its agents.
pub fn poll(
    store: &Store,
    cli: &Cli,
    profile: &str,
    agents: &[String],
    now: u64,
    stop: &AtomicBool,
) -> Result<Polled, store::Error> {
    let due: Vec<Watched> = store
        .watched()?
        .into_iter()
        .filter(|watched| watched.profile == profile && watched.due_at <= now)
        .collect();
    let mut failures = Vec::new();
    if due.is_empty() {
        return Ok(Polled::Read {
            found: Vec::new(),
            failures,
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
        Outcome::Answered(text) => listing(text),
        Outcome::Refused(_) => BTreeMap::new(),
    };

    // Each artifact's threads, and which of them need a read in full.
    let mut read = Vec::new();
    for (watched, outcome) in due.iter().zip(&outcomes[1..]) {
        let threads = match outcome {
            Outcome::Answered(text) => comments::parse_threads(text),
            Outcome::Refused(text) => Err(text.clone()),
        };
        match threads {
            Ok(threads) => read.push((watched, threads)),
            Err(error) => {
                back_off(store, watched, now)?;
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

    let mut found = Vec::new();
    for (index, (watched, threads)) in read.iter().enumerate() {
        if unread.contains(&index) {
            back_off(store, watched, now)?;
            continue;
        }
        let (title, url, opened) = listed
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
            let followers = if watched.baselined {
                let (deliveries, followers) = watch::route(
                    &comments,
                    &new,
                    &followers,
                    agents,
                    watch::user_name(&comments),
                );
                found.extend(deliveries.into_iter().map(|delivery| Found {
                    slug: watched.slug.clone(),
                    title: title.clone(),
                    url: url.clone(),
                    thread: thread.id.clone(),
                    delivery,
                }));
                followers
            } else {
                followers
            };
            store.thread_read(
                &watched.profile,
                &watched.slug,
                &thread.id,
                &state(thread),
                &ids,
                &followers,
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
    Ok(Polled::Read { found, failures })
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
                back_off(store, watched, now)?;
            }
            Ok(Polled::Read {
                found: Vec::new(),
                failures: due
                    .iter()
                    .map(|watched| (watched.slug.clone(), error.to_string()))
                    .collect(),
            })
        }
    }
}

fn back_off(store: &Store, watched: &Watched, now: u64) -> Result<(), store::Error> {
    let mut pace = watched.pace;
    let wait = pace.failed();
    store.failed(
        &watched.profile,
        &watched.slug,
        pace,
        now + wait.as_millis() as u64,
    )
}

fn state(thread: &ThreadSummary) -> ThreadState {
    ThreadState {
        comment_count: thread.comment_count,
        last_comment_at: thread.last_comment_at.clone(),
    }
}

/// Each listed artifact's title, link and when the user last opened it, by slug.
fn listing(text: &str) -> BTreeMap<String, (String, String, Option<u64>)> {
    let Ok(answer) = crate::json_answer(text) else {
        return BTreeMap::new();
    };
    answer["artifacts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|artifact| {
            Some((
                artifact["slug"].as_str()?.to_owned(),
                (
                    artifact["title"].as_str()?.to_owned(),
                    artifact["url"].as_str()?.to_owned(),
                    artifact["last_opened_by_you"]
                        .as_str()
                        .and_then(unix_millis),
                ),
            ))
        })
        .collect()
}
