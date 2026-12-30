//! What the user sees of an agent's subscriptions and queue (`Inbox`): the facts, read through whoever holds the space
//! (`SpaceHandle::inbox` for a running agent, `Space::inbox` otherwise), which `devora-core` words.
//!
//! A subscription's health says whether the user can help, not only whether it fails:
//! - **Stopped** (Devora stopped it) always can.
//! - **Offline:** a failure while the Mac is offline, or a pull request's poll that couldn't reach GitHub
//!   (`github::is_unreachable`, the one place a failure's text decides), is the system's normal state.
//! - **Failing** and **Warning:** a failure while online. It counts only while the Mac is online and attended (awake,
//!   and not locked): the attended clock (`attended_now`) runs only then, and a failing subscription's mark is that
//!   clock at its first failed run that ended while it ran (`Marks`, kept by `Sources`'s tasks). It is a Warning once
//!   the clock has moved `WARN_AFTER` past its mark; until then it is Failing, which the user isn't asked to look at.
//!   The marks are in memory: after a relaunch the time counts again from the next failed run, and a paused agent's
//!   failing subscriptions, which run no more until it does, are Failing.
//!
//! Where the system's state comes from is the host's to say (`set_system_state`): the macOS app reads it from the system. A host
//! that never says has it online and attended, so nothing is left out of the count.

use crate::subscriptions::{Source, Subscription};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;
use tokio::sync::watch;

/// How long a failure while online and attended lasts before it asks for the user.
pub const WARN_AFTER: u64 = 10 * 60 * 1000;

/// `WARN_AFTER` for a launch in `environment`: a test run may shorten it (`DEVORA_TEST_WARN_AFTER_MS`).
pub fn warn_after(environment: &std::collections::BTreeMap<String, String>) -> u64 {
    let variable = |name: &str| environment.get(name).map(String::as_str);
    match variable("DEVORA_TEST_WARN_AFTER_MS").and_then(|ms| ms.parse().ok()) {
        Some(ms) if variable("DEVORA_TEST_MODE") == Some("1") => ms,
        _ => WARN_AFTER,
    }
}

/// What the host says of the Mac: whether it reaches the network, whether someone is at it (awake, not locked), and
/// whether it is awake at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemState {
    pub online: bool,
    pub attended: bool,
    /// Between the Mac's waking and its going to sleep, as macOS tells apps; a dark wake (Power Nap, network
    /// maintenance), which runs processes for seconds at a time while the lid is closed, isn't. No subscription runs
    /// while it is false (`crate::sources`), since a run then fails for the sleep, not for what it watches. A locked
    /// Mac that is awake runs them: agents work on through the night with the screen locked.
    pub awake: bool,
}

impl Default for SystemState {
    fn default() -> Self {
        Self {
            online: true,
            attended: true,
            awake: true,
        }
    }
}

impl SystemState {
    fn counts(&self) -> bool {
        self.online && self.attended
    }
}

/// The attended clock: milliseconds the Mac spent online and attended, on a clock of the caller's (`at`, `set`).
#[derive(Clone, Debug)]
pub(crate) struct AttendedClock {
    state: SystemState,
    counted: u64,
    /// Since when it counts, while it does.
    since: Option<u64>,
}

impl AttendedClock {
    pub fn new(state: SystemState, now: u64) -> Self {
        Self {
            state,
            counted: 0,
            since: state.counts().then_some(now),
        }
    }

    pub fn at(&self, now: u64) -> u64 {
        self.counted + self.since.map_or(0, |since| now.saturating_sub(since))
    }

    pub fn set(&mut self, state: SystemState, now: u64) {
        self.counted = self.at(now);
        self.since = state.counts().then_some(now);
        self.state = state;
    }

    pub fn state(&self) -> SystemState {
        self.state
    }
}

struct System {
    clock: Mutex<AttendedClock>,
    /// The monotonic clock the attended clock runs on, which doesn't count the time the Mac sleeps.
    start: Instant,
    changes: watch::Sender<SystemState>,
}

fn system() -> &'static System {
    static SYSTEM: OnceLock<System> = OnceLock::new();
    SYSTEM.get_or_init(|| System {
        clock: Mutex::new(AttendedClock::new(SystemState::default(), 0)),
        start: Instant::now(),
        changes: watch::channel(SystemState::default()).0,
    })
}

fn monotonic_ms() -> u64 {
    system().start.elapsed().as_millis() as u64
}

/// Tells every agent of this process what the Mac's state is now; their views follow at once.
pub fn set_system_state(state: SystemState) {
    let system = system();
    system.clock.lock().unwrap().set(state, monotonic_ms());
    system.changes.send_replace(state);
}

pub(crate) fn system_state() -> SystemState {
    system().clock.lock().unwrap().state()
}

/// The attended clock now.
pub(crate) fn attended_now() -> u64 {
    system().clock.lock().unwrap().at(monotonic_ms())
}

/// Wakes whenever the host says the system's state changed.
pub fn system_changes() -> watch::Receiver<SystemState> {
    system().changes.subscribe()
}

/// The attended clock's time (`attended_now`) at each failing subscription's first failed run that counted, by its id.
pub(crate) type Marks = Arc<Mutex<HashMap<i64, u64>>>;

/// Folds a run's end into `marks`: a success clears the subscription's mark, and a failure that counts (online,
/// attended, and not GitHub out of reach) sets it if none is set.
pub(crate) fn mark(
    marks: &Marks,
    subscription: &Subscription,
    succeeded: bool,
    system: SystemState,
    attended: u64,
) {
    let mut marks = marks.lock().unwrap();
    if succeeded || subscription.state.stopped.is_some() {
        marks.remove(&subscription.id);
        return;
    }
    if system.counts() && !unreachable(subscription) {
        marks.entry(subscription.id).or_insert(attended);
    }
}

fn unreachable(subscription: &Subscription) -> bool {
    matches!(subscription.source, Source::PullRequest { .. })
        && subscription
            .state
            .last_failure
            .as_deref()
            .is_some_and(crate::github::is_unreachable)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SubscriptionKind {
    Command,
    PullRequest,
    Timer,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SubscriptionHealth {
    Ok,
    /// Failing while the Mac is offline, or a poll couldn't reach GitHub.
    Offline,
    /// Failing while online, not long enough to ask for the user.
    Failing,
    /// Failing for `WARN_AFTER` of the Mac being online and attended.
    Warning,
    /// Devora stopped it, saying why.
    Stopped {
        reason: String,
    },
}

impl SubscriptionHealth {
    /// Whether it asks for the user.
    pub fn needs_attention(&self) -> bool {
        matches!(
            self,
            SubscriptionHealth::Warning | SubscriptionHealth::Stopped { .. }
        )
    }
}

/// One subscription as the user sees it. Times are Unix milliseconds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxSubscription {
    pub id: i64,
    pub kind: SubscriptionKind,
    pub subject: String,
    /// What it watches: the command line as subscribed, the pull request (`owner/name#123`), or the timer's time.
    pub watches: String,
    /// A command's wait after a run, or a pull request's between polls.
    pub every_seconds: Option<u64>,
    pub once: bool,
    /// A timer's time.
    pub due_at: Option<u64>,
    pub last_run_at: Option<u64>,
    pub failing_since: Option<u64>,
    pub failed_runs: u32,
    pub last_failure: Option<String>,
    pub health: SubscriptionHealth,
    /// A user's structured command (`devora-core`'s `user_subscriptions`): each line goes to its key's conversation.
    /// An agent's never is.
    #[serde(default)]
    pub structured: bool,
}

/// A notification waiting for the agent's next batch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxQueued {
    pub id: i64,
    pub subject: String,
    pub line: String,
    pub arrived_at: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Inbox {
    pub subscriptions: Vec<InboxSubscription>,
    pub queued: Vec<InboxQueued>,
}

/// What an inbox comes to, for the widget and the Workspace Hub.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InboxSummary {
    pub subscriptions: u32,
    pub queued: u32,
    pub attention: u32,
}

impl Inbox {
    pub fn summary(&self) -> InboxSummary {
        InboxSummary {
            subscriptions: self.subscriptions.len() as u32,
            queued: self.queued.len() as u32,
            attention: self
                .subscriptions
                .iter()
                .filter(|subscription| subscription.health.needs_attention())
                .count() as u32,
        }
    }
}

/// `subscription` as the user sees it, given its mark, the system's state and the attended clock now.
pub(crate) fn seen(
    subscription: &Subscription,
    mark: Option<u64>,
    system: SystemState,
    attended: u64,
    warn_after: u64,
) -> InboxSubscription {
    let state = &subscription.state;
    let health = if let Some(reason) = &state.stopped {
        SubscriptionHealth::Stopped {
            reason: reason.clone(),
        }
    } else if state.failed_runs == 0 || subscription.once {
        // Until a one-off's run succeeds, failing is what it is expected to do.
        SubscriptionHealth::Ok
    } else if !system.online || unreachable(subscription) {
        SubscriptionHealth::Offline
    } else if mark.is_some_and(|mark| attended.saturating_sub(mark) >= warn_after) {
        SubscriptionHealth::Warning
    } else {
        SubscriptionHealth::Failing
    };
    let (kind, watches, every_seconds, due_at) = match &subscription.source {
        Source::Command { command, wait } => (
            SubscriptionKind::Command,
            command.clone(),
            Some(*wait),
            None,
        ),
        Source::PullRequest { pull } => (
            SubscriptionKind::PullRequest,
            pull.label(),
            Some(crate::github::POLL),
            None,
        ),
        Source::Timer { at } => (
            SubscriptionKind::Timer,
            crate::subscriptions::rfc3339(*at),
            None,
            Some(*at),
        ),
    };
    InboxSubscription {
        id: subscription.id,
        kind,
        subject: subscription.subject.clone(),
        watches,
        every_seconds,
        once: subscription.once,
        due_at,
        last_run_at: state.last_run,
        failing_since: state.failing_since,
        failed_runs: state.failed_runs,
        last_failure: state.last_failure.clone(),
        health,
        structured: false,
    }
}

/// How much more of the attended clock the first of `inbox`'s Failing subscriptions needs to become a Warning.
pub fn next_warning(
    inbox: &Inbox,
    marks: &HashMap<i64, u64>,
    attended: u64,
    warn_after: u64,
) -> Option<u64> {
    inbox
        .subscriptions
        .iter()
        .filter(|subscription| subscription.health == SubscriptionHealth::Failing)
        .filter_map(|subscription| marks.get(&subscription.id))
        .map(|mark| (mark + warn_after).saturating_sub(attended))
        .min()
}

/// The inbox of subscriptions held outside a space (the user's own, `devora-core`'s `UserSubscriptions`), which have no
/// queue, given the marks of those running.
pub fn of(subscriptions: &[Subscription], marks: &HashMap<i64, u64>, warn_after: u64) -> Inbox {
    let (system, attended) = (system_state(), attended_now());
    Inbox {
        subscriptions: subscriptions
            .iter()
            .map(|subscription| {
                seen(
                    subscription,
                    marks.get(&subscription.id).copied(),
                    system,
                    attended,
                    warn_after,
                )
            })
            .collect(),
        queued: vec![],
    }
}

/// The attended clock now, which `next_warning` counts in.
pub fn attended() -> u64 {
    attended_now()
}

/// Reads the inbox from the space's database, given the marks of the subscriptions running (none for an agent that
/// isn't).
pub(crate) fn read(
    db: &crate::db::Db,
    marks: &HashMap<i64, u64>,
    warn_after: u64,
) -> Result<Inbox, String> {
    let (system, attended) = (system_state(), attended_now());
    Ok(Inbox {
        subscriptions: db
            .subscriptions()?
            .iter()
            .map(|subscription| {
                seen(
                    subscription,
                    marks.get(&subscription.id).copied(),
                    system,
                    attended,
                    warn_after,
                )
            })
            .collect(),
        queued: db.inbox_queued()?,
    })
}

/// Removes the subscription `id` of an agent that isn't running, telling it with `message`. An error says there was
/// none by that number.
pub(crate) fn remove(db: &mut crate::db::Db, id: i64, message: Option<&str>) -> Result<(), String> {
    let gone = || format!("There is no subscription #{id} any more.");
    let subscription = db
        .subscriptions()?
        .into_iter()
        .find(|subscription| subscription.id == id)
        .ok_or_else(gone)?;
    if !db.remove_subscription_telling(id, &removal_notice(&subscription, message)?)? {
        return Err(gone());
    }
    Ok(())
}

/// Drops the queued notification `id` of the agent `name` for the user, unbeknown to the agent. The log keeps a line of
/// it, so that the agent's not reacting to something can be explained later. An error says it isn't queued any more.
pub(crate) fn drop_queued(
    db: &mut crate::db::Db,
    id: i64,
    name: &str,
    log: &devora_app::log::Log,
) -> Result<(), String> {
    let subject = db
        .drop_queued(id)?
        .ok_or("This notification isn't queued any more: it went to the agent, or was dropped.")?;
    log.write(
        devora_app::log::Level::Info,
        &format!("{name}: the user dropped a queued notification ({subject})"),
    );
    Ok(())
}

/// The line the agent gets when the user removed its subscription, with what the user said, as untrusted as any
/// notification's line: one line, within a notification's length.
pub(crate) fn removal_notice(
    subscription: &Subscription,
    message: Option<&str>,
) -> Result<crate::Notification, String> {
    let message = message.map(str::trim).filter(|message| !message.is_empty());
    let line = match message {
        Some(message) => format!(
            "The user removed your subscription #{} ({}): {message}",
            subscription.id, subscription.subject
        ),
        None => format!(
            "The user removed your subscription #{} ({}).",
            subscription.id, subscription.subject
        ),
    };
    crate::Notification::new(&subscription.subject, &line, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subscriptions::State;

    const MINUTE: u64 = 60_000;
    const ONLINE: SystemState = SystemState {
        online: true,
        attended: true,
        awake: true,
    };

    fn failing(source: Source, failure: &str) -> Subscription {
        Subscription {
            id: 5,
            subject: "Nightly build".into(),
            source,
            once: false,
            state: State {
                last_run: Some(1_000),
                failing_since: Some(1_000),
                failed_runs: 3,
                last_failure: Some(failure.into()),
                ..State::default()
            },
        }
    }

    fn command() -> Source {
        Source::Command {
            command: "./check.sh".into(),
            wait: 60,
        }
    }

    fn pull() -> Source {
        Source::PullRequest {
            pull: crate::github::PullRequest::read("o/r#7").unwrap(),
        }
    }

    #[test]
    fn the_attended_clock_counts_only_while_the_mac_is_online_and_attended() {
        let mut clock = AttendedClock::new(ONLINE, 0);
        clock.set(
            SystemState {
                online: false,
                attended: true,
                awake: true,
            },
            4 * MINUTE,
        );
        clock.set(ONLINE, 60 * MINUTE);
        clock.set(
            SystemState {
                online: true,
                attended: false,
                awake: true,
            },
            63 * MINUTE,
        );
        assert_eq!(clock.at(500 * MINUTE), 7 * MINUTE);
        clock.set(ONLINE, 500 * MINUTE);
        assert_eq!(clock.at(503 * MINUTE), 10 * MINUTE);
    }

    #[test]
    fn a_failure_while_online_asks_for_the_user_after_exactly_ten_attended_minutes() {
        let marks: Marks = Default::default();
        let subscription = failing(command(), "exit code 1");
        mark(&marks, &subscription, false, ONLINE, 2 * MINUTE);
        // A later failed run keeps the first mark.
        mark(&marks, &subscription, false, ONLINE, 9 * MINUTE);
        let at = |attended| {
            seen(
                &subscription,
                marks.lock().unwrap().get(&5).copied(),
                ONLINE,
                attended,
                WARN_AFTER,
            )
            .health
        };
        assert_eq!(at(12 * MINUTE - 1), SubscriptionHealth::Failing);
        assert_eq!(at(12 * MINUTE), SubscriptionHealth::Warning);
        mark(&marks, &subscription, true, ONLINE, 13 * MINUTE);
        assert!(marks.lock().unwrap().is_empty(), "a success clears it");
    }

    #[test]
    fn failures_while_offline_asleep_or_locked_set_no_mark() {
        let marks: Marks = Default::default();
        let subscription = failing(command(), "exit code 1");
        for system in [
            SystemState {
                online: false,
                attended: true,
                awake: true,
            },
            SystemState {
                online: true,
                attended: false,
                awake: true,
            },
        ] {
            mark(&marks, &subscription, false, system, MINUTE);
        }
        assert!(marks.lock().unwrap().is_empty());
        assert_eq!(
            seen(&subscription, None, ONLINE, 600 * MINUTE, WARN_AFTER).health,
            SubscriptionHealth::Failing
        );
        let offline = SystemState {
            online: false,
            attended: true,
            awake: true,
        };
        assert_eq!(
            seen(&subscription, Some(0), offline, 600 * MINUTE, WARN_AFTER).health,
            SubscriptionHealth::Offline
        );
    }

    #[test]
    fn a_poll_that_couldnt_reach_github_is_offline_whatever_the_system_says() {
        let marks: Marks = Default::default();
        let subscription = failing(
            pull(),
            "`/opt/homebrew/bin/gh api` failed: check your internet connection or https://githubstatus.com",
        );
        mark(&marks, &subscription, false, ONLINE, 0);
        assert!(marks.lock().unwrap().is_empty());
        assert_eq!(
            seen(&subscription, None, ONLINE, 0, WARN_AFTER).health,
            SubscriptionHealth::Offline
        );
        // A command's failure is never read for it.
        let command = failing(
            command(),
            "exit code 1: dial tcp: lookup example.com: no such host",
        );
        assert_eq!(
            seen(&command, Some(0), ONLINE, 10 * MINUTE, WARN_AFTER).health,
            SubscriptionHealth::Warning
        );
    }

    #[test]
    fn stopped_is_always_red_and_a_one_off_failing_is_ok() {
        let mut subscription = failing(command(), "exit code 1");
        subscription.state.stopped = Some("it failed 20 runs in a row over more than a day".into());
        let offline = SystemState {
            online: false,
            attended: false,
            awake: true,
        };
        assert!(seen(&subscription, None, offline, 0, WARN_AFTER)
            .health
            .needs_attention());
        let mut once = failing(command(), "exit code 1");
        once.once = true;
        assert_eq!(
            seen(&once, Some(0), ONLINE, 600 * MINUTE, WARN_AFTER).health,
            SubscriptionHealth::Ok
        );
    }

    #[test]
    fn the_next_warning_is_the_nearest_failing_marks() {
        let subscription = failing(command(), "exit code 1");
        let inbox = Inbox {
            subscriptions: vec![seen(
                &subscription,
                Some(MINUTE),
                ONLINE,
                4 * MINUTE,
                WARN_AFTER,
            )],
            queued: vec![],
        };
        let marks = HashMap::from([(5, MINUTE)]);
        assert_eq!(
            next_warning(&inbox, &marks, 4 * MINUTE, WARN_AFTER),
            Some(7 * MINUTE)
        );
    }

    #[test]
    fn the_removal_notice_says_who_removed_what_and_keeps_the_users_message_one_line() {
        let subscription = failing(command(), "exit code 1");
        let notice =
            removal_notice(&subscription, Some("  it's\nbroken \u{202E}for now ")).unwrap();
        assert_eq!(
            notice.line(),
            "The user removed your subscription #5 (Nightly build): it's broken for now"
        );
        let long = "x".repeat(2_000);
        assert_eq!(
            removal_notice(&subscription, Some(&long))
                .unwrap()
                .line()
                .chars()
                .count(),
            500
        );
        assert_eq!(
            removal_notice(&subscription, Some(" ")).unwrap().line(),
            "The user removed your subscription #5 (Nightly build)."
        );
    }
}
