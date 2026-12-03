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

use crate::github::{self, Answer, Fetch, PullRequest};
use crate::notifications::Notification;
use crate::subscriptions::{Run, Source, State, Subscription, Then, BUDGET, BUDGET_WINDOW};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// The wall clock, in Unix milliseconds.
pub(crate) trait Clock: Send + Sync {
    fn now(&self) -> u64;
}

pub(crate) struct WallClock;

impl Clock for WallClock {
    fn now(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_millis() as u64)
    }
}

/// How long a task sleeps at most before it looks at the clock again.
const LOOK: Duration = Duration::from_secs(30);

/// The most of one line Devora reads; the rest of it is skipped.
const LINE_LIMIT: u64 = 64 * 1024;

/// What a subscription's task tells the actor.
#[derive(Debug)]
pub(crate) enum Report {
    /// Something to tell the agent.
    Event(Notification),
    /// How the subscription's runs go now.
    State(i64, State),
    /// The subscription is over, and leaves the table.
    Ended(i64),
}

/// The running subscriptions of one agent.
pub(crate) struct Sources {
    /// Where a command runs, and with what environment: the agent's space, and its CLI's launch environment.
    directory: PathBuf,
    environment: BTreeMap<String, String>,
    /// What the agent marks its own comments with (`github::marker`).
    marker: String,
    clock: Arc<dyn Clock>,
    reports: mpsc::UnboundedSender<Report>,
    running: HashMap<i64, JoinHandle<()>>,
}

impl Sources {
    pub fn new(
        directory: PathBuf,
        environment: BTreeMap<String, String>,
        agent: &str,
        clock: Arc<dyn Clock>,
    ) -> (Self, mpsc::UnboundedReceiver<Report>) {
        let (reports, received) = mpsc::unbounded_channel();
        let sources = Self {
            directory,
            environment,
            marker: github::marker(agent),
            clock,
            reports,
            running: HashMap::new(),
        };
        (sources, received)
    }

    pub fn now(&self) -> u64 {
        self.clock.now()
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
            marker: self.marker.clone(),
            clock: self.clock.clone(),
            reports: self.reports.clone(),
            queued: VecDeque::new(),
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

    pub fn stop_all(&mut self) {
        for (_, task) in self.running.drain() {
            task.abort();
        }
    }
}

impl Drop for Sources {
    fn drop(&mut self) {
        self.stop_all();
    }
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
    marker: String,
    clock: Arc<dyn Clock>,
    reports: mpsc::UnboundedSender<Report>,
    /// When each of the last hour's events was queued.
    queued: VecDeque<u64>,
}

impl Task {
    async fn run(mut self) {
        let id = self.subscription.id;
        match self.subscription.source.clone() {
            Source::Timer { at } => {
                until(self.clock.as_ref(), at).await;
                self.event(&format!(
                    "The timer you set for {} is due.",
                    crate::subscriptions::rfc3339(at)
                ));
                let _ = self.reports.send(Report::Ended(id));
            }
            Source::Command { command, .. } => loop {
                let Some(run) = self.once(&command).await else {
                    return self.over_budget();
                };
                if !self.settle(run).await {
                    return;
                }
            },
            Source::PullRequest { pull, gh, me } => loop {
                let Some(run) = self.poll(&pull, &gh, me.as_deref()).await else {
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
        let _ = self.reports.send(Report::Event(self.notification(&format!(
            "Devora stopped this subscription: {reason}. Subscribe again to something that says less."
        ))));
        self.subscription.state.stopped = Some(reason);
        let _ = self.reports.send(Report::State(
            self.subscription.id,
            self.subscription.state.clone(),
        ));
    }

    /// Folds a run into the subscription and waits for the next; false when there is none.
    async fn settle(&mut self, run: Run) -> bool {
        let id = self.subscription.id;
        let now = self.clock.now();
        let mut next = self.subscription.after_run(now, run);
        if let (Source::PullRequest { .. }, Then::RunAt(at), Some(ms)) =
            (&self.subscription.source, &mut next.then, self.test_poll_ms)
        {
            *at = now.saturating_add(ms);
        }
        for event in &next.events {
            self.event(event);
        }
        match next.then {
            Then::RunAt(at) => {
                let _ = self
                    .reports
                    .send(Report::State(id, self.subscription.state.clone()));
                until(self.clock.as_ref(), at).await;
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
    async fn poll(&mut self, pull: &PullRequest, gh: &str, me: Option<&str>) -> Option<Run> {
        let mut cursor = self
            .subscription
            .state
            .github
            .clone()
            .map_or_else(Default::default, |cursor| *cursor);
        let mut fetch = Gh {
            program: gh,
            directory: &self.directory,
            environment: &self.environment,
        };
        match github::poll(
            &mut fetch,
            pull,
            me,
            &self.marker,
            &mut cursor,
            self.clock.now(),
        )
        .await
        {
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
                        let _ = self.reports.send(Report::Event(event));
                    }
                }
                self.subscription.state.github = Some(Box::new(cursor));
                Some(Run {
                    succeeded: true,
                    lines: vec![],
                    failure: String::new(),
                    ended: polled.ended,
                    not_before: polled.not_before,
                })
            }
            Err(failed) => Some(Run {
                succeeded: false,
                lines: vec![],
                failure: failed.reason,
                ended: false,
                not_before: failed.not_before,
            }),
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
            let _ = self.reports.send(Report::Event(event));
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
            if line.last() != Some(&b'\n') && line.len() as u64 == LINE_LIMIT {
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
            if self.subscription.once {
                kept.push(line);
            } else {
                self.event(&line);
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
        })
    }
}

/// How long one request to GitHub may take.
const REQUEST_LIMIT: Duration = Duration::from_secs(60);

/// GitHub, through the agent's `gh` (`gh api -i`), run in its space with its CLI's launch environment.
struct Gh<'a> {
    program: &'a str,
    directory: &'a PathBuf,
    environment: &'a BTreeMap<String, String>,
}

impl Fetch for Gh<'_> {
    async fn get(&mut self, path: &str, etag: Option<&str>) -> Result<Answer, String> {
        let program = match self.program.strip_prefix("~/") {
            Some(rest) => match self.environment.get("HOME") {
                Some(home) => format!("{home}/{rest}"),
                None => self.program.to_owned(),
            },
            None => self.program.to_owned(),
        };
        let mut command = tokio::process::Command::new(&program);
        command.args(["api", "-i"]);
        if let Some(etag) = etag {
            command.args(["-H", &format!("If-None-Match: {etag}")]);
        }
        let run = command
            .arg(path)
            .current_dir(self.directory)
            .env_clear()
            .envs(self.environment)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        let output = tokio::time::timeout(REQUEST_LIMIT, run)
            .await
            .map_err(|_| format!("`{program} api` took more than a minute"))?
            .map_err(|error| format!("`{program}` couldn't be run: {error}"))?;
        // `gh api` exits 1 on a 304 too, so the answer it printed is what counts.
        Answer::read(&String::from_utf8_lossy(&output.stdout)).ok_or_else(|| {
            let said = String::from_utf8_lossy(&output.stderr);
            let said = said.lines().rev().find(|line| !line.trim().is_empty());
            format!(
                "`{program} api` failed{}",
                said.map_or(String::new(), |said| format!(": {}", said.trim()))
            )
        })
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
        let (sources, reports) =
            Sources::new(space.path().to_path_buf(), environment, "agent", clock);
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
            Report::Event(event) => event.line().to_owned(),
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
                Report::Event(event) => seen.push(event.line().to_owned()),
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
