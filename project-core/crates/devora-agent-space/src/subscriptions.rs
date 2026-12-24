//! The agent's subscriptions: what it asked Devora to watch for it, each a source of notifications
//! (`crate::notifications`). The agent manages them itself, through the tools Devora serves it (`tools`, ADR-009):
//! `subscribe`, `list` and `unsubscribe`. Judgess judges a subscription's command when it is subscribed to,
//! as it would a Bash call of it; the command's runs after that are judged by nobody.
//!
//! A subscription is durable (the space's `subscriptions` table) and runs only while its agent does (`crate::sources`).
//! There is no tool to change one: what was subscribed is what runs, until it is unsubscribed.
//!
//! When a command next runs isn't kept: every launch of the agent (a resume, a restart, a reopened tab) runs each
//! of its commands at once, whatever its wait or how it was failing, and its hour's budget starts again. That is what
//! a watcher needs after a pause, and the tool's description says it, since it bears on the wait an agent chooses.
//!
//! - **A command** is run as the watch script was (`/bin/sh -c`, in the agent's space, with the environment its CLI
//!   was launched with): each line it prints is an event, and when it exits it is run again after its wait. This
//!   module decides what a run's end means (`Subscription::after_run`): the first failure is one event and the runs
//!   that keep failing none, so a broken command isn't a wake-up schedule, and the run that works again is one more;
//!   the wait doubles while it fails; and one that has failed long enough stops itself, saying so. A failure while
//!   the Mac is offline is counted but not told, since it is the Mac's state and not news. Nothing runs while the Mac
//!   sleeps, and a run its sleep cut short counts for nothing (`crate::sources`).
//! - **A pull request** on GitHub is polled through `gh`, as the agent's GitHub identity or, without one, as the user
//!   (`crate::github`, which says what it reports; `crate::github_identity`);
//!   a poll is a run, one that failed as a command's failed run, and its merge or close ends the subscription.
//! - **A timer** is one event at its time, an absolute one: one that came due while the agent was paused fires at its
//!   next launch.
//! - **Once**: a command subscription that ends with its first run that succeeds, delivering what that run printed;
//!   failing is its normal state until then, so its failures are not reported. A timer is always once.
//!
//! Time is the wall clock's, since the Mac sleeps: a timer set for 09:00 fires when the Mac wakes at 09:30, and a
//! wait doesn't stretch by a sleep. That is also why a subscription stops itself only after `STOP_AFTER_RUNS` failed
//! runs as well as `STOP_AFTER`: a weekend asleep makes any failure look a day old.

use crate::github::{self, PullRequest};
use devora_agent::session::tools::Tool;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// The most subscriptions one agent holds.
pub const LIMIT: usize = 20;

/// The shortest wait between two runs of a command, so one that exits at once can't spin; and the wait when none is
/// given.
pub const SHORTEST_WAIT: u64 = 5;
pub const USUAL_WAIT: u64 = 60;
/// The longest wait or timer an agent may ask for: beyond a year it is a mistake, and the arithmetic stays far from
/// its limits.
pub const FARTHEST: u64 = 366 * 24 * 60 * 60;
/// The longest the wait grows to while a command keeps failing.
const LONGEST_WAIT: u64 = 15 * 60;

/// A subscription that has failed this many runs in a row, the first of them this long ago, stops itself.
const STOP_AFTER_RUNS: u32 = 20;
const STOP_AFTER: u64 = 24 * 60 * 60 * 1000;

/// The most events one command subscription may queue in `BUDGET_WINDOW`; past it, it is stopped, saying so.
pub const BUDGET: usize = 200;
pub(crate) const BUDGET_WINDOW: u64 = 60 * 60 * 1000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    /// A command line, and the seconds to wait after a run before the next.
    Command { command: String, wait: u64 },
    /// A wall-clock time, in Unix milliseconds.
    Timer { at: u64 },
    /// A GitHub pull request. One stored before the identity was the user's setting also has the `gh` and `me` the
    /// agent named, which reading ignores.
    PullRequest { pull: PullRequest },
}

impl Source {
    /// What runs, as the agent is told of it when it fails.
    fn runs(&self) -> &'static str {
        match self {
            Source::PullRequest { .. } => "Polling the pull request",
            _ => "The command",
        }
    }
}

/// How a subscription's runs have gone, which `list` shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// When its latest run ended, in Unix milliseconds.
    pub last_run: Option<u64>,
    /// Since when its runs fail, how many have in a row, and what the latest said.
    pub failing_since: Option<u64>,
    pub failed_runs: u32,
    pub last_failure: Option<String>,
    /// Why Devora stopped it; it runs no more until it is subscribed again.
    pub stopped: Option<String>,
    /// The failing runs so far were all while the Mac was offline, which isn't news (`Run::offline`), so the agent
    /// wasn't told: the run that works again then isn't news either. Absent, in a state saved before it existed, the
    /// agent was told, as it always was.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub untold: bool,
    /// How many of `failed_runs` failed while the Mac was online: only those count toward stopping it, so a day
    /// offline, with a network that comes and goes, doesn't stop what never failed for itself.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub failed_online: u32,
    /// What a pull request's polls have seen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github: Option<Box<github::Cursor>>,
}

fn is_zero(count: &u32) -> bool {
    *count == 0
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subscription {
    pub id: i64,
    /// What its events are about, which a batch groups them under.
    pub subject: String,
    pub source: Source,
    pub once: bool,
    pub state: State,
}

/// A line a command printed, as it came but for the whitespace around it: at most `sources`' read limit of one line
/// (64 KiB), `cut` when it was longer. An agent is told it as a notification, made one short line; a structured
/// subscription of the user's reads it whole (`devora-core`'s `user_subscriptions`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Printed {
    pub line: String,
    pub cut: bool,
}

/// How one run of a command, or one poll, ended.
pub(crate) struct Run {
    pub succeeded: bool,
    /// What it printed, a line each.
    pub lines: Vec<Printed>,
    /// How it failed: its exit, and the end of what it wrote to stderr.
    pub failure: String,
    /// What it watches is over (a pull request merged or closed), which ends the subscription.
    pub ended: bool,
    /// The next run waits at least until then (Unix ms), for GitHub's rate limit.
    pub not_before: Option<u64>,
    /// It failed while the Mac was offline (`crate::inbox::SystemState`), which the agent isn't told: it is counted,
    /// and its subscription runs again once the Mac is back online.
    pub offline: bool,
}

/// What follows a run.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Next {
    /// What the command printed, to queue first.
    pub printed: Vec<Printed>,
    /// What Devora says of the run, to queue after it.
    pub events: Vec<String>,
    pub then: Then,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Then {
    /// Run again at this time.
    RunAt(u64),
    /// The subscription is over: a one-off that succeeded.
    End,
    /// It stopped itself (`State::stopped` says why) and stays listed.
    Stop,
}

impl Subscription {
    /// Folds a run of this command subscription, or a poll of this pull request, that ended at `now` into its state,
    /// and says what follows.
    pub(crate) fn after_run(&mut self, now: u64, run: Run) -> Next {
        let wait = match &self.source {
            Source::Command { wait, .. } => *wait,
            Source::PullRequest { .. } => github::POLL,
            Source::Timer { .. } => {
                return Next {
                    printed: vec![],
                    events: vec![],
                    then: Then::End,
                }
            }
        };
        let runs = self.source.runs();
        let not_before = run.not_before.unwrap_or(0);
        self.state.last_run = Some(now);
        if run.succeeded {
            let failed = std::mem::take(&mut self.state.failed_runs);
            let told = failed > 0 && !std::mem::take(&mut self.state.untold);
            self.state.failed_online = 0;
            self.state.failing_since = None;
            self.state.last_failure = None;
            if self.once {
                let events = if run.lines.is_empty() {
                    vec!["The command succeeded.".into()]
                } else {
                    vec![]
                };
                return Next {
                    printed: run.lines,
                    events,
                    then: Then::End,
                };
            }
            let printed = run.lines;
            let mut events = vec![];
            if told {
                events.push(format!(
                    "{runs} works again, after {failed} failed {}.",
                    if failed == 1 { "run" } else { "runs" }
                ));
            }
            if run.ended {
                return Next {
                    printed,
                    events,
                    then: Then::End,
                };
            }
            return Next {
                printed,
                events,
                then: Then::RunAt(
                    now.saturating_add(wait.saturating_mul(1000))
                        .max(not_before),
                ),
            };
        }
        self.state.failed_runs += 1;
        let since = *self.state.failing_since.get_or_insert(now);
        self.state.last_failure = Some(run.failure.clone());
        let mut events = vec![];
        let first = self.state.failed_runs == 1;
        if run.offline {
            self.state.untold |= first;
        } else {
            self.state.failed_online += 1;
        }
        // Until a one-off's run succeeds, failing is what it is expected to do.
        if (first || self.state.untold) && !run.offline && !self.once {
            self.state.untold = false;
            events.push(format!(
                "{runs} failed ({}). Devora keeps {} and tells you when it works again.",
                run.failure,
                if matches!(self.source, Source::PullRequest { .. }) {
                    "polling it"
                } else {
                    "running it"
                }
            ));
        }
        if self.state.failed_online >= STOP_AFTER_RUNS && now.saturating_sub(since) >= STOP_AFTER {
            let reason = format!(
                "it failed {} runs in a row over more than a day",
                self.state.failed_runs
            );
            events.push(format!(
                "Devora stopped this subscription: {reason}. Subscribe again once it can work."
            ));
            self.state.stopped = Some(reason);
            return Next {
                printed: vec![],
                events,
                then: Then::Stop,
            };
        }
        // A one-off keeps its wait: failing is what it does until the run it waits for, and "tried every 30 s" is
        // what it was told. A lasting one backs off.
        let wait = if self.once {
            wait
        } else {
            wait.saturating_mul(1 << (self.state.failed_runs - 1).min(16))
                .clamp(wait, LONGEST_WAIT.max(wait))
        };
        Next {
            printed: vec![],
            events,
            then: Then::RunAt(
                now.saturating_add(wait.saturating_mul(1000))
                    .max(not_before),
            ),
        }
    }

    /// One line of `list`.
    fn described(&self) -> String {
        let source = match &self.source {
            Source::Command { command, wait } => format!(
                "command `{command}`, {}",
                if self.once {
                    format!("until it succeeds once, tried every {wait} s")
                } else {
                    format!("run again {wait} s after each run")
                }
            ),
            Source::Timer { at } => format!("timer for {}", rfc3339(*at)),
            Source::PullRequest { pull } => format!(
                "pull request {}, polled every {} s as {}",
                pull.label(),
                github::POLL,
                self.state
                    .github
                    .as_ref()
                    .and_then(|cursor| cursor.acting_as.as_deref())
                    .unwrap_or("the login `gh` uses")
            ),
        };
        let mut line = format!("#{}: {source}; about \"{}\"", self.id, self.subject);
        if let Some(ran) = self.state.last_run {
            line.push_str(&format!("; last run ended {}", rfc3339(ran)));
        }
        if let (Some(since), Some(failure)) = (self.state.failing_since, &self.state.last_failure) {
            line.push_str(&format!(
                "; failing since {} ({} runs): {failure}",
                rfc3339(since),
                self.state.failed_runs
            ));
        }
        if let Some(reason) = &self.state.stopped {
            line.push_str(&format!("; STOPPED: {reason}"));
        }
        line
    }
}

/// What `list` answers.
pub(crate) fn listed(subscriptions: &[Subscription]) -> String {
    if subscriptions.is_empty() {
        return "You have no subscriptions.".into();
    }
    subscriptions
        .iter()
        .map(Subscription::described)
        .collect::<Vec<_>>()
        .join("\n")
}

/// What `subscribe` was asked for.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Asked {
    pub subject: String,
    pub source: Source,
    pub once: bool,
}

impl Asked {
    /// Reads `subscribe`'s arguments at `now`; the error is what the agent is told.
    pub fn read(arguments: &Value, now: u64) -> Result<Self, String> {
        let text = |key: &str| {
            arguments[key]
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty())
        };
        let subject = text("subject")
            .ok_or("subscribe needs a `subject`: what the events are about")?
            .to_owned();
        let sources = [
            text("command").is_some(),
            text("pull_request").is_some(),
            text("at").is_some(),
            !arguments["in_seconds"].is_null(),
        ];
        if sources.iter().filter(|given| **given).count() != 1 {
            return Err(
                "subscribe needs exactly one of `command`, `pull_request`, `at` and `in_seconds`"
                    .into(),
            );
        }
        if !arguments["gh"].is_null() || !arguments["me"].is_null() {
            return Err(
                "subscribe takes no `gh` or `me`: Devora polls as the GitHub identity your user set for you, or as \
                 your user"
                    .into(),
            );
        }
        if let Some(pull) = text("pull_request") {
            if !arguments["every_seconds"].is_null() || !arguments["once"].is_null() {
                return Err(format!(
                    "a `pull_request` is polled every {} s until it is merged or closed; `every_seconds` and `once` \
                     are for a `command`",
                    github::POLL
                ));
            }
            let pull = PullRequest::read(pull).ok_or(
                "`pull_request` is owner/name#123, or the pull request's URL on github.com",
            )?;
            return Ok(Self {
                subject,
                source: Source::PullRequest { pull },
                once: false,
            });
        }
        if let Some(command) = text("command") {
            let wait = match &arguments["every_seconds"] {
                Value::Null => USUAL_WAIT,
                wait => wait
                    .as_u64()
                    .filter(|wait| (SHORTEST_WAIT..=FARTHEST).contains(wait))
                    .ok_or(format!(
                        "`every_seconds` is a whole number of seconds, from {SHORTEST_WAIT} to a year's"
                    ))?,
            };
            return Ok(Self {
                subject,
                source: Source::Command {
                    command: command.to_owned(),
                    wait,
                },
                once: arguments["once"].as_bool().unwrap_or(false),
            });
        }
        if !arguments["every_seconds"].is_null() {
            return Err("`every_seconds` is for a `command`; a timer fires once".into());
        }
        let at = match text("at") {
            Some(at) => unix_ms(at).ok_or(
                "`at` is a time with its UTC offset, as in 2026-12-01T09:00:00+02:00 or 2026-12-01T07:00:00Z",
            )?,
            None => arguments["in_seconds"]
                .as_u64()
                .filter(|seconds| *seconds <= FARTHEST)
                .map(|seconds| now.saturating_add(seconds * 1000))
                .ok_or("`in_seconds` is a whole number of seconds, a year's at most")?,
        };
        Ok(Self {
            subject,
            source: Source::Timer { at },
            once: true,
        })
    }

    /// What the agent named `agent` is told when its subscription `id` is made.
    pub fn confirmed(&self, id: i64, agent: &str) -> String {
        match &self.source {
            Source::Command { command, wait } => format!(
                "Subscribed (#{id}). Devora runs `{command}` in your space while you run, and each line it prints \
                 reaches you as a notification about \"{}\"; {}. Devora stops it while you are paused.",
                self.subject,
                if self.once {
                    format!("it ends with the first run that succeeds, tried every {wait} s")
                } else {
                    format!("after each run it waits {wait} s and runs it again")
                }
            ),
            Source::Timer { at } => format!(
                "Subscribed (#{id}). You'll get one notification about \"{}\" at {}, or when you next run after that.",
                self.subject,
                rfc3339(*at)
            ),
            Source::PullRequest { pull } => format!(
                "Subscribed (#{id}). Devora polls {} every {} s while you run, and tells you about \
                 \"{}\" of each new comment, review and review comment, each push, CI once it has finished, and the \
                 merge or close, which ends the subscription. What you post there with `gh` is known to be yours; end \
                 anything you post another way with `{}`.",
                pull.label(),
                github::POLL,
                self.subject,
                github::marker(agent)
            ),
        }
    }
}

/// The tools Devora serves an agent for its subscriptions.
pub(crate) fn tools() -> Vec<Tool> {
    vec![
        crate::submit::tool(),
        Tool {
            name: "subscribe".into(),
            description: format!(
                "Ask Devora to watch something for you and tell you by a notification, instead of keeping a \
                 background task alive to wait for it. Notifications reach you as a prompt from Devora once you are \
                 idle, also after a pause or a restart. Give a `subject` and exactly one source. \
                 `command`: a shell command Devora runs in your space; each line it prints is one notification, and \
                 when it exits Devora runs it again after `every_seconds` (default {USUAL_WAIT}); it also runs it at \
                 once each time you start running again (after a pause, a restart). So the command \
                 should print only what is new and worth waking you for, and may block until there is something. \
                 With `once`, the subscription ends with the first run that exits 0 (\"tell me when this succeeds\"). \
                 `pull_request` (owner/name#123, or its URL): Devora polls a GitHub pull request every {poll} s, as \
                 your `gh` acts (the GitHub identity your user set for you, or your user), and tells you of each new \
                 comment, review and review comment (not edits, and not your own: what you post with `gh` is \
                 recognized; anything else you post there should end with your marker, which the answer gives you; \
                 your pushes are reported too), each push, CI once every check, workflow \
                 run and status of the head has finished (again if a re-run changes the outcome), and the merge or \
                 close, which ends the subscription. A required check that hasn't started yet can't be seen. \
                 `at` (a time with its UTC offset) or `in_seconds`: a timer, one notification at that time. \
                 At most {LIMIT} subscriptions; a command may queue at most {BUDGET} notifications an hour.",
                poll = github::POLL
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "subject": {"type": "string", "description": "What the notifications are about; they are grouped under it."},
                    "command": {"type": "string", "description": "A shell command line, run with /bin/sh -c in your space."},
                    "every_seconds": {"type": "integer", "minimum": SHORTEST_WAIT, "description": "For a command: the wait after a run before the next."},
                    "once": {"type": "boolean", "description": "For a command: end the subscription with its first run that succeeds."},
                    "pull_request": {"type": "string", "description": "A GitHub pull request to watch: owner/name#123, or its URL."},
                    "at": {"type": "string", "description": "A timer's time with its UTC offset, e.g. 2026-12-01T09:00:00+02:00."},
                    "in_seconds": {"type": "integer", "minimum": 0, "description": "A timer's time, as seconds from now."},
                },
                "required": ["subject"],
            }),
        },
        Tool {
            name: "list".into(),
            description: "List your subscriptions: each one's number, source, last run, and failure if it is failing or was stopped.".into(),
            input_schema: json!({"type": "object", "properties": {}}),
        },
        Tool {
            name: "unsubscribe".into(),
            description: "End one of your subscriptions, by its number from `list`. To change a subscription, end it and subscribe again.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {"id": {"type": "integer", "description": "The subscription's number."}},
                "required": ["id"],
            }),
        },
    ]
}

/// Days since 1970-01-01 of a civil date (Howard Hinnant's `days_from_civil`).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let day_of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The Unix milliseconds of an RFC 3339 time that names its offset (`Z` or `±hh:mm`); seconds are optional, and
/// fractions of one are dropped. None for anything else, a time with no offset included: whose clock it meant
/// can't be guessed.
pub(crate) fn unix_ms(text: &str) -> Option<u64> {
    let (date, rest) = text.split_once(['T', 't', ' '])?;
    let split = rest.rfind(['Z', 'z', '+', '-'])?;
    let (time, offset) = rest.split_at(split);
    let number = |text: &str| text.parse::<i64>().ok().filter(|_| text.len() <= 4);
    let mut date = date.split('-').map(number);
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    let mut time = time.split('.').next()?.split(':').map(number);
    let (hour, minute) = (time.next()??, time.next()??);
    let second = time.next().unwrap_or(Some(0))?;
    let valid = date.next().is_none()
        && time.next().is_none()
        && (1..=12).contains(&month)
        && (1..=31).contains(&day)
        && (0..24).contains(&hour)
        && (0..60).contains(&minute)
        && (0..=60).contains(&second);
    if !valid {
        return None;
    }
    let offset = match offset {
        "Z" | "z" => 0,
        offset => {
            let (hours, minutes) = offset[1..].split_once(':')?;
            let seconds = number(hours)? * 3600 + number(minutes)? * 60;
            if offset.starts_with('-') {
                -seconds
            } else {
                seconds
            }
        }
    };
    let days = days_from_civil(year, month, day);
    // A day its month doesn't have (February 31) would read as one of the next month's.
    let date = u64::try_from(days)
        .ok()
        .map(|days| rfc3339(days * 86_400_000))?;
    if date[..10] != format!("{year:04}-{month:02}-{day:02}") {
        return None;
    }
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second - offset;
    u64::try_from(seconds).ok().map(|seconds| seconds * 1000)
}

/// `at` (Unix milliseconds) as an RFC 3339 time in UTC, to the second.
pub(crate) fn rfc3339(at: u64) -> String {
    let seconds = (at / 1000) as i64;
    let (days, of_day) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    // Howard Hinnant's `civil_from_days`.
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        of_day / 3600,
        of_day % 3600 / 60,
        of_day % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = 60 * 60 * 1000;

    fn command(wait: u64, once: bool) -> Subscription {
        Subscription {
            id: 1,
            subject: "PR #7".into(),
            source: Source::Command {
                command: "watch".into(),
                wait,
            },
            once,
            state: State::default(),
        }
    }

    fn ran(lines: &[&str]) -> Run {
        Run {
            succeeded: true,
            lines: lines
                .iter()
                .map(|line| Printed {
                    line: (*line).to_owned(),
                    cut: false,
                })
                .collect(),
            failure: String::new(),
            ended: false,
            not_before: None,
            offline: false,
        }
    }

    fn said(printed: &[Printed]) -> Vec<&str> {
        printed
            .iter()
            .map(|printed| printed.line.as_str())
            .collect()
    }

    fn failed() -> Run {
        Run {
            succeeded: false,
            lines: vec![Printed {
                line: "half a line".into(),
                cut: false,
            }],
            failure: "exit code 2: no such host".into(),
            ended: false,
            not_before: None,
            offline: false,
        }
    }

    #[test]
    fn a_run_that_succeeds_delivers_its_lines_and_is_run_again_after_the_wait() {
        let mut subscription = command(60, false);
        let next = subscription.after_run(1_000, ran(&["CI passed", "merged"]));
        assert_eq!(said(&next.printed), ["CI passed", "merged"]);
        assert!(next.events.is_empty());
        assert_eq!(next.then, Then::RunAt(61_000));
        assert_eq!(subscription.state.last_run, Some(1_000));
    }

    // A command that keeps failing must not wake the agent at every run: each wake is a turn.
    #[test]
    fn a_failing_command_says_so_once_backs_off_and_says_when_it_works_again() {
        let mut subscription = command(60, false);
        let first = subscription.after_run(0, failed());
        assert_eq!(first.events.len(), 1);
        assert!(first.events[0].starts_with("The command failed (exit code 2: no such host)."));
        assert_eq!(first.then, Then::RunAt(60_000));
        let waits: Vec<Then> = (0..5)
            .map(|_| {
                let next = subscription.after_run(0, failed());
                assert!(next.events.is_empty(), "{:?}", next.events);
                next.then
            })
            .collect();
        assert_eq!(
            waits,
            [120, 240, 480, 900, 900].map(|seconds| Then::RunAt(seconds * 1000))
        );
        assert_eq!(subscription.state.failed_runs, 6);
        assert_eq!(
            subscription.state.last_failure.as_deref(),
            Some("exit code 2: no such host")
        );

        let recovered = subscription.after_run(5_000, ran(&["CI passed"]));
        assert_eq!(said(&recovered.printed), ["CI passed"]);
        assert_eq!(
            recovered.events,
            ["The command works again, after 6 failed runs."]
        );
        assert_eq!(recovered.then, Then::RunAt(65_000));
        assert_eq!(
            subscription.state,
            State {
                last_run: Some(5_000),
                ..State::default()
            }
        );
    }

    // The Mac sleeps: after a weekend asleep or offline, a failure looks days old by the wall clock, and must not
    // stop every subscription at the first look.
    #[test]
    fn a_subscription_stops_itself_only_after_many_failed_runs_over_more_than_a_day() {
        let mut slept = command(60, false);
        slept.after_run(0, failed());
        slept.after_run(1_000, failed());
        let after_the_weekend = slept.after_run(72 * HOUR, failed());
        assert!(matches!(after_the_weekend.then, Then::RunAt(_)));
        assert_eq!(slept.state.stopped, None);

        let mut busy = command(60, false);
        for run in 0..25 {
            assert!(matches!(
                busy.after_run(run * 1_000, failed()).then,
                Then::RunAt(_)
            ));
        }
        assert_eq!(busy.state.stopped, None, "many runs, but within a minute");

        let stopped = busy.after_run(25 * HOUR, failed());
        assert_eq!(stopped.then, Then::Stop);
        assert_eq!(stopped.events.len(), 1);
        assert!(stopped.events[0].starts_with(
            "Devora stopped this subscription: it failed 26 runs in a row over more than a day."
        ));
        assert!(busy.state.stopped.is_some());
        assert!(listed(&[busy]).contains("STOPPED: it failed 26 runs"));
    }

    // A day offline with a network that comes and goes runs a subscription at each return: those failures are the
    // Mac's, so they neither stop it nor are told, and it stops only for failing while online.
    #[test]
    fn failures_while_offline_dont_stop_a_subscription() {
        let offline = || Run {
            offline: true,
            ..failed()
        };
        let mut travelling = command(60, false);
        for run in 0..30 {
            let next = travelling.after_run(run * HOUR, offline());
            assert!(next.events.is_empty(), "run {run}: {:?}", next.events);
            assert!(matches!(next.then, Then::RunAt(_)));
        }
        assert_eq!(travelling.state.stopped, None);
        let back = travelling.after_run(31 * HOUR, failed());
        assert_eq!(back.events.len(), 1, "the first failure online is told");
        assert!(back.events[0].starts_with("The command failed"));
        assert_eq!(travelling.state.stopped, None);
    }

    // A subscription failing when Devora was updated had its failure told: its recovery is told too.
    #[test]
    fn a_failing_state_saved_before_offline_failures_existed_counts_as_told() {
        let mut subscription = command(60, false);
        subscription.state = serde_json::from_str(
            r#"{"last_run":5,"failing_since":1,"failed_runs":3,"last_failure":"x","stopped":null}"#,
        )
        .unwrap();
        assert!(subscription.after_run(10, failed()).events.is_empty());
        assert_eq!(
            subscription.after_run(20, ran(&[])).events,
            ["The command works again, after 4 failed runs."]
        );
    }

    // The times are the agent's numbers and the wall clock's: nothing may wrap into the past, where a command
    // would run again at once.
    #[test]
    fn a_run_at_the_end_of_time_is_followed_by_no_earlier_one() {
        let mut subscription = command(FARTHEST, false);
        assert_eq!(
            subscription.after_run(u64::MAX - 5, ran(&[])).then,
            Then::RunAt(u64::MAX)
        );
        assert_eq!(
            subscription.after_run(u64::MAX - 5, failed()).then,
            Then::RunAt(u64::MAX)
        );
    }

    #[test]
    fn a_one_off_reports_no_failure_and_ends_with_the_first_run_that_succeeds() {
        let mut subscription = command(30, true);
        for _ in 0..8 {
            let next = subscription.after_run(0, failed());
            assert!(next.events.is_empty(), "{:?}", next.events);
            assert_eq!(
                next.then,
                Then::RunAt(30_000),
                "it is tried as often as it was told, however long it fails"
            );
        }
        let done = subscription.after_run(9_000, ran(&[]));
        assert_eq!(done.events, ["The command succeeded."]);
        assert_eq!(done.then, Then::End);
        let mut printing = command(30, true);
        let printed = printing.after_run(0, ran(&["built"]));
        assert_eq!(said(&printed.printed), ["built"]);
        assert!(printed.events.is_empty(), "what it printed says it");
    }

    #[test]
    fn subscribe_takes_one_source_and_a_timer_stores_an_absolute_time() {
        let now = 1_000_000;
        let asked = |arguments: Value| Asked::read(&arguments, now);
        assert_eq!(
            asked(json!({"subject":"PR #7","command":" ./watch ","every_seconds":10})).unwrap(),
            Asked {
                subject: "PR #7".into(),
                source: Source::Command {
                    command: "./watch".into(),
                    wait: 10
                },
                once: false
            }
        );
        let usual = asked(json!({"subject":"s","command":"c","once":true})).unwrap();
        assert_eq!(
            (usual.source, usual.once),
            (
                Source::Command {
                    command: "c".into(),
                    wait: 60
                },
                true
            )
        );
        assert_eq!(
            asked(json!({"subject":"s","in_seconds":7200}))
                .unwrap()
                .source,
            Source::Timer {
                at: now + 7_200_000
            }
        );
        let timed = asked(json!({"subject":"s","at":"2026-12-01T09:00:00+02:00"})).unwrap();
        assert_eq!(
            timed.source,
            Source::Timer {
                at: 1_796_108_400_000
            }
        );
        assert!(timed.once);
        assert!(timed
            .confirmed(4, "builder")
            .contains("at 2026-12-01T07:00:00Z"));

        for refused in [
            json!({"command":"c"}),
            json!({"subject":"s"}),
            json!({"subject":"s","command":"c","in_seconds":5}),
            json!({"subject":"s","command":"c","every_seconds":1}),
            json!({"subject":"s","in_seconds":5,"every_seconds":60}),
            json!({"subject":"s","at":"tomorrow at nine"}),
            json!({"subject":"s","at":"2026-12-01T09:00:00"}),
            json!({"subject":"s","in_seconds":u64::MAX}),
            json!({"subject":"s","in_seconds":400 * 86_400}),
            json!({"subject":"s","command":"c","every_seconds":u64::MAX}),
            json!({"subject":"s","command":"c","pull_request":"o/r#7"}),
            json!({"subject":"s","pull_request":"o/r"}),
            json!({"subject":"s","pull_request":"o/r#7","every_seconds":60}),
            json!({"subject":"s","pull_request":"o/r#7","once":true}),
            json!({"subject":"s","command":"c","me":"bot"}),
            json!({"subject":"s","pull_request":"o/r#7","gh":"~/bin/gh-wrapper"}),
            json!({"subject":"s","pull_request":"o/r#7","me":"bot[bot]"}),
        ] {
            assert!(asked(refused.clone()).is_err(), "{refused}");
        }
    }

    #[test]
    fn subscribe_takes_a_pull_request_and_reads_one_stored_with_the_gh_and_login_it_once_took() {
        let asked = |arguments: Value| Asked::read(&arguments, 0).unwrap();
        let usual =
            asked(json!({"subject":"PR #7","pull_request":"https://github.com/o/r/pull/7"}));
        assert_eq!(
            usual.source,
            Source::PullRequest {
                pull: PullRequest::read("o/r#7").unwrap()
            }
        );
        assert!(!usual.once);
        let confirmed = usual.confirmed(3, "builder");
        assert!(
            confirmed.starts_with("Subscribed (#3). Devora polls o/r#7 every 120 s while you run")
        );
        assert!(
            confirmed.ends_with(
                "end anything you post another way with `<!-- devora-agent:builder -->`."
            ),
            "{confirmed}"
        );
        let stored = json!({"PullRequest": {"pull": {"repo": "o/r", "number": 7}, "gh": "~/bin/gh-wrapper", "me": "bot[bot]"}});
        assert_eq!(
            serde_json::from_value::<Source>(stored).unwrap(),
            Source::PullRequest {
                pull: PullRequest::read("o/r#7").unwrap()
            }
        );
    }

    // A poll is a run: a failed one says so once, as a command's does, and the merge ends the subscription.
    #[test]
    fn a_pull_requests_polls_fail_and_recover_as_runs_do_and_its_close_ends_it() {
        let mut subscription = Subscription {
            id: 1,
            subject: "PR #7".into(),
            source: Source::PullRequest {
                pull: PullRequest::read("o/r#7").unwrap(),
            },
            once: false,
            state: State::default(),
        };
        let first = subscription.after_run(0, failed());
        assert_eq!(
            first.events,
            ["Polling the pull request failed (exit code 2: no such host). Devora keeps polling it and tells you \
              when it works again."]
        );
        assert_eq!(first.then, Then::RunAt(120_000));
        let limited = subscription.after_run(
            1_000,
            Run {
                not_before: Some(3_600_000),
                offline: false,
                ..failed()
            },
        );
        assert!(limited.events.is_empty());
        assert_eq!(limited.then, Then::RunAt(3_600_000));
        let back = subscription.after_run(4_000_000, ran(&[]));
        assert_eq!(
            back.events,
            ["Polling the pull request works again, after 2 failed runs."]
        );
        assert_eq!(back.then, Then::RunAt(4_120_000));
        let merged = subscription.after_run(
            5_000_000,
            Run {
                ended: true,
                ..ran(&[])
            },
        );
        assert_eq!(merged.then, Then::End);
    }

    #[test]
    fn a_time_reads_with_its_offset_and_writes_in_utc() {
        assert_eq!(unix_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(unix_ms("2026-12-01T07:00:00Z"), Some(1_796_108_400_000));
        assert_eq!(unix_ms("2026-12-01T09:00+02:00"), Some(1_796_108_400_000));
        assert_eq!(
            unix_ms("2026-11-30T23:30:00.250-07:30"),
            Some(1_796_108_400_000)
        );
        assert_eq!(unix_ms("2024-02-29 12:00:00Z"), Some(1_709_208_000_000));
        for wrong in [
            "",
            "2026-12-01",
            "2026-12-01T09:00:00",
            "2026-13-01T09:00:00Z",
            "09:00Z",
            "2026-12-01T25:00Z",
            "2026-02-31T09:00:00Z",
            "2025-02-29T09:00:00Z",
        ] {
            assert_eq!(unix_ms(wrong), None, "{wrong}");
        }
        for at in [0, 1_796_108_400_000, 1_709_208_000_000, 951_782_400_000] {
            assert_eq!(unix_ms(&rfc3339(at)), Some(at));
        }
        assert_eq!(rfc3339(1_709_208_000_000), "2024-02-29T12:00:00Z");
    }

    #[test]
    fn the_list_says_each_subscriptions_source_and_how_its_runs_go() {
        assert_eq!(listed(&[]), "You have no subscriptions.");
        let mut failing = command(60, false);
        failing.after_run(1_709_208_000_000, failed());
        let timer = Subscription {
            id: 2,
            subject: "Stand-up".into(),
            source: Source::Timer {
                at: 1_796_108_400_000,
            },
            once: true,
            state: State::default(),
        };
        assert_eq!(
            listed(&[failing, timer]),
            "#1: command `watch`, run again 60 s after each run; about \"PR #7\"; last run ended 2024-02-29T12:00:00Z; \
             failing since 2024-02-29T12:00:00Z (1 runs): exit code 2: no such host\n\
             #2: timer for 2026-12-01T07:00:00Z; about \"Stand-up\""
        );
    }
}
