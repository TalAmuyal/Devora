//! The agent's subscriptions at work (`crate::subscriptions`): a task for each, started with the agent's actor and
//! stopped with it, so nothing is watched for an agent that is paused, held or closed. A task hands what it finds to
//! the actor (`Report`), which owns the agent's database: the events to queue, and how its runs go.
//!
//! A command runs in a process group of its own, which stopping its task mid-run kills, so nothing it started
//! outlives the agent's pause; what a run that ended by itself left in the background is its own affair, as in a shell.
//! Its lines are events as they are printed (a one-off's once it has succeeded), within the subscription's budget:
//! one that queues more than `subscriptions::BUDGET` events in an hour is stopped, saying so, since the queue has no
//! other bound and each batch is a turn.
//!
//! Time is the wall clock's (`Clock`), looked at every `LOOK` at least, since the Mac sleeps and a timer's sleep
//! doesn't count the time asleep.

use crate::github::{self, Answer, Failed, Fetch, Own, Polled, Posted, PullRequest};
use crate::github_identity::{self, GitHubIdentity};
use crate::inbox::Marks;
use crate::inbox::SystemState;
use crate::notifications::Notification;
use crate::submit::{Submission, Submitted};
use crate::subscriptions::{
    Printed, Run, Source, State, Subscription, Then, BUDGET, BUDGET_WINDOW,
};
use devora_agent::session::tools::Call;
use devora_platform::credentials::Keychain;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

/// The wall clock, in Unix milliseconds.
pub trait Clock: Send + Sync {
    fn now(&self) -> u64;
}

pub struct WallClock;

impl Clock for WallClock {
    fn now(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_millis() as u64)
    }
}

/// The longest `Sources::stop_and_wait` waits for a task it aborted.
const STOP_WAIT: Duration = Duration::from_secs(2);

/// How long a task sleeps at most before it looks at the clock again.
const LOOK: Duration = Duration::from_secs(30);

/// The most of one line Devora reads; the rest of it is skipped.
pub const LINE_LIMIT: u64 = 64 * 1024;

/// What a subscription's task tells whoever holds its subscriptions (an agent's actor, or the user's runner).
#[derive(Debug)]
pub enum Report {
    /// Something to tell the subscriber, from the subscription `id`; dropped if it was removed meanwhile.
    Event(i64, Notification),
    /// A line the command of the subscription `id` printed: as an event, and as it came (`Printed`). Devora's own
    /// lines about the command's runs are `Event`s.
    Printed(i64, Notification, Printed),
    /// How the subscription's runs go now.
    State(i64, State),
    /// The subscription is over, and leaves the table.
    Ended(i64),
}

/// What an agent's `submit_pr` tells its actor, on a channel of its own beside the subscriptions' `Report`.
#[derive(Debug)]
pub(crate) enum Submitting {
    /// A `submit_pr` that an earlier actor of this agent ran opened this, which the pump subscribes the agent to,
    /// telling it by a notification, since the call's own answer can't reach it (`submit::orphaned`).
    Opened(Submitted),
    /// A `submit_pr` call (`crate::submit`) ran: the pull request it opened, which the pump subscribes the agent to
    /// before answering the call, or why it failed.
    Submitted {
        request_id: String,
        call: Call,
        outcome: Result<Submitted, String>,
    },
}

/// Whose subscriptions a runner runs, which decides how a pull request is polled.
#[derive(Clone)]
enum Owner {
    /// An agent's: polled as its GitHub identity when the user set one, else as the user, telling apart what it
    /// posted by its marker (`github::marker`) and its records.
    Agent {
        marker: String,
        github: GitHubAccess,
    },
    /// The user's: polled as their own `gh` login (`github::Own::User`).
    User,
}

/// The running subscriptions of one subscriber: a task each, reporting what it finds (`Report`).
pub struct Runner {
    /// Where a command runs, and with what environment: an agent's space and its CLI's launch environment, or the
    /// user's home directory and login-shell environment.
    directory: PathBuf,
    environment: BTreeMap<String, String>,
    owner: Owner,
    clock: Arc<dyn Clock>,
    reports: mpsc::UnboundedSender<Report>,
    running: HashMap<i64, JoinHandle<()>>,
    /// Where each failing subscription's failures began to count (`crate::inbox`).
    marks: Marks,
    /// What the host says of the Mac (`crate::inbox::system_changes`): its tasks run only while it is awake.
    system: watch::Receiver<SystemState>,
}

/// The running subscriptions of one agent, and its `submit_pr` calls.
pub(crate) struct Sources {
    runner: Runner,
    github: GitHubAccess,
    submitting: mpsc::UnboundedSender<Submitting>,
}

impl std::ops::Deref for Sources {
    type Target = Runner;

    fn deref(&self) -> &Runner {
        &self.runner
    }
}

impl std::ops::DerefMut for Sources {
    fn deref_mut(&mut self) -> &mut Runner {
        &mut self.runner
    }
}

/// How the agent's pull request subscriptions reach GitHub: the real `gh` (past the agent's shim, looked up at each
/// poll, so one installed meanwhile is found), as the agent's identity when the user set one, else as the user. The
/// identity and the records of what the agent posted are shared with the actor, which changes them, so each poll
/// reads them as they are then.
#[derive(Clone)]
pub(crate) struct GitHubAccess {
    pub identity: Arc<RwLock<Option<GitHubIdentity>>>,
    pub posted: Arc<Mutex<Vec<Posted>>>,
    pub keychain: Arc<dyn Keychain>,
}

/// The variable naming the directory of the agent's shims (`gh`), which its launch puts first on its `PATH`.
pub const SHIMS: &str = "DEVORA_AGENT_SHIMS";
/// The variable holding the key an agent's `debi gh` proves itself with on the app's IPC server.
pub const AGENT_KEY: &str = "DEVORA_AGENT_KEY";

/// The real `gh` on the `PATH` of `environment`, past the agent's shims.
pub(crate) fn real_gh(environment: &BTreeMap<String, String>) -> Option<PathBuf> {
    let path = environment.get("PATH")?;
    match environment.get(SHIMS) {
        Some(shims) => devora_agent::program::resolve_past_shims("gh", path, Path::new(shims)),
        None => devora_agent::program::resolve("gh", Some(path), None),
    }
}

impl Sources {
    /// Sets the identity the agent's polls act as, from the next poll on.
    pub fn set_github_identity(&self, identity: Option<GitHubIdentity>) {
        *self.github.identity.write().unwrap() = identity;
    }

    /// The token the agent's `gh` runs with for `repo` (`owner/name`): its identity's, minted when it is an App's, or
    /// none when it acts as the user. Runs apart from the caller, which shouldn't wait on GitHub.
    pub fn github_token(
        &self,
        repo: String,
        stale: bool,
    ) -> impl std::future::Future<Output = Result<Option<String>, String>> + Send + 'static {
        let (access, directory, environment) = (
            self.github.clone(),
            self.directory.clone(),
            self.environment.clone(),
        );
        let now = self.clock.now();
        async move {
            let identity = access.identity.read().unwrap().clone();
            let Some(identity) = identity else {
                return Ok(None);
            };
            let gh = real_gh(&environment)
                .ok_or("there is no `gh` on the PATH the agent was launched with")?;
            let home = environment.get("HOME").map(String::as_str);
            let secret = identity
                .secret()
                .read_apart(home, access.keychain.clone())
                .await
                .map_err(|error| format!("the agent's GitHub identity's secret: {error}"))?;
            let mut fetch = Gh {
                program: &gh,
                directory: &directory,
                environment: &environment,
                token: None,
            };
            github_identity::acting(&identity, &repo, &mut fetch, &secret, now, stale)
                .await
                .map(|acting| Some(acting.token))
        }
    }

    /// Runs a `submit_pr` call apart, reporting how it went (`Submitting::Submitted`). It isn't stopped with the agent,
    /// since a push cut short would leave a branch half there: what it opens after its actor stopped is stored all the
    /// same (`submit::orphaned`).
    pub fn submit(&self, request_id: String, call: Call, mut submission: Submission) {
        // A GitHub App's installation token can't assign the pull request to itself.
        if matches!(
            *self.github.identity.read().unwrap(),
            Some(GitHubIdentity::App { .. })
        ) {
            submission.arguments.push("--no-assignee".into());
        }
        let (submitting, environment) = (self.submitting.clone(), self.environment.clone());
        let directory = self.directory.clone();
        tokio::spawn(async move {
            let outcome = crate::submit::run(&submission, &environment).await;
            let report = Submitting::Submitted {
                request_id,
                call,
                outcome,
            };
            if let Err(mpsc::error::SendError(Submitting::Submitted {
                outcome: Ok(opened),
                ..
            })) = submitting.send(report)
            {
                crate::submit::orphaned(directory, opened).await;
            }
        });
    }

    /// Records what the agent posted, for the polls from now on.
    pub fn posted(&self, posted: Posted) {
        let mut all = self.github.posted.lock().unwrap();
        all.retain(|kept| posted.at.saturating_sub(kept.at) < github::POSTED_KEPT);
        all.push(posted);
    }

    /// The agent's runner, and the receivers of its subscriptions' reports and of its `submit_pr` calls; it is the
    /// agent's live pump (`hand_to_live`) until it is dropped.
    pub fn new(
        directory: PathBuf,
        environment: BTreeMap<String, String>,
        agent: &str,
        github: GitHubAccess,
        clock: Arc<dyn Clock>,
    ) -> (
        Self,
        mpsc::UnboundedReceiver<Report>,
        mpsc::UnboundedReceiver<Submitting>,
    ) {
        let owner = Owner::Agent {
            marker: github::marker(agent),
            github: github.clone(),
        };
        let (runner, reports) = Runner::new(directory, environment, owner, clock);
        let (submitting, submissions) = mpsc::unbounded_channel();
        live()
            .lock()
            .unwrap()
            .insert(runner.directory.clone(), submitting.clone());
        let sources = Self {
            runner,
            github,
            submitting,
        };
        (sources, reports, submissions)
    }
}

impl Runner {
    /// The user's runner: commands run in `directory` (their home) with `environment` (their login shell's), and pull
    /// requests are polled as their own `gh` login.
    pub fn for_user(
        directory: PathBuf,
        environment: BTreeMap<String, String>,
        clock: Arc<dyn Clock>,
    ) -> (Self, mpsc::UnboundedReceiver<Report>) {
        Self::new(directory, environment, Owner::User, clock)
    }

    fn new(
        directory: PathBuf,
        environment: BTreeMap<String, String>,
        owner: Owner,
        clock: Arc<dyn Clock>,
    ) -> (Self, mpsc::UnboundedReceiver<Report>) {
        let (reports, received) = mpsc::unbounded_channel();
        let runner = Self {
            directory,
            environment,
            owner,
            clock,
            reports,
            running: HashMap::new(),
            marks: Marks::default(),
            system: crate::inbox::system_changes(),
        };
        (runner, received)
    }

    pub fn now(&self) -> u64 {
        self.clock.now()
    }

    /// Has the tasks started from now on follow `system` in place of the host's.
    #[cfg(test)]
    fn watch_system(&mut self, system: watch::Receiver<SystemState>) {
        self.system = system;
    }

    /// Starts `subscription`'s task; one Devora stopped stays stopped.
    pub fn start(&mut self, subscription: Subscription) {
        if subscription.state.stopped.is_some() {
            return;
        }
        let id = subscription.id;
        let task = Task {
            test_poll_ms: github::test_poll_ms(&self.environment),
            subscription,
            directory: self.directory.clone(),
            environment: self.environment.clone(),
            owner: self.owner.clone(),
            clock: self.clock.clone(),
            reports: self.reports.clone(),
            queued: VecDeque::new(),
            marks: self.marks.clone(),
            system: self.system.clone(),
        };
        if let Some(replaced) = self.running.insert(id, tokio::spawn(task.run())) {
            replaced.abort();
        }
    }

    pub fn stop(&mut self, id: i64) {
        if let Some(task) = self.running.remove(&id) {
            task.abort();
        }
    }

    /// Stops the subscription `id` and waits until its task has ended, so it reports nothing more: what it started is
    /// killed with it (its process group, `gh` dropped with its request), and an aborted task ends at its next await
    /// point, so the wait is short; `STOP_WAIT` bounds it all the same. False when that ran out, which leaves the
    /// task's late reports to its holder, which drops those of a subscription it no longer has.
    pub async fn stop_and_wait(&mut self, id: i64) -> bool {
        self.marks.lock().unwrap().remove(&id);
        let Some(task) = self.running.remove(&id) else {
            return true;
        };
        task.abort();
        tokio::time::timeout(STOP_WAIT, task).await.is_ok()
    }

    /// Where each failing subscription's failures began to count, as now.
    pub fn marks(&self) -> HashMap<i64, u64> {
        self.marks.lock().unwrap().clone()
    }

    pub fn stop_all(&mut self) {
        for (_, task) in self.running.drain() {
            task.abort();
        }
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        self.stop_all();
    }
}

impl Drop for Sources {
    fn drop(&mut self) {
        let mut live = live().lock().unwrap();
        if live
            .get(&self.runner.directory)
            .is_some_and(|submitting| submitting.same_channel(&self.submitting))
        {
            live.remove(&self.runner.directory);
        }
    }
}

/// The pumps of the agents running in this process, by space directory, for a `submit_pr` that outlives the actor
/// that ran it.
fn live() -> &'static Mutex<HashMap<PathBuf, mpsc::UnboundedSender<Submitting>>> {
    static LIVE: std::sync::OnceLock<Mutex<HashMap<PathBuf, mpsc::UnboundedSender<Submitting>>>> =
        std::sync::OnceLock::new();
    LIVE.get_or_init(Default::default)
}

/// Hands what a `submit_pr` opened to the running actor of the agent in `directory`; false when none runs.
pub(crate) fn hand_to_live(directory: &Path, opened: &Submitted) -> bool {
    let submitting = live().lock().unwrap().get(directory).cloned();
    submitting.is_some_and(|submitting| submitting.send(Submitting::Opened(opened.clone())).is_ok())
}

/// Sleeps until the wall clock reaches `at`, however long the machine sleeps meanwhile.
async fn until(clock: &dyn Clock, at: u64) {
    loop {
        let now = clock.now();
        if now >= at {
            return;
        }
        tokio::time::sleep(Duration::from_millis(at - now).min(LOOK)).await;
    }
}

/// Returns once the Mac is awake, at once if it is. A host that stopped saying counts as awake.
async fn awake(system: &mut watch::Receiver<SystemState>) {
    let _ = system.wait_for(|state| state.awake).await;
}

/// `run` once the Mac is awake, or None when the Mac fell asleep before it ended: the run is dropped with what it
/// started (the command's process group, a poll's `gh`), and neither its failure nor its success counts, since a run
/// cut short by sleep (or one made in a dark wake, which the host doesn't call awake) says nothing of what it watches.
/// What it printed before is delivered all the same, as it was printed.
async fn awake_through<T>(
    system: &mut watch::Receiver<SystemState>,
    run: impl std::future::Future<Output = T>,
) -> Option<T> {
    awake(system).await;
    tokio::select! {
        ended = run => Some(ended),
        _ = system.wait_for(|state| !state.awake) => None,
    }
}

/// A command's process group, killed when its task is stopped during a run. Only while the command itself hasn't
/// been reaped: until then its ID can't have gone to another group, and after a run that ended by itself the guard
/// is let go (`ended`) with nothing killed.
struct Group(Option<i32>);

impl Group {
    fn ended(&mut self) {
        self.0 = None;
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(group) = self.0 {
            // The group is the command's own (`process_group(0)`), so this reaches only what it started.
            unsafe { libc::killpg(group, libc::SIGKILL) };
        }
    }
}

struct Task {
    subscription: Subscription,
    /// The wait between two polls of a pull request in a test run (`github::test_poll_ms`).
    test_poll_ms: Option<u64>,
    directory: PathBuf,
    environment: BTreeMap<String, String>,
    owner: Owner,
    clock: Arc<dyn Clock>,
    reports: mpsc::UnboundedSender<Report>,
    /// When each of the last hour's events was queued.
    queued: VecDeque<u64>,
    marks: Marks,
    system: watch::Receiver<SystemState>,
}

impl Task {
    async fn run(mut self) {
        let id = self.subscription.id;
        match self.subscription.source.clone() {
            Source::Timer { at } => {
                until(self.clock.as_ref(), at).await;
                // Due while the Mac slept, it fires at its wake, not in a dark wake between.
                awake(&mut self.system).await;
                self.event(&format!(
                    "The timer you set for {} is due.",
                    crate::subscriptions::rfc3339(at)
                ));
                let _ = self.reports.send(Report::Ended(id));
            }
            Source::Command { command, .. } => loop {
                let mut system = self.system.clone();
                let Some(run) = awake_through(&mut system, self.once(&command)).await else {
                    continue;
                };
                let Some(run) = run else {
                    return self.over_budget();
                };
                if !self.settle(run).await {
                    return;
                }
            },
            Source::PullRequest { pull } => loop {
                let mut system = self.system.clone();
                let Some(run) = awake_through(&mut system, self.poll(&pull)).await else {
                    continue;
                };
                let Some(run) = run else {
                    return self.over_budget();
                };
                if !self.settle(run).await {
                    return;
                }
            },
        }
    }

    /// Stops the subscription for queuing more than its budget, saying so.
    fn over_budget(&mut self) {
        let reason = format!("it queued more than {BUDGET} notifications in an hour");
        let _ = self.reports.send(Report::Event(self.subscription.id, self.notification(&format!(
            "Devora stopped this subscription: {reason}. Subscribe again to something that says less."
        ))));
        self.subscription.state.stopped = Some(reason);
        self.marks.lock().unwrap().remove(&self.subscription.id);
        let _ = self.reports.send(Report::State(
            self.subscription.id,
            self.subscription.state.clone(),
        ));
    }

    /// Folds a run into the subscription and waits for the next; false when there is none.
    async fn settle(&mut self, mut run: Run) -> bool {
        let id = self.subscription.id;
        let now = self.clock.now();
        let succeeded = run.succeeded;
        run.offline = !succeeded && !self.system.borrow().online;
        let offline = run.offline;
        let mut next = self.subscription.after_run(now, run);
        crate::inbox::mark(
            &self.marks,
            &self.subscription,
            succeeded,
            crate::inbox::system_state(),
            crate::inbox::attended_now(),
        );
        if let (Source::PullRequest { .. }, Then::RunAt(at), Some(ms)) =
            (&self.subscription.source, &mut next.then, self.test_poll_ms)
        {
            *at = now.saturating_add(ms);
        }
        for printed in next.printed {
            self.printed(printed);
        }
        for event in &next.events {
            self.event(event);
        }
        match next.then {
            Then::RunAt(at) => {
                let _ = self
                    .reports
                    .send(Report::State(id, self.subscription.state.clone()));
                if offline {
                    // A run that failed offline is tried again as soon as the Mac is back online, without its wait.
                    let mut system = self.system.clone();
                    tokio::select! {
                        _ = until(self.clock.as_ref(), at) => {}
                        _ = system.wait_for(|state| state.online) => {}
                    }
                } else {
                    until(self.clock.as_ref(), at).await;
                }
                true
            }
            Then::Stop => {
                let _ = self
                    .reports
                    .send(Report::State(id, self.subscription.state.clone()));
                false
            }
            Then::End => {
                let _ = self.reports.send(Report::Ended(id));
                false
            }
        }
    }

    /// Polls the pull request once, queuing what it found within the budget. None when that went over it.
    async fn poll(&mut self, pull: &PullRequest) -> Option<Run> {
        let mut cursor = self
            .subscription
            .state
            .github
            .clone()
            .map_or_else(Default::default, |cursor| *cursor);
        match self.polled(pull, &mut cursor).await {
            Ok(polled) => {
                for event in &polled.events {
                    if !self.within_budget() {
                        return None;
                    }
                    if let Ok(event) = Notification::new(
                        &self.subscription.subject,
                        &event.line,
                        Some(&event.pointer),
                    ) {
                        let _ = self
                            .reports
                            .send(Report::Event(self.subscription.id, event));
                    }
                }
                self.subscription.state.github = Some(Box::new(cursor));
                Some(Run {
                    succeeded: true,
                    lines: vec![],
                    failure: String::new(),
                    ended: polled.ended,
                    not_before: polled.not_before,
                    offline: false,
                })
            }
            Err(failed) => Some(Run {
                succeeded: false,
                lines: vec![],
                failure: failed.reason,
                ended: false,
                not_before: failed.not_before,
                offline: false,
            }),
        }
    }

    /// One poll as the agent's identity, if it has one, asked again once with freshly minted credentials when GitHub
    /// refuses them (a minted token revoked early), else as the user's own `gh` login; the cursor moves only when it
    /// went through.
    async fn polled(
        &self,
        pull: &PullRequest,
        cursor: &mut github::Cursor,
    ) -> Result<Polled, Failed> {
        let now = self.clock.now();
        let (marker, github) = match &self.owner {
            Owner::Agent { marker, github } => (marker, github),
            Owner::User => {
                let gh = real_gh(&self.environment).ok_or_else(|| {
                    Failed::from("there is no `gh` on your login shell's PATH".to_owned())
                })?;
                let mut fetch = Gh {
                    program: &gh,
                    directory: &self.directory,
                    environment: &self.environment,
                    token: None,
                };
                return github::poll(&mut fetch, pull, None, &Own::User, cursor, now).await;
            }
        };
        let gh = real_gh(&self.environment).ok_or_else(|| {
            Failed::from("there is no `gh` on the PATH your agent was launched with".to_owned())
        })?;
        let identity = github.identity.read().unwrap().clone();
        let own = Own::Agent {
            marker,
            posted: &github.posted,
        };
        let mut fetch = Gh {
            program: &gh,
            directory: &self.directory,
            environment: &self.environment,
            token: None,
        };
        let Some(identity) = identity else {
            return github::poll(&mut fetch, pull, None, &own, cursor, now).await;
        };
        let home = self.environment.get("HOME").map(String::as_str);
        let secret = identity
            .secret()
            .read_apart(home, github.keychain.clone())
            .await
            .map_err(|error| Failed::from(format!("your GitHub identity's secret: {error}")))?;
        let mut stale = false;
        loop {
            let acting =
                github_identity::acting(&identity, &pull.repo, &mut fetch, &secret, now, stale)
                    .await
                    .map_err(|error| Failed::from(format!("your GitHub identity: {error}")))?;
            fetch.token = Some(acting.token.clone());
            match github::poll(&mut fetch, pull, Some(&acting.login), &own, cursor, now).await {
                Err(failed) if failed.unauthorized && !stale => stale = true,
                result => {
                    return result.map_err(|failed| Failed {
                        reason: github_identity::redacted(
                            &failed.reason,
                            &[&secret, &acting.token],
                        ),
                        ..failed
                    })
                }
            }
        }
    }

    fn notification(&self, line: &str) -> Notification {
        Notification::new(&self.subscription.subject, line, None).unwrap_or_else(|_| {
            Notification::new("A subscription", "(an event with no text)", None)
                .expect("a notification with text")
        })
    }

    /// Queues an event; a line with nothing to say is none.
    fn event(&mut self, line: &str) {
        if let Ok(event) = Notification::new(&self.subscription.subject, line, None) {
            let _ = self
                .reports
                .send(Report::Event(self.subscription.id, event));
        }
    }

    /// Queues a line the command printed; one with nothing to say is none.
    fn printed(&mut self, printed: Printed) {
        if let Ok(event) = Notification::new(&self.subscription.subject, &printed.line, None) {
            let _ = self
                .reports
                .send(Report::Printed(self.subscription.id, event, printed));
        }
    }

    /// Whether one more event fits the last hour's budget, counting it if so.
    fn within_budget(&mut self) -> bool {
        let now = self.clock.now();
        while self
            .queued
            .front()
            .is_some_and(|at| now.saturating_sub(*at) >= BUDGET_WINDOW)
        {
            self.queued.pop_front();
        }
        if self.queued.len() >= BUDGET {
            return false;
        }
        self.queued.push_back(now);
        true
    }

    /// Runs the command once. Its lines are queued as it prints them, or kept for the run's end when the
    /// subscription is a one-off, whose failed runs say nothing. None when it went over its budget, which stops it.
    async fn once(&mut self, command: &str) -> Option<Run> {
        let spawned = tokio::process::Command::new("/bin/sh")
            .args(["-c", command])
            .current_dir(&self.directory)
            .env_clear()
            .envs(&self.environment)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true)
            .spawn();
        let mut child = match spawned {
            Ok(child) => child,
            Err(error) => {
                return Some(Run {
                    succeeded: false,
                    lines: vec![],
                    failure: format!("it couldn't be started: {error}"),
                    ended: false,
                    not_before: None,
                    offline: false,
                })
            }
        };
        let mut group = Group(child.id().map(|pid| pid as i32));
        let mut stderr = child.stderr.take().expect("piped");
        // The end of what it wrote to stderr says why it failed.
        let said = tokio::spawn(async move {
            let mut tail = Vec::new();
            let mut chunk = [0u8; 4096];
            while let Ok(read @ 1..) = stderr.read(&mut chunk).await {
                tail.extend_from_slice(&chunk[..read]);
                let excess = tail.len().saturating_sub(4096);
                tail.drain(..excess);
            }
            String::from_utf8_lossy(&tail)
                .lines()
                .rev()
                .find(|line| !line.trim().is_empty())
                .unwrap_or_default()
                .trim()
                .to_owned()
        });
        let mut stdout = BufReader::new(child.stdout.take().expect("piped"));
        let mut kept = vec![];
        loop {
            let mut line = Vec::new();
            let read = (&mut stdout)
                .take(LINE_LIMIT)
                .read_until(b'\n', &mut line)
                .await;
            if !matches!(read, Ok(1..)) {
                break;
            }
            let cut = line.last() != Some(&b'\n') && line.len() as u64 == LINE_LIMIT;
            if cut {
                // The rest of an overlong line isn't another event.
                let mut rest = Vec::new();
                while matches!(
                    (&mut stdout)
                        .take(LINE_LIMIT)
                        .read_until(b'\n', &mut rest)
                        .await,
                    Ok(1..)
                ) && rest.last() != Some(&b'\n')
                {
                    rest.clear();
                }
            }
            let line = String::from_utf8_lossy(&line).trim().to_owned();
            if line.is_empty() {
                continue;
            }
            if !self.within_budget() {
                return None;
            }
            let printed = Printed { line, cut };
            if self.subscription.once {
                kept.push(printed);
            } else {
                self.printed(printed);
            }
        }
        let status = child.wait().await;
        group.ended();
        let said = said.await.unwrap_or_default();
        let (succeeded, exit) = match status {
            Ok(status) if status.success() => (true, String::new()),
            Ok(status) => (
                false,
                status.code().map_or("ended by a signal".into(), |code| {
                    format!("exit code {code}")
                }),
            ),
            Err(error) => (false, format!("its exit couldn't be read: {error}")),
        };
        Some(Run {
            succeeded,
            lines: kept,
            failure: if said.is_empty() {
                exit
            } else {
                format!("{exit}: {}", said.chars().take(200).collect::<String>())
            },
            ended: false,
            not_before: None,
            offline: false,
        })
    }
}

/// Who `identity` acts as on GitHub, as the agent's polls would: its login, for the user to check what they set.
/// With `repo` (`owner/name`), an App's is checked for an installation there too; without it, its key is checked
/// against the App. `environment` is a launch's, whose `PATH` has the real `gh`.
pub async fn check_github_identity(
    identity: &GitHubIdentity,
    repo: Option<&str>,
    environment: &BTreeMap<String, String>,
    keychain: Arc<dyn Keychain>,
) -> Result<String, String> {
    let gh = real_gh(environment).ok_or("there is no `gh` on your PATH")?;
    let home = environment.get("HOME").map(String::as_str);
    let secret = identity.secret().read_apart(home, keychain).await?;
    let directory = std::env::temp_dir();
    let mut fetch = Gh {
        program: &gh,
        directory: &directory,
        environment,
        token: None,
    };
    let now = WallClock.now();
    match (identity, repo) {
        (GitHubIdentity::App { app_id, .. }, None) => {
            let jwt = github_identity::jwt(*app_id, &secret, now / 1000)?;
            let app = fetch.as_app("GET", "app", &jwt).await?;
            app.body["slug"]
                .as_str()
                .filter(|_| app.status == 200)
                .map(|slug| format!("{slug}[bot]"))
                .ok_or_else(|| {
                    github_identity::redacted(
                        &format!(
                            "GitHub refused the App's key: {}",
                            app.body["message"].as_str().unwrap_or("no reason given")
                        ),
                        &[&jwt],
                    )
                })
        }
        (identity, repo) => github_identity::acting(
            identity,
            repo.unwrap_or_default(),
            &mut fetch,
            &secret,
            now,
            true,
        )
        .await
        .map(|acting| acting.login),
    }
}

/// How long one request to GitHub may take.
const REQUEST_LIMIT: Duration = Duration::from_secs(60);

/// GitHub, through the real `gh` (`gh api -i`), run in the agent's space with its CLI's launch environment, as `token`
/// when there is one (`GH_TOKEN`, for that one run).
struct Gh<'a> {
    program: &'a Path,
    directory: &'a PathBuf,
    environment: &'a BTreeMap<String, String>,
    token: Option<String>,
}

impl Gh<'_> {
    /// Runs `gh api -i` with `arguments` as `token` (else as the fetch's own), saying `secrets` nowhere.
    async fn api(
        &self,
        arguments: &[&str],
        token: Option<&str>,
        secrets: &[&str],
    ) -> Result<Answer, String> {
        let program = self.program.display().to_string();
        let mut command = tokio::process::Command::new(self.program);
        command
            .args(["api", "-i"])
            .args(arguments)
            .current_dir(self.directory)
            .env_clear()
            .envs(self.environment)
            .stdin(Stdio::null())
            .kill_on_drop(true);
        if let Some(token) = token.or(self.token.as_deref()) {
            command.env("GH_TOKEN", token);
        }
        let output = tokio::time::timeout(REQUEST_LIMIT, command.output())
            .await
            .map_err(|_| format!("`{program} api` took more than a minute"))?
            .map_err(|error| format!("`{program}` couldn't be run: {error}"))?;
        // `gh api` exits 1 on a 304 too, so the answer it printed is what counts.
        Answer::read(&String::from_utf8_lossy(&output.stdout)).ok_or_else(|| {
            let said = String::from_utf8_lossy(&output.stderr);
            let said = said.lines().rev().find(|line| !line.trim().is_empty());
            let mut secrets = secrets.to_vec();
            secrets.extend(self.token.as_deref());
            github_identity::redacted(
                &format!(
                    "`{program} api` failed{}",
                    said.map_or(String::new(), |said| format!(": {}", said.trim()))
                ),
                &secrets,
            )
        })
    }
}

impl Fetch for Gh<'_> {
    async fn get(&mut self, path: &str, etag: Option<&str>) -> Result<Answer, String> {
        let header = etag.map(|etag| format!("If-None-Match: {etag}"));
        let mut arguments = vec![];
        if let Some(header) = &header {
            arguments.extend(["-H", header.as_str()]);
        }
        arguments.push(path);
        self.api(&arguments, None, &[]).await
    }

    async fn as_token(&mut self, path: &str, token: &str) -> Result<Answer, String> {
        self.api(&[path], Some(token), &[token]).await
    }

    async fn as_app(&mut self, method: &str, path: &str, jwt: &str) -> Result<Answer, String> {
        let header = format!("Authorization: Bearer {jwt}");
        // `-H` replaces the `Authorization` gh would send for `GH_TOKEN`, which is set so that gh never reaches for
        // the user's own login.
        self.api(&["-X", method, "-H", &header, path], Some(jwt), &[jwt])
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// A clock the test moves.
    struct Moved(AtomicU64);

    impl Clock for Moved {
        fn now(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    fn sources(clock: Arc<Moved>) -> (tempfile::TempDir, Sources, mpsc::UnboundedReceiver<Report>) {
        let space = tempfile::tempdir().unwrap();
        let environment = BTreeMap::from([("PATH".to_owned(), std::env::var("PATH").unwrap())]);
        let github = GitHubAccess {
            identity: Default::default(),
            posted: Default::default(),
            keychain: Arc::new(devora_platform::credentials::MemoryKeychain::default()),
        };
        let (sources, reports, _) = Sources::new(
            space.path().to_path_buf(),
            environment,
            "agent",
            github,
            clock,
        );
        (space, sources, reports)
    }

    fn subscription(id: i64, source: Source, once: bool) -> Subscription {
        Subscription {
            id,
            subject: "PR #7".into(),
            source,
            once,
            state: State::default(),
        }
    }

    async fn next(reports: &mut mpsc::UnboundedReceiver<Report>) -> Report {
        tokio::time::timeout(Duration::from_secs(20), reports.recv())
            .await
            .expect("a report in time")
            .expect("the task reports")
    }

    fn line(report: Report) -> String {
        match report {
            Report::Event(_, event) | Report::Printed(_, event, _) => event.line().to_owned(),
            other => panic!("not an event: {other:?}"),
        }
    }

    // The Mac was asleep past the timer's time: the timer fires at the first look after it, not that much later.
    #[tokio::test(start_paused = true)]
    async fn a_timer_fires_when_the_wall_clock_has_passed_its_time_however_it_got_there() {
        let clock = Arc::new(Moved(AtomicU64::new(1_000_000)));
        let (_space, mut sources, mut reports) = sources(clock.clone());
        sources.start(subscription(
            1,
            Source::Timer {
                at: 1_000_000 + 3_600_000,
            },
            true,
        ));
        // Ten minutes of the tokio clock pass, and none of the wall clock: nothing fires.
        tokio::time::sleep(Duration::from_secs(600)).await;
        assert!(reports.try_recv().is_err());
        // The wall clock jumps past the time (a sleep): the next look fires it.
        clock.0.store(1_000_000 + 7_200_000, Ordering::SeqCst);
        assert_eq!(
            line(next(&mut reports).await),
            "The timer you set for 1970-01-01T01:16:40Z is due."
        );
        assert!(matches!(next(&mut reports).await, Report::Ended(1)));
    }

    #[tokio::test]
    async fn a_commands_lines_are_events_as_they_are_printed_and_it_runs_in_the_space_with_its_environment(
    ) {
        let clock = Arc::new(Moved(AtomicU64::new(5_000)));
        let (space, mut sources, mut reports) = sources(clock);
        std::fs::write(space.path().join("marker"), "").unwrap();
        let command = "ls; echo; echo \"  path:${PATH:+set} home:${HOME:-unset}  \"";
        sources.start(subscription(
            1,
            Source::Command {
                command: command.into(),
                wait: 3600,
            },
            false,
        ));
        assert_eq!(line(next(&mut reports).await), "marker");
        assert_eq!(line(next(&mut reports).await), "path:set home:unset");
        let Report::State(1, state) = next(&mut reports).await else {
            panic!("the run's end is recorded")
        };
        assert_eq!(state.last_run, Some(5_000));
        assert_eq!(state.failed_runs, 0);
    }

    #[tokio::test]
    async fn a_failed_run_says_how_it_failed_with_the_end_of_its_stderr() {
        let clock = Arc::new(Moved(AtomicU64::new(0)));
        let (_space, mut sources, mut reports) = sources(clock);
        sources.start(subscription(
            1,
            Source::Command {
                command: "echo first >&2; echo 'no such host' >&2; exit 3".into(),
                wait: 3600,
            },
            false,
        ));
        assert_eq!(
            line(next(&mut reports).await),
            "The command failed (exit code 3: no such host). Devora keeps running it and tells you when it works again."
        );
        let Report::State(1, state) = next(&mut reports).await else {
            panic!("the failure is recorded")
        };
        assert_eq!(state.failed_runs, 1);
    }

    /// The host's state, which the test changes.
    fn system(sources: &mut Sources) -> watch::Sender<SystemState> {
        let (system, watched) = watch::channel(SystemState::default());
        sources.watch_system(watched);
        system
    }

    fn command(command: &str) -> Source {
        Source::Command {
            command: command.into(),
            wait: 3600,
        }
    }

    // A run the Mac's sleep cut short (or one in a dark wake) says nothing of what it watches: it is stopped, what it
    // printed before is delivered, and it runs again at the wake, with no failure counted or told.
    #[tokio::test]
    async fn a_run_cut_short_by_sleep_counts_for_nothing_and_runs_again_at_the_wake() {
        let clock = Arc::new(Moved(AtomicU64::new(0)));
        let (space, mut sources, mut reports) = sources(clock);
        let system = system(&mut sources);
        sources.start(subscription(
            1,
            command("echo $$ > pid; echo waiting; test -f woke && echo news && exit; sleep 600"),
            false,
        ));
        assert_eq!(line(next(&mut reports).await), "waiting");
        let pid: i32 = std::fs::read_to_string(space.path().join("pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        system.send_modify(|state| state.awake = false);
        // The cut run's process is stopped, not left beside the next.
        tokio::time::timeout(Duration::from_secs(60), async {
            while unsafe { libc::kill(pid, 0) } == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the run's process is stopped");
        std::fs::write(space.path().join("woke"), "").unwrap();
        system.send_modify(|state| state.awake = true);
        assert_eq!(line(next(&mut reports).await), "waiting");
        assert_eq!(line(next(&mut reports).await), "news");
        let Report::State(1, state) = next(&mut reports).await else {
            panic!("the run at the wake is the first that counts")
        };
        assert_eq!(state.failed_runs, 0);
    }

    // A timer that came due while the Mac slept fires at its wake, once.
    #[tokio::test(start_paused = true)]
    async fn a_timer_due_during_sleep_fires_once_at_the_wake() {
        let clock = Arc::new(Moved(AtomicU64::new(10_000)));
        let (_space, mut sources, mut reports) = sources(clock);
        let system = system(&mut sources);
        system.send_modify(|state| state.awake = false);
        sources.start(subscription(1, Source::Timer { at: 5_000 }, true));
        tokio::time::sleep(Duration::from_secs(600)).await;
        assert!(reports.try_recv().is_err());
        system.send_modify(|state| state.awake = true);
        assert_eq!(
            line(next(&mut reports).await),
            "The timer you set for 1970-01-01T00:00:05Z is due."
        );
        assert!(matches!(next(&mut reports).await, Report::Ended(1)));
    }

    // A one-off that succeeded is over: a sleep and a wake after it don't run it again.
    #[tokio::test]
    async fn a_one_off_that_succeeded_before_a_sleep_doesnt_run_at_the_wake() {
        let clock = Arc::new(Moved(AtomicU64::new(0)));
        let (_space, mut sources, mut reports) = sources(clock);
        let system = system(&mut sources);
        sources.start(subscription(1, command("echo done"), true));
        assert_eq!(line(next(&mut reports).await), "done");
        assert!(matches!(next(&mut reports).await, Report::Ended(1)));
        system.send_modify(|state| state.awake = false);
        system.send_modify(|state| state.awake = true);
        let task = sources.runner.running.remove(&1).expect("its task");
        tokio::time::timeout(Duration::from_secs(20), task)
            .await
            .expect("its task is over")
            .unwrap();
        assert!(reports.try_recv().is_err());
    }

    // While the Mac is offline a failure is its state, not news: it is counted, the agent isn't told, and the command
    // runs again as soon as the Mac is online, without its wait; working then isn't news either.
    #[tokio::test]
    async fn a_failure_while_offline_isnt_told_and_runs_again_once_online() {
        let clock = Arc::new(Moved(AtomicU64::new(0)));
        let (space, mut sources, mut reports) = sources(clock);
        let system = system(&mut sources);
        system.send_modify(|state| state.online = false);
        sources.start(subscription(1, command("test -f online && echo up"), false));
        let Report::State(1, state) = next(&mut reports).await else {
            panic!("the failure is counted, and nothing told")
        };
        assert_eq!(state.failed_runs, 1);
        std::fs::write(space.path().join("online"), "").unwrap();
        system.send_modify(|state| state.online = true);
        assert_eq!(line(next(&mut reports).await), "up");
        let Report::State(1, state) = next(&mut reports).await else {
            panic!("it works again, which isn't news")
        };
        assert_eq!(state.failed_runs, 0);
    }

    // The night shift works with the screen locked: a Mac that is awake and online runs its subscriptions and tells
    // their failures, locked or not.
    #[tokio::test]
    async fn a_failure_on_a_locked_mac_that_is_awake_is_told() {
        let clock = Arc::new(Moved(AtomicU64::new(0)));
        let (_space, mut sources, mut reports) = sources(clock);
        let system = system(&mut sources);
        system.send_modify(|state| state.attended = false);
        sources.start(subscription(1, command("exit 4"), false));
        assert_eq!(
            line(next(&mut reports).await),
            "The command failed (exit code 4). Devora keeps running it and tells you when it works again."
        );
    }

    #[tokio::test]
    async fn a_one_off_delivers_what_its_successful_run_printed_and_ends() {
        let clock = Arc::new(Moved(AtomicU64::new(0)));
        let (space, mut sources, mut reports) = sources(clock.clone());
        // Fails until the file exists, as "tell me when the build is done" would.
        sources.start(subscription(
            1,
            Source::Command {
                command: "echo trying; test -f done && echo built".into(),
                wait: 5,
            },
            true,
        ));
        let Report::State(1, state) = next(&mut reports).await else {
            panic!("a failed try is recorded, and says nothing")
        };
        assert_eq!(state.failed_runs, 1);
        std::fs::write(space.path().join("done"), "").unwrap();
        clock.0.store(60_000, Ordering::SeqCst);
        let mut seen = vec![];
        loop {
            match next(&mut reports).await {
                Report::Event(_, event) | Report::Printed(_, event, _) => {
                    seen.push(event.line().to_owned())
                }
                Report::Ended(1) => break,
                Report::State(..) => {}
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(seen, ["trying", "built"]);
    }

    // The queue has no other bound, and each batch is a turn.
    #[tokio::test]
    async fn a_command_that_prints_past_its_budget_is_stopped_saying_so() {
        let clock = Arc::new(Moved(AtomicU64::new(0)));
        let (space, mut sources, mut reports) = sources(clock);
        let started = space.path().join("started");
        let command = format!("echo $$ > {}; yes line", started.display());
        sources.start(subscription(1, Source::Command { command, wait: 5 }, false));
        for _ in 0..BUDGET {
            assert_eq!(line(next(&mut reports).await), "line");
        }
        assert!(line(next(&mut reports).await).starts_with(
            "Devora stopped this subscription: it queued more than 200 notifications in an hour."
        ));
        let Report::State(1, state) = next(&mut reports).await else {
            panic!("the stop is recorded")
        };
        assert!(state.stopped.is_some());
        // Its process is gone with it.
        let pid: i32 = std::fs::read_to_string(&started)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        for _ in 0..200 {
            if unsafe { libc::kill(pid, 0) } != 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the command still runs");
    }

    #[tokio::test]
    async fn stopping_a_subscription_kills_what_its_command_started() {
        let clock = Arc::new(Moved(AtomicU64::new(0)));
        let (space, mut sources, mut reports) = sources(clock);
        let child = space.path().join("child");
        let command = format!(
            "sleep 600 & echo $! > {}; echo started; wait",
            child.display()
        );
        sources.start(subscription(1, Source::Command { command, wait: 5 }, false));
        assert_eq!(line(next(&mut reports).await), "started");
        let pid: i32 = std::fs::read_to_string(&child)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(unsafe { libc::kill(pid, 0) }, 0, "the command's child runs");
        sources.stop(1);
        for _ in 0..200 {
            if unsafe { libc::kill(pid, 0) } != 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the command's child outlived its subscription");
    }
}
