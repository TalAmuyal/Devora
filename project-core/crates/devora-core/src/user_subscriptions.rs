//! The user's own subscriptions: pull requests, commands and timers that report into the user inbox, as an agent's
//! report to the agent. They follow an agent's rules (`devora_agent_space::watch`: the sources, once, what a run's end
//! means, the limits) and run on a runner of their own (`Runner::for_user`), started with the core, so at app launch,
//! whether or not the inbox is ever shown, and stopped with it. Nothing runs while Devora is closed; a timer that came
//! due meanwhile fires at the next launch.
//!
//! - **Where they run:** a command with `/bin/sh -c` in the user's home directory, with their login shell's
//!   environment; it must start with the absolute path of its program. A pull request is polled as the user's own `gh`
//!   login, which tells apart the user's own comments and reviews: those with no agent's marker.
//! - **Their environment** is the login shell's, asked once when it is first needed: at the start when subscriptions
//!   are stored, else at the first subscribe, so a user who never subscribes runs no shell for them. It is kept for
//!   the rest of the run (an agent's is asked at each launch), so a change to the shell's startup files reaches them at
//!   the next launch of Devora.
//! - **A row this build can't read** (stored by a newer one) doesn't run: it is listed as stopped, saying so, so the
//!   user can remove it, and still counts toward the limit.
//! - **What they post:** each event is one message, an FYI from "Subscription #N" under the subscription's subject,
//!   in the subscription's conversation, which its first message starts; one the user deleted is started again.
//! - **A structured command** (`UserSource::Command::structured`) prints one JSON object per line instead, each posted
//!   to its key's own conversation, also from "Subscription #N"; a line that isn't one goes to the subscription's own
//!   conversation, as it came, with a note. It reads the line as printed (`Report::Printed`), not the short one line
//!   an agent's notification makes of it; Devora's own lines about its runs (a failure, a stop) are not structured and
//!   go to its own conversation. `structured.rs` has the format and its rules. Its lines count toward the
//!   hourly limit one each, as any command's do. Only the user's command subscriptions can be structured.
//! - **Their end:** a pull request merged or closed, a one-off command that succeeded, or a timer that fired posts its
//!   last message and leaves the list; one Devora stopped (too many failures, or notifications) stays, saying why, until
//!   the user removes it. A removal waits for the subscription's task to end, so nothing it found is posted after it.
//! - **Not paused by Global Pause,** which holds agents at their turns: these have no turns and wake nobody.
//!
//! One actor owns the runner and the subscriptions' rows, on a runtime of its own; every change is published as the
//! subscriptions' summary (`UserSubscriptionsEvent`), so a view re-reads them rather than polling.

use devora_agent_space::inbox::{
    self as health, Inbox, InboxSubscription, SubscriptionHealth, SubscriptionKind,
};
use devora_agent_space::watch::{
    Clock, PullRequest, Report, Runner, Source, State, Subscription, WallClock, FARTHEST, LIMIT,
    SHORTEST_WAIT, USUAL_WAIT,
};
use devora_app::log::{Level, Log};
use devora_state::{feed, Feed, InboxSummary, Subscription as Events};
use devora_user_inbox::{NewSubscription, StoredSubscription, UserInbox};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, oneshot};

/// What the user subscribes to, as the subscribe form gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UserSource {
    /// A command line starting with its program's absolute path, run again `every_seconds` after each run (60 when
    /// none), or until its first run that succeeds when `once`; `structured` when each line it prints is a keyed
    /// message (`structured.rs`).
    Command {
        command: String,
        every_seconds: Option<u64>,
        once: bool,
        structured: bool,
    },
    /// `owner/name#123`, or the pull request's URL on github.com.
    PullRequest { pull: String },
    /// When it fires, in Unix milliseconds.
    Timer { at_ms: u64 },
}

/// What a subscriber hears: on subscribing, then after every change of the subscriptions or of their health.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UserSubscriptionsEvent {
    Changed { summary: InboxSummary },
}

/// The user's subscriptions at work (the module comment has the rules).
pub struct UserSubscriptions {
    asks: mpsc::UnboundedSender<Ask>,
    feeds: Arc<Mutex<Vec<Feed<UserSubscriptionsEvent>>>>,
    summary: Arc<Mutex<InboxSummary>>,
    /// Dropped with the subscriptions, which ends a wait for the login shell too (killing the shell).
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

enum Ask {
    Subscribe {
        profile: String,
        subject: String,
        source: UserSource,
        reply: oneshot::Sender<Result<i64, String>>,
    },
    Remove {
        id: i64,
        reply: oneshot::Sender<Result<(), String>>,
    },
    Read {
        reply: oneshot::Sender<Result<Inbox, String>>,
    },
    Stop {
        reply: oneshot::Sender<()>,
    },
}

impl UserSubscriptions {
    /// Starts the user's subscriptions, on a thread of their own, from what `inbox` stores. `environment` is what their
    /// commands run with (the user's login shell's), awaited only once it is needed.
    pub fn start(
        inbox: Arc<UserInbox>,
        environment: impl std::future::Future<Output = BTreeMap<String, String>> + Send + 'static,
        log: Arc<Log>,
    ) -> Result<Self, String> {
        let (asks, received) = mpsc::unbounded_channel();
        let (stop, stopped) = oneshot::channel::<()>();
        let feeds: Arc<Mutex<Vec<Feed<UserSubscriptionsEvent>>>> = Arc::default();
        let summary = Arc::new(Mutex::new(InboxSummary::default()));
        let (actor_feeds, actor_summary) = (feeds.clone(), summary.clone());
        let thread = std::thread::Builder::new()
            .name("devora-user-subscriptions".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        return log.write(
                            Level::Error,
                            &format!("the user's subscriptions couldn't start: {error}"),
                        )
                    }
                };
                let actor = Actor {
                    inbox,
                    runner: None,
                    reports: None,
                    environment: Some(Box::pin(environment)),
                    stopped,
                    unreadable: vec![],
                    structured: HashSet::new(),
                    feeds: actor_feeds,
                    summary: actor_summary,
                    warn_after: health::warn_after(&std::env::vars().collect()),
                    log,
                };
                runtime.block_on(actor.run(received));
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            asks,
            feeds,
            summary,
            stop: Some(stop),
            thread: Some(thread),
        })
    }

    /// Subscribes the user, after checking what the form gave, and returns the subscription's number. The error says
    /// what to change.
    pub async fn subscribe(
        &self,
        profile: String,
        subject: String,
        source: UserSource,
    ) -> Result<i64, String> {
        self.ask(|reply| Ask::Subscribe {
            profile,
            subject,
            source,
            reply,
        })
        .await?
    }

    /// Removes the subscription `id`; what it posted stays in the inbox.
    pub async fn remove(&self, id: i64) -> Result<(), String> {
        self.ask(|reply| Ask::Remove { id, reply }).await?
    }

    /// The subscriptions, each with its health; the queue is always empty, since the user reads a list instead.
    pub async fn inbox(&self) -> Result<Inbox, String> {
        self.ask(|reply| Ask::Read { reply }).await?
    }

    /// Stops every subscription's task (and kills what a command started), before the app quits; nothing runs after it.
    pub async fn stop(&self) {
        let _ = self.ask(|reply| Ask::Stop { reply }).await;
    }

    /// The events from now on, starting with the summary as it is.
    pub fn subscribe_events(&self) -> Events<UserSubscriptionsEvent> {
        let (feed, events) = feed();
        let mut feeds = self.feeds.lock().unwrap_or_else(|e| e.into_inner());
        let summary = *self.summary.lock().unwrap_or_else(|e| e.into_inner());
        feed.push(&[UserSubscriptionsEvent::Changed { summary }]);
        feeds.push(feed);
        events
    }

    async fn ask<T>(&self, ask: impl FnOnce(oneshot::Sender<T>) -> Ask) -> Result<T, String> {
        let (reply, answer) = oneshot::channel();
        self.asks
            .send(ask(reply))
            .map_err(|_| "the user's subscriptions have stopped".to_owned())?;
        answer
            .await
            .map_err(|_| "the user's subscriptions have stopped".to_owned())
    }
}

impl Drop for UserSubscriptions {
    fn drop(&mut self) {
        // Closing the channel ends the actor, whose runner stops every task (and kills what a command started).
        let (closed, _) = mpsc::unbounded_channel();
        self.asks = closed;
        self.stop.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The user's login shell's environment, once asked.
type Environment = Pin<Box<dyn Future<Output = BTreeMap<String, String>> + Send>>;

/// What `Actor::stored` reads.
type Stored = (Vec<Subscription>, Vec<InboxSubscription>, HashSet<i64>);

struct Actor {
    inbox: Arc<UserInbox>,
    /// None until the environment is first needed (the module comment); `reports` comes with it.
    runner: Option<Runner>,
    reports: Option<mpsc::UnboundedReceiver<Report>>,
    environment: Option<Environment>,
    stopped: oneshot::Receiver<()>,
    /// The rows this build can't read, as listed, read at the start.
    unreadable: Vec<InboxSubscription>,
    /// The structured subscriptions, as stored: read at the start, then kept with each subscribe and removal.
    structured: HashSet<i64>,
    feeds: Arc<Mutex<Vec<Feed<UserSubscriptionsEvent>>>>,
    summary: Arc<Mutex<InboxSummary>>,
    warn_after: u64,
    log: Arc<Log>,
}

impl Actor {
    /// The runner, made with the environment the first time; None when the subscriptions were dropped while the login
    /// shell was being asked.
    async fn runner(&mut self) -> Option<&mut Runner> {
        if self.runner.is_none() {
            let environment = self.environment.take()?;
            let environment = tokio::select! {
                environment = environment => environment,
                _ = &mut self.stopped => return None,
            };
            let home = match environment.get("HOME") {
                Some(home) => PathBuf::from(home),
                None => {
                    self.log.write(
                        Level::Warn,
                        "the user's subscriptions run their commands in /: their environment has no HOME",
                    );
                    PathBuf::from("/")
                }
            };
            let (runner, reports) = Runner::for_user(home, environment, Arc::new(WallClock));
            self.runner = Some(runner);
            self.reports = Some(reports);
        }
        self.runner.as_mut()
    }

    async fn run(mut self, mut asks: mpsc::UnboundedReceiver<Ask>) {
        match self.stored() {
            Ok((subscriptions, unreadable, structured)) => {
                self.structured = structured;
                for row in &unreadable {
                    self.failed(&format!(
                        "#{} can't be read by this version of Devora",
                        row.id
                    ));
                }
                self.unreadable = unreadable;
                if !subscriptions.is_empty() {
                    let Some(runner) = self.runner().await else {
                        return;
                    };
                    subscriptions
                        .into_iter()
                        .for_each(|subscription| runner.start(subscription));
                }
            }
            Err(error) => self.log.write(
                Level::Error,
                &format!("the user's subscriptions couldn't be read: {error}"),
            ),
        }
        let mut system = health::system_changes();
        let mut warning_at = self.publish();
        loop {
            let warning = async {
                match warning_at {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            let report = async {
                match self.reports.as_mut() {
                    Some(reports) => reports.recv().await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                ask = asks.recv() => match ask {
                    Some(Ask::Stop { reply }) => {
                        if let Some(runner) = self.runner.as_mut() {
                            runner.stop_all();
                        }
                        let _ = reply.send(());
                        return;
                    }
                    Some(ask) => {
                        if !self.answer(ask).await {
                            return;
                        }
                    }
                    None => return,
                },
                Some(report) = report => self.reported(report),
                _ = system.changed() => {}
                _ = warning => {}
            }
            warning_at = self.publish();
        }
    }

    /// Answers `ask`; false when the subscriptions were dropped meanwhile, which ends the actor.
    async fn answer(&mut self, ask: Ask) -> bool {
        match ask {
            Ask::Subscribe {
                profile,
                subject,
                source,
                reply,
            } => {
                let subscribed = match self.subscribe(profile, subject, source).await {
                    Some(subscribed) => subscribed,
                    None => return false,
                };
                let _ = reply.send(subscribed);
            }
            Ask::Remove { id, reply } => {
                // The task first, so that nothing it found is posted after the row went.
                if let Some(runner) = self.runner.as_mut() {
                    runner.stop_and_wait(id).await;
                }
                self.unreadable.retain(|row| row.id != id);
                self.structured.remove(&id);
                let removed = self
                    .inbox
                    .remove_subscription(id)
                    .map_err(|error| error.to_string())
                    .and_then(|removed| {
                        removed
                            .then_some(())
                            .ok_or(format!("There is no subscription #{id} any more."))
                    });
                let _ = reply.send(removed);
            }
            Ask::Read { reply } => {
                let _ = reply.send(self.read());
            }
            Ask::Stop { .. } => unreachable!("the loop stops"),
        }
        true
    }

    /// Subscribes, or says what to change; None when the subscriptions were dropped while the login shell was asked.
    async fn subscribe(
        &mut self,
        profile: String,
        subject: String,
        source: UserSource,
    ) -> Option<Result<i64, String>> {
        let subject = subject.trim().to_owned();
        let structured = matches!(
            source,
            UserSource::Command {
                structured: true,
                ..
            }
        );
        let (source, once) = match checked(source, WallClock.now()) {
            Ok(checked) => checked,
            Err(refusal) => return Some(Err(refusal)),
        };
        self.runner().await?;
        Some(self.subscribed(profile, subject, source, once, structured))
    }

    fn subscribed(
        &mut self,
        profile: String,
        subject: String,
        source: Source,
        once: bool,
        structured: bool,
    ) -> Result<i64, String> {
        let new = NewSubscription {
            profile,
            subject: subject.clone(),
            source: serde_json::to_string(&source).map_err(|error| error.to_string())?,
            once,
            state: serde_json::to_string(&State::default()).map_err(|error| error.to_string())?,
            structured,
        };
        let id = self
            .inbox
            .add_subscription(&new, LIMIT)
            .map_err(|error| error.to_string())?;
        if structured {
            self.structured.insert(id);
        }
        let runner = self.runner.as_mut().expect("made before subscribing");
        runner.start(Subscription {
            id,
            subject,
            source,
            once,
            state: State::default(),
        });
        Ok(id)
    }

    fn reported(&mut self, report: Report) {
        let done = match report {
            // Devora's own lines about a structured command's runs (`Report::Event`) go to its own conversation.
            Report::Printed(id, _, printed) if self.structured.contains(&id) => {
                match structured::parse(&printed) {
                    Ok(keyed) => {
                        self.inbox
                            .post_keyed(id, &keyed.key, keyed.title.as_deref(), &keyed.body)
                    }
                    Err(refused) => self
                        .inbox
                        .post_from_subscription(id, &refused.note(&printed.line)),
                }
                .map(|_| ())
            }
            Report::Event(id, event) | Report::Printed(id, event, _) => {
                let mut body = event.line().to_owned();
                if let Some(pointer) = event.pointer() {
                    body.push('\n');
                    body.push_str(pointer);
                }
                self.inbox.post_from_subscription(id, &body).map(|_| ())
            }
            Report::State(id, state) => match serde_json::to_string(&state) {
                Ok(state) => self.inbox.set_subscription_state(id, &state),
                Err(error) => return self.failed(&error.to_string()),
            },
            Report::Ended(id) => {
                if let Some(runner) = self.runner.as_mut() {
                    runner.stop(id);
                }
                self.structured.remove(&id);
                self.inbox.remove_subscription(id).map(|_| ())
            }
        };
        if let Err(error) = done {
            self.failed(&error.to_string());
        }
    }

    fn failed(&self, error: &str) {
        self.log.write(
            Level::Error,
            &format!("a subscription of the user's: {error}"),
        );
    }

    /// The stored subscriptions, as the runner takes them, the rows this build can't read, as listed, and the
    /// structured ones.
    fn stored(&self) -> Result<Stored, String> {
        let rows = self
            .inbox
            .subscriptions()
            .map_err(|error| error.to_string())?;
        let structured = rows
            .iter()
            .filter_map(|row| row.structured.then_some(row.id))
            .collect();
        let (mut readable, mut unreadable) = (vec![], vec![]);
        for row in rows {
            match subscription(&row) {
                Ok(subscription) => readable.push(subscription),
                Err(_) => unreadable.push(unreadable_row(&row)),
            }
        }
        Ok((readable, unreadable, structured))
    }

    fn read(&self) -> Result<Inbox, String> {
        let (readable, _, _) = self.stored()?;
        let marks = self.runner.as_ref().map(Runner::marks).unwrap_or_default();
        let mut inbox = health::of(&readable, &marks, self.warn_after);
        for row in &mut inbox.subscriptions {
            row.structured = self.structured.contains(&row.id);
        }
        inbox.subscriptions.extend(self.unreadable.iter().cloned());
        inbox.subscriptions.sort_by_key(|row| row.id);
        Ok(inbox)
    }

    /// Tells the subscribers of a changed summary, and returns when the first failing subscription becomes a Warning.
    fn publish(&self) -> Option<tokio::time::Instant> {
        let inbox = match self.read() {
            Ok(inbox) => inbox,
            Err(error) => {
                self.failed(&error);
                return None;
            }
        };
        let counted = inbox.summary();
        let summary = InboxSummary {
            subscriptions: counted.subscriptions,
            queued: counted.queued,
            attention: counted.attention,
        };
        let changed = {
            let mut shown = self.summary.lock().unwrap_or_else(|e| e.into_inner());
            let changed = *shown != summary;
            *shown = summary;
            changed
        };
        if changed {
            let event = [UserSubscriptionsEvent::Changed { summary }];
            self.feeds
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|feed| feed.push(&event));
        }
        let marks: HashMap<i64, u64> = self.runner.as_ref().map(Runner::marks).unwrap_or_default();
        health::next_warning(&inbox, &marks, health::attended(), self.warn_after)
            .map(|wait| tokio::time::Instant::now() + std::time::Duration::from_millis(wait))
    }
}

fn subscription(row: &StoredSubscription) -> Result<Subscription, String> {
    Ok(Subscription {
        id: row.id,
        subject: row.subject.clone(),
        source: serde_json::from_str(&row.source).map_err(|error| error.to_string())?,
        once: row.once,
        state: serde_json::from_str(&row.state).map_err(|error| error.to_string())?,
    })
}

/// A row this build can't read, listed as stopped so that the user can remove it.
fn unreadable_row(row: &StoredSubscription) -> InboxSubscription {
    let kind = match serde_json::from_str::<serde_json::Value>(&row.source)
        .ok()
        .as_ref()
        .and_then(|source| source.as_object()?.keys().next().cloned())
        .as_deref()
    {
        Some("PullRequest") => SubscriptionKind::PullRequest,
        Some("Timer") => SubscriptionKind::Timer,
        _ => SubscriptionKind::Command,
    };
    InboxSubscription {
        id: row.id,
        kind,
        subject: row.subject.clone(),
        watches: String::new(),
        every_seconds: None,
        once: row.once,
        due_at: None,
        last_run_at: None,
        failing_since: None,
        failed_runs: 0,
        last_failure: None,
        health: SubscriptionHealth::Stopped {
            reason: "This version of Devora can't read it: remove it, or open the newer version that subscribed it."
                .into(),
        },
        structured: row.structured,
    }
}

/// What the form gave, as a source and whether it is a one-off; the error says what to change.
fn checked(source: UserSource, now: u64) -> Result<(Source, bool), String> {
    match source {
        UserSource::Command {
            command,
            every_seconds,
            once,
            ..
        } => {
            let command = command.trim().to_owned();
            if command.is_empty() {
                return Err("Give the command to run.".into());
            }
            if !command.starts_with('/') {
                return Err(
                    "The command must start with the absolute path of its program, such as /usr/local/bin/check."
                        .into(),
                );
            }
            let wait = every_seconds.unwrap_or(USUAL_WAIT);
            if !(SHORTEST_WAIT..=FARTHEST).contains(&wait) {
                return Err(format!(
                    "Run it again after {SHORTEST_WAIT} seconds at least, and a year at most."
                ));
            }
            Ok((Source::Command { command, wait }, once))
        }
        UserSource::PullRequest { pull } => {
            let pull = PullRequest::read(pull.trim())
                .ok_or("Not a pull request: give owner/name#123, or its URL on github.com.")?;
            Ok((Source::PullRequest { pull }, false))
        }
        UserSource::Timer { at_ms } => {
            if at_ms <= now {
                return Err("That time has passed: pick one in the future.".into());
            }
            if at_ms - now > FARTHEST * 1000 {
                return Err("Pick a time within a year.".into());
            }
            Ok((Source::Timer { at: at_ms }, true))
        }
    }
}

mod structured;

#[cfg(test)]
mod tests;
