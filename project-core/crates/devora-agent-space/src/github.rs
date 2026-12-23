//! A subscription to a GitHub pull request (`subscriptions::Source::PullRequest`): what one poll of it asks GitHub,
//! and what it tells the agent. Devora asks through the agent's own `gh` (`gh api -i`, run by `crate::sources`), so it
//! acts as whoever the agent acts as on GitHub and keeps no token of its own.
//!
//! One poll every `POLL` seconds reads the pull request, its comments, reviews and review comments, and its head
//! commit's CI, and reports, a notification each:
//! - a comment, a review or a review comment that is new since the last poll, unless it is the agent's own: one
//!   posted by the login `gh` acts as (`me`: exactly as GitHub gives it, a bot's `name[bot]` included) that the agent
//!   posted through its `gh` (`Posted`, which `debi gh` records) or that carries the agent's `marker` (what it posted
//!   any other way). The login alone doesn't say: the agent may share it with its user, or with another agent, and
//!   both must still be heard. The record or the marker alone doesn't either, or anyone who can comment could hide a
//!   comment by adding the marker. Its own pushes can't be told apart, so the agent hears of them. An edit isn't new:
//!   what is new goes by ID.
//! - a push: the head commit changed;
//! - CI, once it has finished (`Ci::finished`), and again whenever its outcome for the same commit changes, as a re-run
//!   that passes after a failure does;
//! - a merge or a close, which ends the subscription.
//!
//! The first poll reports nothing that came before it, but CI that has already finished on the head is reported then,
//! since an agent that subscribes after a push wants that result.
//!
//! What a poll has seen is the subscription's `Cursor`, kept in its state, so a restart neither repeats an event nor
//! misses one. A poll that fails changes nothing and is retried (`subscriptions::Subscription::after_run`), so a
//! failure is never taken for "nothing happened".
//!
//! GitHub's rate limit is shared by everything that acts as the same login, so each request is conditional where it
//! can be: a 304 doesn't count. Only a one-page answer can be: GitHub lists oldest first, so what is new lands on a
//! list's last page while its first answers 304. The comment lists ask only for what changed since the newest seen
//! (`since`); reviews, which can't be asked so, are read whole. When an answer says less than a tenth of the limit is
//! left, the next poll waits for its reset; one refused for the limit is a failed poll that waits for it too.
//!
//! What Devora can't see: a check that is required but hasn't started yet, since which checks are required is
//! readable only with admin access. A workflow run exists from the push on, and stays unfinished while its later jobs
//! wait for its earlier ones, so a check of GitHub Actions can't come after "CI passed"; another service's can.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

/// Seconds between two polls of a pull request.
pub(crate) const POLL: u64 = 120;

/// The wait in ms a test run sets between polls for a launch in `environment` (`DEVORA_TEST_GITHUB_POLL_MS`), in place
/// of every other.
pub(crate) fn test_poll_ms(environment: &BTreeMap<String, String>) -> Option<u64> {
    let variable = |name: &str| environment.get(name).map(String::as_str);
    let ms = variable("DEVORA_TEST_GITHUB_POLL_MS").and_then(|ms| ms.parse().ok());
    ms.filter(|_| variable("DEVORA_TEST_MODE") == Some("1"))
}

/// What the agent posted through its `gh` (`debi gh`, which reports what `gh` confirmed), so that a poll leaves it
/// out even without the marker: by its ID where `gh`'s answer gave one, else by its text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Posted {
    /// `owner/name`.
    pub repo: String,
    pub id: Option<u64>,
    /// As GitHub stores it (`normalized`).
    pub text: Option<String>,
    /// When it was recorded (Unix ms); a record is kept for `POSTED_KEPT`.
    pub at: u64,
}

/// How long a record of what the agent posted is kept: past a few polls, it has done its work.
pub const POSTED_KEPT: u64 = 24 * 60 * 60 * 1000;

/// Whether a poll's failure says `gh` couldn't reach GitHub at all (no network, a name that doesn't resolve, a
/// connection refused or timed out), which the user's view counts as offline (`crate::inbox`). It's the one place a
/// failure's text decides anything, so it knows only `gh`'s own words for these (`gh` 2.x, from Go's `net/http`), and
/// anything else is a real failure: GitHub answering at all, with any status, is reached.
pub fn is_unreachable(failure: &str) -> bool {
    const SAID: [&str; 8] = [
        // gh's own, for a host it can't connect to (the last line of two: "error connecting to <host>").
        "check your internet connection",
        "error connecting to",
        "no such host",
        "connection refused",
        "i/o timeout",
        "network is unreachable",
        "dial tcp",
        // Ours, for a request that took longer than `REQUEST_LIMIT` (`sources.rs`).
        "api` took more than a minute",
    ];
    SAID.iter().any(|said| failure.contains(said))
}

/// `text` as GitHub stores a comment's body, for comparing: its line endings `\n`, and no whitespace at the end of
/// a line or of the text.
pub fn normalized(text: &str) -> String {
    text.replace("\r\n", "\n")
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .trim_end()
        .to_owned()
}

/// How the subscriber's own comments and reviews are told apart, from the login it acts as.
pub(crate) enum Own<'a> {
    /// An agent's: what carries its `marker`, or what it posted through its `gh` (`Posted`). The records are the
    /// live ones, read when a poll sorts what it fetched: one recorded while the poll was fetching is left out too.
    Agent {
        marker: &'a str,
        posted: &'a Mutex<Vec<Posted>>,
    },
    /// The user's, polling as their own `gh` login: what carries no agent's marker. An agent with no GitHub identity of
    /// its own posts as the user too, and the user subscribes to hear what it posts.
    User,
}

impl Own<'_> {
    fn posted(&self, repo: &str, item: &Value) -> bool {
        let body = item["body"].as_str().unwrap_or_default();
        let (marker, posted) = match self {
            Own::Agent { marker, posted } => (*marker, *posted),
            Own::User => return !body.contains(MARKER_START),
        };
        if body.contains(marker) {
            return true;
        }
        let text = normalized(body);
        let id = item["id"].as_u64();
        posted
            .lock()
            .unwrap()
            .iter()
            .filter(|posted| posted.repo == repo)
            .any(|posted| match posted.id {
                Some(posted) => Some(posted) == id,
                None => posted.text.as_deref() == Some(text.as_str()),
            })
    }
}

/// How every agent's marker begins.
const MARKER_START: &str = "<!-- devora-agent:";

/// What the agent named `agent` ends each comment and review it posts with, so that it isn't told of its own.
pub(crate) fn marker(agent: &str) -> String {
    format!("{MARKER_START}{agent} -->")
}

/// How much of a comment a notification quotes.
const EXCERPT: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequest {
    /// `owner/name`.
    pub repo: String,
    pub number: u64,
}

impl PullRequest {
    /// `owner/name#123`, or the pull request's URL on github.com.
    pub fn read(text: &str) -> Option<Self> {
        let text = text.trim();
        let (repo, number) = match text
            .strip_prefix("https://github.com/")
            .or_else(|| text.strip_prefix("http://github.com/"))
        {
            Some(path) => {
                let mut parts = path.split('/');
                let (owner, name, kind, number) =
                    (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
                if kind != "pull" {
                    return None;
                }
                (format!("{owner}/{name}"), number)
            }
            None => {
                let (repo, number) = text.split_once('#')?;
                (repo.to_owned(), number)
            }
        };
        let name = |part: &str| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        };
        let (owner, name_part) = repo.split_once('/')?;
        if !name(owner) || !name(name_part) {
            return None;
        }
        let number = number.parse().ok().filter(|number| *number > 0)?;
        Some(Self { repo, number })
    }

    /// `owner/name#123`.
    pub fn label(&self) -> String {
        format!("{}#{}", self.repo, self.number)
    }

    fn url(&self) -> String {
        format!("https://github.com/{}/pull/{}", self.repo, self.number)
    }
}

/// One answer, as `gh api -i` prints it: the status line, the headers, a blank line, the body.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Answer {
    pub status: u16,
    /// By lowercase name.
    pub headers: BTreeMap<String, String>,
    pub body: Value,
}

impl Answer {
    /// None when `printed` isn't an answer.
    pub fn read(printed: &str) -> Option<Self> {
        let printed = printed.trim_start();
        // The headers end at the first blank line, whichever line endings gh used.
        let blank = printed.match_indices('\n').find_map(|(at, _)| {
            let rest = &printed[at + 1..];
            ["\r\n", "\n"]
                .iter()
                .find(|ending| rest.starts_with(**ending))
                .map(|ending| (at, at + 1 + ending.len()))
        });
        let (head, body) = blank.map_or((printed, ""), |(end, start)| {
            (&printed[..end], &printed[start..])
        });
        let mut lines = head.lines();
        let status = lines
            .next()?
            .strip_prefix("HTTP/")?
            .split_whitespace()
            .nth(1)?
            .parse()
            .ok()?;
        let headers = lines
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
            .collect();
        let body = if body.trim().is_empty() {
            Value::Null
        } else {
            serde_json::from_str(body).ok()?
        };
        Some(Self {
            status,
            headers,
            body,
        })
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }

    /// The API path of the list's next page, from its `Link` header.
    fn next_page(&self) -> Option<String> {
        self.header("link")?.split(',').find_map(|link| {
            let (target, relation) = link.split_once(';')?;
            relation.contains("rel=\"next\"").then_some(())?;
            let url = target.trim().strip_prefix('<')?.strip_suffix('>')?;
            let path = url.split_once("://").map_or(url, |(_, rest)| rest);
            Some(path.split_once('/')?.1.to_owned())
        })
    }

    /// When GitHub's limit for this login resets, in Unix ms, when the answer says less than a tenth of it is left.
    fn low_until(&self) -> Option<u64> {
        let number = |name| self.header(name)?.parse::<u64>().ok();
        let (left, limit, reset) = (
            number("x-ratelimit-remaining")?,
            number("x-ratelimit-limit")?,
            number("x-ratelimit-reset")?,
        );
        (left.saturating_mul(10) < limit).then_some(reset.saturating_mul(1000))
    }

    /// Until when GitHub refuses for its rate limit, when this answer is such a refusal.
    fn refused_until(&self, now: u64) -> Option<u64> {
        if !matches!(self.status, 403 | 429) {
            return None;
        }
        if let Some(seconds) = self
            .header("retry-after")
            .and_then(|value| value.parse::<u64>().ok())
        {
            return Some(now.saturating_add(seconds.saturating_mul(1000)));
        }
        (self.header("x-ratelimit-remaining") == Some("0")).then(|| {
            self.header("x-ratelimit-reset")
                .and_then(|reset| reset.parse::<u64>().ok())
                .map_or(now + 60_000, |reset| reset.saturating_mul(1000))
        })
    }

    /// GitHub's own word on a refusal.
    fn message(&self) -> String {
        self.body["message"]
            .as_str()
            .map_or(String::new(), |message| format!(": {message}"))
    }
}

/// How Devora reaches GitHub: one GET of an API path, conditional on `etag` when there is one.
pub(crate) trait Fetch {
    /// GETs `path` as whoever the fetch acts as, conditionally on `etag`.
    async fn get(&mut self, path: &str, etag: Option<&str>) -> Result<Answer, String>;
    /// GETs `path` as `token` (`crate::github_identity`).
    async fn as_token(&mut self, path: &str, token: &str) -> Result<Answer, String>;
    /// Asks `path` with `method` as a GitHub App, by its JWT (`crate::github_identity`).
    async fn as_app(&mut self, method: &str, path: &str, jwt: &str) -> Result<Answer, String>;
}

/// What the polls of one pull request have seen.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor {
    /// The login the last poll acted as, for `list` to say. (A cursor from before identities has its `me` instead,
    /// which the agent named then and which isn't read.)
    #[serde(default)]
    pub(crate) acting_as: Option<String>,
    /// The login the user's own `gh` acts as, as `gh api user` answered it: what a poll acts as without an identity.
    #[serde(default)]
    pub(crate) user: Option<String>,
    /// Whether a poll has gone through: the first reports nothing that came before it.
    #[serde(default)]
    pub(crate) primed: bool,
    #[serde(default)]
    pub(crate) pull: Option<Pull>,
    #[serde(default)]
    pub(crate) comments: Listed,
    #[serde(default)]
    pub(crate) reviews: Listed,
    #[serde(default)]
    pub(crate) review_comments: Listed,
    #[serde(default)]
    pub(crate) ci: Option<Ci>,
    /// The ETag of each path's last answer, for the paths the last poll asked.
    #[serde(default)]
    pub(crate) etags: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Pull {
    pub head: String,
    pub state: String,
    pub merged: bool,
}

/// One of the pull request's lists, as far as it has been read.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Listed {
    /// The highest ID seen: GitHub's IDs only grow.
    #[serde(default)]
    pub after: u64,
    /// When the newest item seen was made, for the lists that take `since`.
    #[serde(default)]
    pub since: Option<String>,
    /// Whether it last ran past one page, which makes its first page's ETag useless.
    #[serde(default)]
    pub paged: bool,
}

/// The CI of one head commit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Ci {
    pub head: String,
    #[serde(default)]
    pub checks: Vec<Check>,
    #[serde(default)]
    pub workflows: Vec<Workflow>,
    #[serde(default)]
    pub statuses: Vec<Status>,
    /// The outcome last reported for this head (`fingerprint`).
    #[serde(default)]
    pub reported: Option<String>,
}

/// A check's latest run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Check {
    pub id: u64,
    pub name: String,
    pub completed: bool,
    pub conclusion: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Workflow {
    pub id: u64,
    pub name: String,
    pub attempt: u64,
    pub completed: bool,
    pub conclusion: Option<String>,
}

/// A commit status (the older status API), by its context.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Status {
    pub context: String,
    pub state: String,
}

impl Ci {
    /// Whether CI has run its course on the head: something ran, and nothing still runs or waits.
    fn finished(&self) -> bool {
        (!self.checks.is_empty() || !self.workflows.is_empty() || !self.statuses.is_empty())
            && self.checks.iter().all(|check| check.completed)
            && self.workflows.iter().all(|workflow| workflow.completed)
            && self.statuses.iter().all(|status| status.state != "pending")
    }

    /// The outcome, which tells a re-run from the run it replaced.
    fn fingerprint(&self) -> String {
        let mut parts: Vec<String> = self
            .checks
            .iter()
            .map(|c| format!("c{}:{:?}", c.id, c.conclusion))
            .chain(
                self.workflows
                    .iter()
                    .map(|w| format!("w{}.{}:{:?}", w.id, w.attempt, w.conclusion)),
            )
            .chain(
                self.statuses
                    .iter()
                    .map(|s| format!("s{}:{}", s.context, s.state)),
            )
            .collect();
        parts.sort();
        parts.join(",")
    }

    /// What the agent is told of a finished CI.
    fn outcome(&self) -> String {
        let mut failed = BTreeSet::new();
        let mut cancelled = BTreeSet::new();
        for check in &self.checks {
            match check.conclusion.as_deref() {
                Some("success" | "skipped" | "neutral") => {}
                Some("cancelled") => {
                    cancelled.insert(check.name.clone());
                }
                _ => {
                    failed.insert(check.name.clone());
                }
            }
        }
        for status in &self.statuses {
            if status.state != "success" {
                failed.insert(status.context.clone());
            }
        }
        // A workflow that failed without a check to say so, as one that couldn't start does.
        if failed.is_empty() {
            for workflow in &self.workflows {
                match workflow.conclusion.as_deref() {
                    Some("success" | "skipped" | "neutral" | "cancelled") => {}
                    _ => {
                        failed.insert(workflow.name.clone());
                    }
                }
            }
        }
        let names = |set: &BTreeSet<String>| set.iter().cloned().collect::<Vec<_>>().join(", ");
        match (failed.is_empty(), cancelled.is_empty()) {
            (true, true) => "CI passed".into(),
            (true, false) => format!("CI cancelled: {}", names(&cancelled)),
            (false, true) => format!("CI failed: {}", names(&failed)),
            (false, false) => format!(
                "CI failed: {} (cancelled: {})",
                names(&failed),
                names(&cancelled)
            ),
        }
    }
}

/// One thing to tell the agent, and where to see it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Event {
    pub line: String,
    pub pointer: String,
}

/// What a poll that went through found.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Polled {
    pub events: Vec<Event>,
    /// The pull request was merged or closed: the subscription is over.
    pub ended: bool,
    /// The rate limit is low: the next poll waits until then (Unix ms).
    pub not_before: Option<u64>,
}

/// Why a poll didn't go through.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Failed {
    pub reason: String,
    /// GitHub refused for its rate limit: the next poll waits until then (Unix ms).
    pub not_before: Option<u64>,
    /// GitHub refused the credentials (401), which a minted token's expiry early would explain.
    pub unauthorized: bool,
}

impl From<String> for Failed {
    fn from(reason: String) -> Self {
        Self {
            reason,
            not_before: None,
            unauthorized: false,
        }
    }
}

/// One poll at `now`: `cursor` moves past what it found only when the whole poll went through.
pub(crate) async fn poll(
    fetch: &mut impl Fetch,
    pull: &PullRequest,
    me: Option<&str>,
    own: &Own<'_>,
    cursor: &mut Cursor,
    now: u64,
) -> Result<Polled, Failed> {
    let mut poll = Poll {
        fetch,
        now,
        seen: cursor.clone(),
        asked: BTreeSet::new(),
        not_before: None,
    };
    let polled = poll.run(pull, me, own).await?;
    let mut seen = poll.seen;
    let asked = poll.asked;
    seen.etags.retain(|path, _| asked.contains(path));
    *cursor = seen;
    Ok(Polled {
        not_before: poll.not_before,
        ..polled
    })
}

struct Poll<'a, F> {
    fetch: &'a mut F,
    now: u64,
    /// The cursor as this poll moves it.
    seen: Cursor,
    /// The paths asked, whose ETags are kept.
    asked: BTreeSet<String>,
    not_before: Option<u64>,
}

impl<F: Fetch> Poll<'_, F> {
    async fn run(
        &mut self,
        pull: &PullRequest,
        me: Option<&str>,
        own: &Own<'_>,
    ) -> Result<Polled, Failed> {
        // The identity's login, given at each poll; else the user's, asked once.
        let me = match (me, self.seen.user.clone()) {
            (Some(me), _) => me.to_owned(),
            (None, Some(user)) => user,
            (None, None) => {
                let answer = self.answer("user", false).await?;
                let login = (answer.status == 200)
                    .then(|| answer.body["login"].as_str().map(str::to_owned))
                    .flatten()
                    .ok_or(
                        "Devora can't tell which GitHub login your `gh` acts as (`gh api user` didn't say, as for a \
                         GitHub App), so it can't tell your own comments from others'. Ask your user to set a GitHub \
                         identity for you, or to log `gh` in as a user."
                            .to_owned(),
                    )?;
                self.seen.user = Some(login.clone());
                login
            }
        };
        self.seen.acting_as = Some(me.clone());
        let path = format!("repos/{}/pulls/{}", pull.repo, pull.number);
        let latest = match self.get(&path, self.seen.pull.is_some()).await? {
            Some(body) => Pull {
                head: body["head"]["sha"]
                    .as_str()
                    .ok_or_else(|| Failed::from("GitHub's answer has no head commit".to_owned()))?
                    .to_owned(),
                state: body["state"].as_str().unwrap_or("open").to_owned(),
                merged: body["merged"].as_bool().unwrap_or(false),
            },
            None => self.seen.pull.clone().expect("asked conditionally"),
        };
        let primed = self.seen.primed;
        let mut events = vec![];
        let base = format!("repos/{}", pull.repo);
        let since = |listed: &Listed| {
            listed
                .since
                .as_deref()
                .map_or(String::new(), |since| format!("&since={since}"))
        };
        let path = format!(
            "{base}/issues/{}/comments?per_page=100{}",
            pull.number,
            since(&self.seen.comments)
        );
        let comments = self.list(&path, |cursor| &mut cursor.comments).await?;
        let path = format!("{base}/pulls/{}/reviews?per_page=100", pull.number);
        let reviews = self.list(&path, |cursor| &mut cursor.reviews).await?;
        let path = format!(
            "{base}/pulls/{}/comments?per_page=100{}",
            pull.number,
            since(&self.seen.review_comments)
        );
        let review_comments = self
            .list(&path, |cursor| &mut cursor.review_comments)
            .await?;
        if primed {
            let said = |item: &Value, what: String| Event {
                line: format!(
                    "{what} by {}{}",
                    item["user"]["login"].as_str().unwrap_or("someone"),
                    excerpt(item["body"].as_str().unwrap_or_default())
                ),
                pointer: item["html_url"].as_str().unwrap_or_default().to_owned(),
            };
            let theirs = |item: &&Value| {
                item["user"]["login"].as_str() != Some(me.as_str()) || !own.posted(&pull.repo, item)
            };
            events.extend(
                comments
                    .iter()
                    .filter(theirs)
                    .map(|item| said(item, "comment".into())),
            );
            events.extend(
                reviews
                    .iter()
                    .filter(theirs)
                    .filter(|review| review["state"] != "PENDING")
                    .map(|review| {
                        let state = review["state"]
                            .as_str()
                            .unwrap_or("commented")
                            .to_lowercase()
                            .replace('_', " ");
                        said(review, format!("review ({state})"))
                    }),
            );
            events.extend(review_comments.iter().filter(theirs).map(|item| {
                said(
                    item,
                    format!(
                        "review comment on {}",
                        item["path"].as_str().unwrap_or("a file")
                    ),
                )
            }));
        }
        let previous = self.seen.pull.replace(latest.clone());
        if primed && previous.is_some_and(|previous| previous.head != latest.head) {
            events.push(Event {
                line: format!("pushed {}", &latest.head[..latest.head.len().min(7)]),
                pointer: format!("{}/commits", pull.url()),
            });
        }
        if latest.state != "open" {
            events.push(Event {
                line: if latest.merged {
                    "merged"
                } else {
                    "closed without merging"
                }
                .into(),
                pointer: pull.url(),
            });
            self.seen.primed = true;
            return Ok(Polled {
                events,
                ended: true,
                not_before: None,
            });
        }
        if let Some(outcome) = self.ci(&base, &latest.head).await? {
            events.push(Event {
                line: outcome,
                pointer: format!("{}/checks", pull.url()),
            });
        }
        self.seen.primed = true;
        Ok(Polled {
            events,
            ended: false,
            not_before: None,
        })
    }

    /// The head's CI, and what to say of it when it finished with an outcome not reported yet.
    async fn ci(&mut self, base: &str, head: &str) -> Result<Option<String>, Failed> {
        let mut ci = match self.seen.ci.take() {
            Some(ci) if ci.head == head => ci,
            _ => Ci {
                head: head.to_owned(),
                checks: vec![],
                workflows: vec![],
                statuses: vec![],
                reported: None,
            },
        };
        let path = format!("{base}/commits/{head}/check-runs?per_page=100");
        if let Some(body) = self.get(&path, true).await? {
            ci.checks = latest_checks(&body);
        }
        let path = format!("{base}/actions/runs?head_sha={head}&per_page=100");
        match self.answer(&path, true).await? {
            // No access to Actions: the check runs are all there is to go by.
            answer if matches!(answer.status, 403 | 404) => ci.workflows = vec![],
            answer => {
                if let Some(body) = self.taken(&path, answer)? {
                    ci.workflows = workflows(&body);
                }
            }
        }
        let path = format!("{base}/commits/{head}/status");
        if let Some(body) = self.get(&path, true).await? {
            ci.statuses = body["statuses"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|status| Status {
                    context: status["context"].as_str().unwrap_or("status").to_owned(),
                    state: status["state"].as_str().unwrap_or("pending").to_owned(),
                })
                .collect();
        }
        let said =
            (ci.finished() && ci.reported.as_deref() != Some(&ci.fingerprint())).then(|| {
                ci.reported = Some(ci.fingerprint());
                ci.outcome()
            });
        self.seen.ci = Some(ci);
        Ok(said)
    }

    /// The new items of one of the pull request's lists, read to its last page; `listed` picks its place in the
    /// cursor, which moves past them.
    async fn list(
        &mut self,
        path: &str,
        listed: fn(&mut Cursor) -> &mut Listed,
    ) -> Result<Vec<Value>, Failed> {
        let conditional = !listed(&mut self.seen).paged;
        let answer = self.answer(path, conditional).await?;
        let mut paged = false;
        let mut next = answer.next_page();
        let Some(first) = self.taken(path, answer)? else {
            return Ok(vec![]);
        };
        let mut items: Vec<Value> = first.as_array().cloned().unwrap_or_default();
        while let Some(page) = next {
            paged = true;
            let answer = self.answer(&page, false).await?;
            next = answer.next_page();
            let body = self.taken(&page, answer)?.unwrap_or_default();
            self.seen.etags.remove(&page);
            items.extend(body.as_array().cloned().unwrap_or_default());
        }
        if paged {
            self.seen.etags.remove(path);
        }
        let listed = listed(&mut self.seen);
        listed.paged = paged;
        let after = listed.after;
        let new: Vec<Value> = items
            .into_iter()
            .filter(|item| item["id"].as_u64().is_some_and(|id| id > after))
            .collect();
        for item in &new {
            listed.after = listed.after.max(item["id"].as_u64().unwrap_or(0));
            if let Some(made) = item["created_at"].as_str() {
                if listed.since.as_deref().is_none_or(|since| made > since) {
                    listed.since = Some(made.to_owned());
                }
            }
        }
        Ok(new)
    }

    /// GETs `path`, conditionally on its last ETag when `conditional`: its body, or None when it hasn't changed.
    async fn get(&mut self, path: &str, conditional: bool) -> Result<Option<Value>, Failed> {
        let answer = self.answer(path, conditional).await?;
        self.taken(path, answer)
    }

    async fn answer(&mut self, path: &str, conditional: bool) -> Result<Answer, Failed> {
        self.asked.insert(path.to_owned());
        let etag = conditional
            .then(|| self.seen.etags.get(path).cloned())
            .flatten();
        let answer = self.fetch.get(path, etag.as_deref()).await?;
        if let Some(until) = answer.refused_until(self.now) {
            return Err(Failed {
                reason: format!(
                    "GitHub's rate limit for your login is spent until {}",
                    crate::subscriptions::rfc3339(until)
                ),
                not_before: Some(until),
                unauthorized: false,
            });
        }
        if let Some(until) = answer.low_until() {
            self.not_before = Some(self.not_before.unwrap_or(0).max(until));
        }
        Ok(answer)
    }

    /// An answer's body, keeping its ETag; None for a 304.
    fn taken(&mut self, path: &str, answer: Answer) -> Result<Option<Value>, Failed> {
        match answer.status {
            304 => Ok(None),
            200..=299 => {
                match answer.header("etag") {
                    Some(etag) => self.seen.etags.insert(path.to_owned(), etag.to_owned()),
                    None => self.seen.etags.remove(path),
                };
                Ok(Some(answer.body))
            }
            status => Err(Failed {
                unauthorized: status == 401,
                ..Failed::from(format!(
                    "GitHub answered {status} for {}{}",
                    path.split('?').next().unwrap_or(path),
                    answer.message()
                ))
            }),
        }
    }
}

/// Each check's latest run: a re-run, or a workflow run again by an edit, replaces the older run of its check.
fn latest_checks(body: &Value) -> Vec<Check> {
    let mut latest: BTreeMap<String, (String, u64, &Value)> = BTreeMap::new();
    for run in body["check_runs"].as_array().into_iter().flatten() {
        let name = run["name"].as_str().unwrap_or("check").to_owned();
        let key = (
            run["started_at"].as_str().unwrap_or_default().to_owned(),
            run["id"].as_u64().unwrap_or(0),
        );
        if latest
            .get(&name)
            .is_none_or(|(started, id, _)| key > (started.clone(), *id))
        {
            latest.insert(name, (key.0, key.1, run));
        }
    }
    latest
        .into_iter()
        .map(|(name, (_, id, run))| Check {
            id,
            name,
            completed: run["status"] == "completed",
            conclusion: run["conclusion"].as_str().map(str::to_owned),
        })
        .collect()
}

fn workflows(body: &Value) -> Vec<Workflow> {
    body["workflow_runs"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|run| Workflow {
            id: run["id"].as_u64().unwrap_or(0),
            name: run["name"].as_str().unwrap_or("workflow").to_owned(),
            attempt: run["run_attempt"].as_u64().unwrap_or(1),
            completed: run["status"] == "completed",
            conclusion: run["conclusion"].as_str().map(str::to_owned),
        })
        .collect()
}

/// ": " and the start of `body` on one line, or nothing for an empty one.
fn excerpt(body: &str) -> String {
    let words = without_markers(body)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if words.is_empty() {
        return String::new();
    }
    let mut cut: String = words.chars().take(EXCERPT).collect();
    if cut.len() < words.len() {
        cut.push('…');
    }
    format!(": {cut}")
}

/// `body` without any agent's marker, which says nothing to the reader.
fn without_markers(body: &str) -> String {
    let (start, end) = (MARKER_START, "-->");
    let mut rest = body;
    let mut kept = String::new();
    while let Some(at) = rest.find(start) {
        let Some(length) = rest[at..].find(end) else {
            break;
        };
        kept.push_str(&rest[..at]);
        rest = &rest[at + length + end.len()..];
    }
    kept + rest
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::hash::{DefaultHasher, Hash, Hasher};

    /// GitHub as far as a poll reads it: the pull request, its lists and its head's CI, served with ETags, pages and
    /// `since` as GitHub serves them.
    struct GitHub {
        pull: Value,
        comments: Vec<Value>,
        reviews: Vec<Value>,
        review_comments: Vec<Value>,
        checks: Vec<Value>,
        workflows: Vec<Value>,
        statuses: Vec<Value>,
        /// Items to a page, whatever `per_page` asks.
        page: usize,
        user: Option<&'static str>,
        /// Headers every answer carries (the rate limit's).
        headers: Vec<(&'static str, String)>,
        /// An answer given instead of any other.
        refusal: Option<Answer>,
        /// What was asked: the path, and whether it was conditional.
        asked: Vec<(String, bool)>,
        next_id: u64,
    }

    impl GitHub {
        fn new() -> Self {
            Self {
                pull: json!({"state": "open", "merged": false, "head": {"sha": "aaaaaaa1111"}}),
                comments: vec![],
                reviews: vec![],
                review_comments: vec![],
                checks: vec![],
                workflows: vec![],
                statuses: vec![],
                page: 100,
                user: Some("agent"),
                headers: vec![],
                refusal: None,
                asked: vec![],
                next_id: 100,
            }
        }

        fn item(&mut self, author: &str, body: &str, made: &str) -> Value {
            self.next_id += 1;
            json!({"id": self.next_id, "user": {"login": author}, "body": body, "created_at": made,
                "updated_at": made, "submitted_at": made, "html_url": format!("https://github.com/o/r/pull/7#{}", self.next_id)})
        }

        fn comment(&mut self, author: &str, body: &str, made: &str) {
            let item = self.item(author, body, made);
            self.comments.push(item);
        }

        fn review(&mut self, author: &str, state: &str, body: &str, made: &str) {
            let mut item = self.item(author, body, made);
            item["state"] = json!(state);
            self.reviews.push(item);
        }

        fn review_comment(&mut self, author: &str, path: &str, body: &str, made: &str) {
            let mut item = self.item(author, body, made);
            item["path"] = json!(path);
            self.review_comments.push(item);
        }

        fn check(&mut self, name: &str, status: &str, conclusion: Option<&str>, started: &str) {
            self.next_id += 1;
            self.checks
                .push(json!({"id": self.next_id, "name": name, "status": status,
                "conclusion": conclusion, "started_at": started}));
        }

        fn requests(&mut self) -> Vec<(String, bool)> {
            std::mem::take(&mut self.asked)
        }

        fn served(&self, path: &str) -> Option<(Value, Option<String>)> {
            let (base, query) = path.split_once('?').unwrap_or((path, ""));
            let param = |name: &str| {
                query
                    .split('&')
                    .find_map(|pair| pair.strip_prefix(&format!("{name}=")))
            };
            let head = self.pull["head"]["sha"].as_str().unwrap();
            let list = |items: &Vec<Value>| -> (Value, Option<String>) {
                let since = param("since");
                let items: Vec<&Value> = items
                    .iter()
                    .filter(|item| {
                        since.is_none_or(|since| item["updated_at"].as_str().unwrap() >= since)
                    })
                    .collect();
                let page: usize = param("page").map_or(1, |page| page.parse().unwrap());
                let shown: Vec<Value> = items
                    .iter()
                    .skip((page - 1) * self.page)
                    .take(self.page)
                    .map(|item| (*item).clone())
                    .collect();
                let next = (items.len() > page * self.page).then(|| {
                    let query: Vec<&str> = query
                        .split('&')
                        .filter(|pair| !pair.starts_with("page="))
                        .collect();
                    format!(
                        "<https://api.github.com/{base}?{}&page={}>; rel=\"next\"",
                        query.join("&"),
                        page + 1
                    )
                });
                (Value::Array(shown), next)
            };
            Some(match base {
                "user" => (json!({"login": self.user?}), None),
                "repos/o/r/pulls/7" => (self.pull.clone(), None),
                "repos/o/r/issues/7/comments" => list(&self.comments),
                "repos/o/r/pulls/7/reviews" => list(&self.reviews),
                "repos/o/r/pulls/7/comments" => list(&self.review_comments),
                "repos/o/r/actions/runs" if param("head_sha") == Some(head) => {
                    (json!({"workflow_runs": self.workflows}), None)
                }
                path if path == format!("repos/o/r/commits/{head}/check-runs") => {
                    (json!({"check_runs": self.checks}), None)
                }
                path if path == format!("repos/o/r/commits/{head}/status") => {
                    (json!({"statuses": self.statuses}), None)
                }
                _ => return None,
            })
        }
    }

    impl Fetch for GitHub {
        async fn get(&mut self, path: &str, etag: Option<&str>) -> Result<Answer, String> {
            self.asked.push((path.to_owned(), etag.is_some()));
            if let Some(refusal) = &self.refusal {
                return Ok(refusal.clone());
            }
            let mut headers: BTreeMap<String, String> = self
                .headers
                .iter()
                .map(|(name, value)| (name.to_string(), value.clone()))
                .collect();
            let Some((body, next)) = self.served(path) else {
                return Ok(Answer {
                    status: 404,
                    headers,
                    body: json!({"message": "Not Found"}),
                });
            };
            let mut hasher = DefaultHasher::new();
            body.to_string().hash(&mut hasher);
            next.hash(&mut hasher);
            let tag = format!("\"{:x}\"", hasher.finish());
            if etag == Some(tag.as_str()) {
                return Ok(Answer {
                    status: 304,
                    headers,
                    body: Value::Null,
                });
            }
            headers.insert("etag".into(), tag);
            if let Some(next) = next {
                headers.insert("link".into(), next);
            }
            Ok(Answer {
                status: 200,
                headers,
                body,
            })
        }

        async fn as_token(&mut self, _: &str, _: &str) -> Result<Answer, String> {
            unreachable!("a poll asks as whoever the fetch acts as")
        }

        async fn as_app(&mut self, _: &str, _: &str, _: &str) -> Result<Answer, String> {
            unreachable!("a poll asks as whoever the fetch acts as")
        }
    }

    fn own(posted: &Mutex<Vec<Posted>>) -> Own<'_> {
        Own::Agent {
            marker: MARKER,
            posted,
        }
    }

    fn none() -> Mutex<Vec<Posted>> {
        Mutex::new(vec![])
    }

    const MARKER: &str = "<!-- devora-agent:agent -->";

    fn pull() -> PullRequest {
        PullRequest::read("o/r#7").unwrap()
    }

    async fn polled(github: &mut GitHub, cursor: &mut Cursor) -> Polled {
        poll(github, &pull(), None, &own(&none()), cursor, 1_000)
            .await
            .unwrap()
    }

    fn lines(polled: &Polled) -> Vec<&str> {
        polled
            .events
            .iter()
            .map(|event| event.line.as_str())
            .collect()
    }

    #[test]
    fn a_pull_request_is_named_as_owner_name_number_or_by_its_url() {
        for text in [
            "o/r#7",
            " https://github.com/o/r/pull/7/files ",
            "http://github.com/o/r/pull/7",
        ] {
            assert_eq!(PullRequest::read(text), Some(pull()), "{text}");
        }
        for text in [
            "o/r",
            "o#7",
            "o/r#0",
            "o/r#x",
            "https://github.com/o/r/issues/7",
            "o/r;x#7",
        ] {
            assert_eq!(PullRequest::read(text), None, "{text}");
        }
    }

    #[test]
    fn gh_api_answers_are_read_with_their_headers_body_and_next_page() {
        let printed = "HTTP/2.0 200 OK\nEtag: \"abc\"\r\nLink: <https://api.github.com/repositories/9/pulls/7/reviews?per_page=2&page=2>; rel=\"next\", <https://api.github.com/x?page=3>; rel=\"last\"\r\n\r\n[{\"id\":1}]";
        let answer = Answer::read(printed).unwrap();
        assert_eq!(answer.status, 200);
        assert_eq!(answer.header("etag"), Some("\"abc\""));
        assert_eq!(answer.body, json!([{"id": 1}]));
        assert_eq!(
            answer.next_page().as_deref(),
            Some("repositories/9/pulls/7/reviews?per_page=2&page=2")
        );
        let unchanged =
            Answer::read("HTTP/2.0 304 Not Modified\r\nX-Ratelimit-Remaining: 4947\r\n\r\n")
                .unwrap();
        assert_eq!((unchanged.status, unchanged.body), (304, Value::Null));
        let bare =
            Answer::read("HTTP/2.0 502 Bad Gateway\n\r\n{\"message\":\"Server Error\"}").unwrap();
        assert_eq!(
            (bare.status, &bare.body["message"]),
            (502, &json!("Server Error"))
        );
        assert_eq!(Answer::read("gh: Not Found (HTTP 404)"), None);
    }

    // What came before the subscription isn't news, but a CI that already finished is what an agent subscribing after
    // a push waits for; and nothing changed costs no rate limit.
    #[tokio::test]
    async fn the_first_poll_reports_only_finished_ci_and_an_unchanged_pull_request_is_asked_conditionally(
    ) {
        let mut github = GitHub::new();
        github.comment("reviewer", "old", "2026-12-01T08:00:00Z");
        github.review(
            "reviewer",
            "COMMENTED",
            "old review",
            "2026-12-01T08:00:00Z",
        );
        github.check("test", "completed", Some("success"), "2026-12-01T08:00:00Z");
        let mut cursor = Cursor::default();
        assert_eq!(
            lines(&polled(&mut github, &mut cursor).await),
            ["CI passed"]
        );
        assert_eq!(cursor.user.as_deref(), Some("agent"));
        // A list asked `since` the newest item asks a new path once that item is new, so the first poll after it is
        // unconditional there.
        polled(&mut github, &mut cursor).await;
        github.requests();
        let again = polled(&mut github, &mut cursor).await;
        assert!(again.events.is_empty(), "{again:?}");
        let asked = github.requests();
        assert!(
            asked.iter().all(|(_, conditional)| *conditional),
            "{asked:?}"
        );
        assert!(
            !asked.iter().any(|(path, _)| path == "user"),
            "the login is kept"
        );
    }

    #[tokio::test]
    async fn the_users_own_comments_are_left_out_but_not_what_an_agent_posted_as_them() {
        let mut github = GitHub::new();
        let mut cursor = Cursor::default();
        let user_polled = async |github: &mut GitHub, cursor: &mut Cursor| {
            poll(github, &pull(), None, &Own::User, cursor, 1_000)
                .await
                .unwrap()
        };
        user_polled(&mut github, &mut cursor).await;
        // The fake's login, "agent", is the user's own here.
        github.comment("agent", "I'll look tomorrow.", "2026-12-01T09:00:00Z");
        github.comment(
            "agent",
            &format!("Fixed in 1a2b3c4. {}", marker("Vitus")),
            "2026-12-01T09:01:00Z",
        );
        github.review("agent", "APPROVED", "", "2026-12-01T09:02:00Z");
        github.comment("reviewer", "Thanks!", "2026-12-01T09:03:00Z");
        let found = user_polled(&mut github, &mut cursor).await;
        assert_eq!(
            lines(&found),
            [
                "comment by agent: Fixed in 1a2b3c4.",
                "comment by reviewer: Thanks!"
            ]
        );
    }

    #[tokio::test]
    async fn new_comments_reviews_and_review_comments_are_reported_but_not_the_agents_marked_own_drafts_or_edits(
    ) {
        let mut github = GitHub::new();
        github.comment("reviewer", "old", "2026-12-01T08:00:00Z");
        let mut cursor = Cursor::default();
        polled(&mut github, &mut cursor).await;
        github.comment("reviewer", "Please  rename\nthis.", "2026-12-01T09:00:00Z");
        let mine = |text: &str| format!("{text}\n\n{}", marker("agent"));
        github.comment("agent", &mine("Done."), "2026-12-01T09:01:00Z");
        // On an account the agent shares with its user, or with another agent, those still speak.
        github.comment("agent", "Also this.", "2026-12-01T09:01:10Z");
        github.comment(
            "agent",
            &format!("Seen. {}", marker("other")),
            "2026-12-01T09:01:20Z",
        );
        // The marker counts only from the login the agent acts as.
        github.comment("stranger", &mine("Hidden?"), "2026-12-01T09:01:30Z");
        github.review("agent", "APPROVED", &mine("LGTM"), "2026-12-01T09:01:40Z");
        github.review("reviewer", "CHANGES_REQUESTED", "", "2026-12-01T09:02:00Z");
        github.review("reviewer", "PENDING", "draft", "2026-12-01T09:03:00Z");
        github.review_comment(
            "reviewer",
            "src/lib.rs",
            &"long ".repeat(100),
            "2026-12-01T09:04:00Z",
        );
        // An edit of the old comment.
        github.comments[0]["body"] = json!("old, edited");
        github.comments[0]["updated_at"] = json!("2026-12-01T09:05:00Z");
        let found = polled(&mut github, &mut cursor).await;
        let said = lines(&found);
        assert_eq!(
            said[..5],
            [
                "comment by reviewer: Please rename this.",
                "comment by agent: Also this.",
                "comment by agent: Seen.",
                "comment by stranger: Hidden?",
                "review (changes requested) by reviewer"
            ]
        );
        assert!(said[5].starts_with("review comment on src/lib.rs by reviewer: long long"));
        assert!(
            said[5].ends_with('…') && said[5].chars().count() < 260,
            "{}",
            said[5]
        );
        assert_eq!(said.len(), 6, "{said:?}");
        assert!(found.events[0]
            .pointer
            .starts_with("https://github.com/o/r/pull/7#"));
        assert!(polled(&mut github, &mut cursor).await.events.is_empty());
    }

    // What the agent posted through its `gh` is left out without the marker: by ID where `gh` gave one, else by its
    // text as GitHub stores it; only from the login it acts as, and only on the same repository.
    #[tokio::test]
    async fn what_the_agent_posted_through_its_gh_is_left_out_by_id_or_by_text() {
        let mut github = GitHub::new();
        let mut cursor = Cursor::default();
        polled(&mut github, &mut cursor).await;
        github.comment("agent", "By ID.", "2026-12-01T09:00:00Z");
        let by_id = github.comments.last().unwrap()["id"].as_u64();
        github.comment("agent", "By text.\r\nTwo lines.  ", "2026-12-01T09:01:00Z");
        github.review("agent", "COMMENTED", "Reviewed.", "2026-12-01T09:02:00Z");
        github.comment("agent", "Typed in the browser.", "2026-12-01T09:03:00Z");
        github.comment("stranger", "By text.\nTwo lines.", "2026-12-01T09:04:00Z");
        let posted = |id: Option<u64>, text: Option<&str>, repo: &str| Posted {
            repo: repo.into(),
            id,
            text: text.map(normalized),
            at: 0,
        };
        let posted = Mutex::new(vec![
            posted(by_id, None, "o/r"),
            posted(None, Some("By text.\nTwo lines."), "o/r"),
            posted(None, Some("Reviewed.\n"), "o/r"),
            posted(None, Some("Typed in the browser."), "o/other"),
        ]);
        let found = poll(
            &mut github,
            &pull(),
            None,
            &own(&posted),
            &mut cursor,
            1_000,
        )
        .await
        .unwrap();
        assert_eq!(
            lines(&found),
            [
                "comment by agent: Typed in the browser.",
                "comment by stranger: By text. Two lines."
            ]
        );
    }

    // The agent's `gh` posts, and the record of it arrives while a poll is fetching: the poll sorts what it fetched
    // against the records as they are then, so it leaves the comment out (it reported it once, under load in CI, when the
    // records were read as the poll began).
    #[tokio::test]
    async fn a_record_that_arrives_while_a_poll_fetches_still_leaves_the_comment_out() {
        struct RecordsMidPoll<'a> {
            github: GitHub,
            posted: &'a Mutex<Vec<Posted>>,
            record: Option<Posted>,
        }
        impl Fetch for RecordsMidPoll<'_> {
            async fn get(&mut self, path: &str, etag: Option<&str>) -> Result<Answer, String> {
                let answer = self.github.get(path, etag).await;
                if path.contains("/comments") {
                    if let Some(record) = self.record.take() {
                        self.posted.lock().unwrap().push(record);
                    }
                }
                answer
            }
            async fn as_token(&mut self, path: &str, token: &str) -> Result<Answer, String> {
                self.github.as_token(path, token).await
            }
            async fn as_app(
                &mut self,
                method: &str,
                path: &str,
                jwt: &str,
            ) -> Result<Answer, String> {
                self.github.as_app(method, path, jwt).await
            }
        }
        let mut github = GitHub::new();
        let mut cursor = Cursor::default();
        polled(&mut github, &mut cursor).await;
        github.comment("agent", "Posted through its gh.", "2026-12-01T09:00:00Z");
        let id = github.comments.last().unwrap()["id"].as_u64();
        github.comment("stranger", "From someone else.", "2026-12-01T09:01:00Z");
        let posted = none();
        let mut fetch = RecordsMidPoll {
            github,
            posted: &posted,
            record: Some(Posted {
                repo: "o/r".into(),
                id,
                text: None,
                at: 0,
            }),
        };
        let found = poll(&mut fetch, &pull(), None, &own(&posted), &mut cursor, 1_000)
            .await
            .unwrap();
        assert_eq!(lines(&found), ["comment by stranger: From someone else."]);
    }

    // GitHub lists oldest first: what is new is on the last page, which a conditional first page would hide.
    #[tokio::test]
    async fn new_items_past_the_first_page_are_reported() {
        let mut github = GitHub::new();
        github.page = 2;
        for minute in 0..5 {
            let made = format!("2026-12-01T08:0{minute}:00Z");
            github.comment("reviewer", "old", &made);
            github.review("reviewer", "COMMENTED", "old", &made);
            github.review_comment("reviewer", "a.rs", "old", &made);
        }
        let mut cursor = Cursor::default();
        assert!(polled(&mut github, &mut cursor).await.events.is_empty());
        github.review("reviewer", "APPROVED", "ship it", "2026-12-01T09:00:00Z");
        github.review_comment("reviewer", "a.rs", "nit", "2026-12-01T09:00:00Z");
        github.requests();
        assert_eq!(
            lines(&polled(&mut github, &mut cursor).await),
            [
                "review (approved) by reviewer: ship it",
                "review comment on a.rs by reviewer: nit"
            ]
        );
        // The reviews ran past a page, so their first page isn't asked conditionally.
        let asked = github.requests();
        assert!(
            asked.contains(&("repos/o/r/pulls/7/reviews?per_page=100".into(), false)),
            "{asked:?}"
        );
        for minute in 0..5 {
            github.comment(
                "reviewer",
                &format!("new {minute}"),
                &format!("2026-12-01T10:0{minute}:00Z"),
            );
        }
        assert_eq!(polled(&mut github, &mut cursor).await.events.len(), 5);
    }

    #[tokio::test]
    async fn a_push_is_reported_and_ci_once_every_check_workflow_and_status_of_the_new_head_has_finished(
    ) {
        let mut github = GitHub::new();
        let mut cursor = Cursor::default();
        assert!(
            polled(&mut github, &mut cursor).await.events.is_empty(),
            "no CI yet, nothing to say"
        );
        github.pull["head"]["sha"] = json!("bbbbbbb2222");
        github.check("lint", "completed", Some("success"), "2026-12-01T09:00:00Z");
        github.workflows = vec![
            json!({"id": 1, "name": "CI", "run_attempt": 1, "status": "in_progress", "conclusion": null}),
        ];
        github.statuses = vec![json!({"context": "deploy", "state": "pending"})];
        assert_eq!(
            lines(&polled(&mut github, &mut cursor).await),
            ["pushed bbbbbbb"]
        );
        // A job waiting for another has no check run yet: the workflow run still says CI isn't done.
        github.workflows[0]["status"] = json!("completed");
        github.workflows[0]["conclusion"] = json!("success");
        assert!(
            polled(&mut github, &mut cursor).await.events.is_empty(),
            "a status is pending"
        );
        github.statuses[0]["state"] = json!("failure");
        let found = polled(&mut github, &mut cursor).await;
        assert_eq!(lines(&found), ["CI failed: deploy"]);
        assert_eq!(
            found.events[0].pointer,
            "https://github.com/o/r/pull/7/checks"
        );
    }

    // A failed job is re-run on the same commit; the agent must hear that it passed.
    #[tokio::test]
    async fn a_rerun_that_changes_the_outcome_on_the_same_head_is_reported_again() {
        let mut github = GitHub::new();
        github.check("test", "completed", Some("failure"), "2026-12-01T08:00:00Z");
        github.check(
            "lint",
            "completed",
            Some("cancelled"),
            "2026-12-01T08:00:00Z",
        );
        let mut cursor = Cursor::default();
        assert_eq!(
            lines(&polled(&mut github, &mut cursor).await),
            ["CI failed: test (cancelled: lint)"]
        );
        github.check("test", "in_progress", None, "2026-12-01T09:00:00Z");
        github.check("lint", "completed", Some("success"), "2026-12-01T09:00:00Z");
        assert!(
            polled(&mut github, &mut cursor).await.events.is_empty(),
            "the re-run runs"
        );
        let rerun = github.checks.len() - 2;
        github.checks[rerun]["status"] = json!("completed");
        github.checks[rerun]["conclusion"] = json!("success");
        assert_eq!(
            lines(&polled(&mut github, &mut cursor).await),
            ["CI passed"]
        );
        assert!(polled(&mut github, &mut cursor).await.events.is_empty());
    }

    #[tokio::test]
    async fn a_merge_or_a_close_is_reported_and_ends_the_subscription() {
        for (merged, said) in [(true, "merged"), (false, "closed without merging")] {
            let mut github = GitHub::new();
            let mut cursor = Cursor::default();
            polled(&mut github, &mut cursor).await;
            github.comment("reviewer", "Thanks!", "2026-12-01T09:00:00Z");
            github.pull["state"] = json!("closed");
            github.pull["merged"] = json!(merged);
            let found = polled(&mut github, &mut cursor).await;
            assert_eq!(lines(&found), ["comment by reviewer: Thanks!", said]);
            assert!(found.ended);
        }
    }

    // A failure is never "nothing happened": the cursor stays, so the next poll finds what this one missed.
    #[tokio::test]
    async fn a_failed_poll_moves_nothing_and_says_why() {
        let mut github = GitHub::new();
        let mut cursor = Cursor::default();
        polled(&mut github, &mut cursor).await;
        github.comment("reviewer", "missed?", "2026-12-01T09:00:00Z");
        let before = cursor.clone();
        github.refusal = Some(Answer {
            status: 502,
            headers: BTreeMap::new(),
            body: json!({"message": "Server Error"}),
        });
        let failed = poll(
            &mut github,
            &pull(),
            None,
            &own(&none()),
            &mut cursor,
            1_000,
        )
        .await
        .unwrap_err();
        assert_eq!(
            failed.reason,
            "GitHub answered 502 for repos/o/r/pulls/7: Server Error"
        );
        assert_eq!(cursor, before);
        github.refusal = None;
        assert_eq!(
            lines(&polled(&mut github, &mut cursor).await),
            ["comment by reviewer: missed?"]
        );
    }

    #[tokio::test]
    async fn the_rate_limit_spent_fails_the_poll_until_its_reset_and_a_low_one_delays_the_next() {
        let mut github = GitHub::new();
        let mut cursor = Cursor::default();
        let limit = |left: &str| {
            vec![
                ("x-ratelimit-limit", "5000".to_owned()),
                ("x-ratelimit-remaining", left.to_owned()),
                ("x-ratelimit-reset", "1800000000".to_owned()),
            ]
        };
        github.headers = limit("4000");
        assert_eq!(polled(&mut github, &mut cursor).await.not_before, None);
        github.headers = limit("400");
        assert_eq!(
            polled(&mut github, &mut cursor).await.not_before,
            Some(1_800_000_000_000)
        );
        github.refusal = Some(Answer {
            status: 403,
            headers: limit("0")
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
            body: json!({"message": "API rate limit exceeded"}),
        });
        let failed = poll(
            &mut github,
            &pull(),
            None,
            &own(&none()),
            &mut cursor,
            1_000,
        )
        .await
        .unwrap_err();
        assert_eq!(failed.not_before, Some(1_800_000_000_000));
        assert!(
            failed
                .reason
                .starts_with("GitHub's rate limit for your login is spent until 2027-01-15"),
            "{}",
            failed.reason
        );
        github.refusal = Some(Answer {
            status: 429,
            headers: BTreeMap::from([("retry-after".to_owned(), "30".to_owned())]),
            body: Value::Null,
        });
        let failed = poll(
            &mut github,
            &pull(),
            None,
            &own(&none()),
            &mut cursor,
            1_000,
        )
        .await
        .unwrap_err();
        assert_eq!(failed.not_before, Some(31_000));
    }

    #[tokio::test]
    async fn the_identitys_login_is_given_at_each_poll_the_users_is_asked_and_neither_lingers() {
        let mut github = GitHub::new();
        github.user = None;
        let mut cursor = Cursor::default();
        let failed = poll(&mut github, &pull(), None, &own(&none()), &mut cursor, 0)
            .await
            .unwrap_err();
        assert!(
            failed.reason.contains("set a GitHub identity for you"),
            "{}",
            failed.reason
        );
        poll(
            &mut github,
            &pull(),
            Some("bot[bot]"),
            &own(&none()),
            &mut cursor,
            0,
        )
        .await
        .unwrap();
        github.comment(
            "bot[bot]",
            &format!("mine {}", marker("agent")),
            "2026-12-01T09:00:00Z",
        );
        let found = poll(
            &mut github,
            &pull(),
            Some("bot[bot]"),
            &own(&none()),
            &mut cursor,
            0,
        )
        .await
        .unwrap();
        assert!(found.events.is_empty(), "{found:?}");
        // The identity removed: the bot's login isn't kept for the user, whose `gh` still can't say.
        let failed = poll(&mut github, &pull(), None, &own(&none()), &mut cursor, 0)
            .await
            .unwrap_err();
        assert!(
            failed.reason.contains("set a GitHub identity"),
            "{}",
            failed.reason
        );
        // A cursor from before identities kept the `me` the agent named, which no poll reads.
        let old: Cursor =
            serde_json::from_value(json!({"me": "named-once", "primed": true})).unwrap();
        assert_eq!((old.user, old.acting_as), (None, None));
    }

    // gh 2.102's words, captured with no route to the host, a refused port and an unanswered address, as the poll keeps
    // them (the last line `gh` wrote, after `sources.rs`'s prefix).
    #[test]
    fn only_ghs_words_for_github_out_of_reach_are_unreachable() {
        for said in [
            "`gh api` failed: check your internet connection or https://githubstatus.com",
            "`gh api` failed: Get \"https://api.github.com/x\": dial tcp 127.0.0.1:9: connect: connection refused",
            "`gh api` failed: Get \"https://api.github.com/x\": dial tcp 10.255.255.1:443: i/o timeout",
            "`gh api` failed: Get \"https://api.github.com/x\": dial tcp: lookup api.github.com: no such host",
            "`/opt/homebrew/bin/gh api` took more than a minute",
        ] {
            assert!(is_unreachable(said), "{said}");
        }
        for said in [
            "`gh api` failed: HTTP 401: Bad credentials (https://api.github.com/x)",
            "`gh api` failed: HTTP 404: Not Found",
            "`gh api` failed: HTTP 502: Bad Gateway",
            "GitHub's rate limit is spent until 2026-12-04T12:00:00Z",
            "`gh api` failed",
            "",
        ] {
            assert!(!is_unreachable(said), "{said}");
        }
    }
}
