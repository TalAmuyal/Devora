//! One app-owned periodic worker, with a host-provided global hold.
use devora_agent_space::bases::{self, Resolved};
use devora_app::log::{Level, Log};
use devora_config::repo_update::Settings;
use devora_config::{config, profile};
use devora_platform::clock::{ContinuousClock, MonotonicClock};
use devora_platform::priority::{Lift, SystemThreadPriority, ThreadPriority};
use devora_state::{Store, Subscription};
use devora_workspace::repo_update;
use std::collections::BTreeSet;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use tokio::sync::{oneshot, watch, Notify};

pub const LAUNCH_DELAY: Duration = Duration::from_secs(10);
/// Shutdown bounds the host's wait. A checkout that exceeds it keeps its worker
/// and cooperative lock until it finishes. It is never signalled or killed.
pub const SHUTDOWN_WAIT: Duration = Duration::from_secs(30);

/// Hosts own persistence. The queue type is shared transport, independent of
/// Store ownership, so a host can publish its own persisted flag through feed().
pub trait PauseSource: Send + Sync {
    fn paused(&self) -> bool;
    /// Register atomically with publication, yielding the current bool followed
    /// by committed changes, as ADR-013's Store contract does.
    fn subscribe(&self) -> Subscription<bool>;
}

impl PauseSource for Store {
    fn paused(&self) -> bool {
        self.global_paused()
    }
    fn subscribe(&self) -> Subscription<bool> {
        self.subscribe_global_pause()
    }
}

struct Schedule {
    settings: Settings,
    next: Option<Duration>,
}

impl Schedule {
    fn new(settings: Settings, now: Duration) -> Self {
        Self {
            settings,
            next: settings.enabled.then(|| now + LAUNCH_DELAY),
        }
    }
    fn configure(&mut self, settings: Settings, now: Duration) {
        if self.settings == settings {
            return;
        }
        let enabling = !self.settings.enabled && settings.enabled;
        self.settings = settings;
        self.next = if enabling {
            Some(now + LAUNCH_DELAY)
        } else {
            self.deadline(now)
        };
    }
    fn deadline(&self, now: Duration) -> Option<Duration> {
        self.settings
            .enabled
            .then(|| {
                now.checked_add(Duration::from_secs(
                    u64::from(self.settings.interval_minutes) * 60,
                ))
            })
            .flatten()
    }
    fn completed(&mut self, now: Duration) {
        self.next = self.deadline(now);
    }
    fn due(&self, now: Duration) -> bool {
        self.next.is_some_and(|next| next <= now)
    }
}

/// `repo_update::update`, or a test's.
type Update =
    Arc<dyn Fn(&Path, bool, &AtomicBool) -> Result<repo_update::Outcome, String> + Send + Sync>;

/// What the host does once a round is over, with what it fetched.
pub type AfterRound = Arc<dyn Fn() -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

struct Work {
    config_path: PathBuf,
    pause: Arc<dyn PauseSource>,
    log: Arc<Log>,
    update: Update,
    after_round: Option<AfterRound>,
    clock: Arc<dyn MonotonicClock>,
    requested: AtomicBool,
    stop: AtomicBool,
    wake: Notify,
    progress: (Mutex<Progress>, Condvar),
}

/// What a shutdown waits on: a repo's update while it runs, which is admitted under this lock so that none starts
/// after the stop, and whether the worker has ended.
#[derive(Default)]
struct Progress {
    updating: bool,
    finished: bool,
}

impl Work {
    fn progress(&self) -> std::sync::MutexGuard<'_, Progress> {
        self.progress.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether the next repo's update may start: never once the stop is set.
    fn admit(&self) -> bool {
        let mut progress = self.progress();
        if self.stop.load(Ordering::Acquire) {
            return false;
        }
        progress.updating = true;
        true
    }

    fn release(&self) {
        self.progress().updating = false;
        self.progress.1.notify_all();
    }
}

pub struct RepoUpdater {
    work: Arc<Work>,
    settings: watch::Sender<Settings>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl RepoUpdater {
    pub fn start(
        config_path: PathBuf,
        settings: Settings,
        pause: Arc<dyn PauseSource>,
        log: Arc<Log>,
        after_round: Option<AfterRound>,
    ) -> Result<Self, String> {
        Self::with_update(
            config_path,
            settings,
            pause,
            log,
            Arc::new(repo_update::update),
            after_round,
            Arc::new(ContinuousClock),
        )
    }

    fn with_update(
        config_path: PathBuf,
        settings: Settings,
        pause: Arc<dyn PauseSource>,
        log: Arc<Log>,
        update: Update,
        after_round: Option<AfterRound>,
        clock: Arc<dyn MonotonicClock>,
    ) -> Result<Self, String> {
        let work = Arc::new(Work {
            config_path,
            pause,
            log,
            update,
            after_round,
            clock,
            requested: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            wake: Notify::new(),
            progress: Default::default(),
        });
        let (settings, changes) = watch::channel(settings);
        let run = work.clone();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let thread = std::thread::Builder::new()
            .name("devora-repo-updater".into())
            .spawn(move || {
                if let Err(error) = runtime.block_on(run_worker(run.clone(), changes)) {
                    run.log
                        .write(Level::Warn, &format!("repo-update clock failed: {error}"));
                }
                run.progress().finished = true;
                run.progress.1.notify_all();
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            work,
            settings,
            thread: Mutex::new(Some(thread)),
        })
    }

    pub fn run_now(&self) {
        if !self.work.stop.load(Ordering::Acquire) {
            self.work.requested.store(true, Ordering::Release);
            self.work
                .log
                .write(Level::Info, "repo-update manual round requested");
            self.work.wake.notify_one();
        }
    }

    /// Wake notifications re-evaluate a continuous-clock deadline after sleep.
    pub fn woke(&self) {
        self.work.wake.notify_one();
    }

    pub fn configure(&self, settings: Settings) {
        self.settings.send_replace(settings);
    }

    /// Fails when the admitted checkout outlives the wait; it then finishes on its own.
    /// Waits only while a repo's update runs: an idle worker ends on its own, and a quit never waits for it.
    pub fn shutdown(&self) -> Result<(), String> {
        let progress = self.work.progress();
        self.work.stop.store(true, Ordering::Release);
        self.work.wake.notify_one();
        let (progress, _) = self
            .work
            .progress
            .1
            .wait_timeout_while(progress, SHUTDOWN_WAIT, |progress| progress.updating)
            .unwrap_or_else(|e| e.into_inner());
        if progress.updating {
            let message = "repo-update shutdown wait expired after 30 seconds; admitted checkout will finish without interruption";
            self.work.log.write(Level::Warn, message);
            return Err(message.into());
        }
        let finished = progress.finished;
        drop(progress);
        if finished {
            if let Some(thread) = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = thread.join();
            }
        }
        Ok(())
    }
}

impl Drop for RepoUpdater {
    fn drop(&mut self) {
        if !self.work.stop.load(Ordering::Acquire) {
            let _ = self.shutdown();
        }
    }
}

async fn wait_deadline(next: Option<Duration>, now: Duration) {
    match next {
        Some(next) => {
            tokio::time::sleep(next.saturating_sub(now).min(Duration::from_secs(60))).await
        }
        None => std::future::pending().await,
    }
}

async fn run_worker(
    work: Arc<Work>,
    mut settings: watch::Receiver<Settings>,
) -> std::io::Result<()> {
    let changes = work.pause.subscribe();
    let mut schedule = Schedule::new(*settings.borrow_and_update(), work.clock.now()?);
    loop {
        let now = work.clock.now()?;
        if work.stop.load(Ordering::Acquire) {
            return Ok(());
        }
        if !work.pause.paused() {
            let requested = work.requested.swap(false, Ordering::AcqRel);
            if requested || schedule.due(now) {
                run_round(work.clone(), &changes, requested).await;
                schedule.settings = *settings.borrow_and_update();
                schedule.completed(work.clock.now()?);
                continue;
            }
        }
        let deadline = if work.pause.paused() {
            None
        } else {
            schedule.next
        };
        tokio::select! {
            _ = work.wake.notified() => {},
            _ = changes.next_batch(32) => {},
            changed = settings.changed() => {
                if changed.is_err() { return Ok(()); }
                schedule.configure(*settings.borrow_and_update(), work.clock.now()?);
            },
            _ = wait_deadline(deadline, now) => {},
        }
    }
}

fn profile_repos(path: &str) -> Result<Vec<PathBuf>, String> {
    let profile = std::fs::canonicalize(config::expand_tilde(path)?).map_err(|e| e.to_string())?;
    let metadata = config::read_json_file(&profile.join("config.json"))?;
    if metadata
        .get("name")
        .and_then(|name| name.as_str())
        .is_none()
    {
        return Err("profile config has no name".into());
    }
    let root = std::fs::canonicalize(profile.join("repos")).map_err(|e| e.to_string())?;
    if !root.starts_with(&profile) {
        return Err("repos directory escapes the profile".into());
    }
    let mut repos = Vec::new();
    for entry in std::fs::read_dir(&root).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let Ok(repo) = entry.path().canonicalize() else {
            continue;
        };
        if repo.parent() == Some(&root) && repo.join(".git").exists() {
            repos.push(repo);
        }
    }
    Ok(repos)
}

fn repos(config_path: &Path, log: &Log) -> Result<BTreeSet<PathBuf>, String> {
    let mut repos = BTreeSet::new();
    for path in profile::registered_paths(config_path)? {
        match profile_repos(&path) {
            Ok(paths) => repos.extend(paths),
            Err(error) => log.write(
                Level::Warn,
                &format!("repo-update skipped profile {path}: {error}"),
            ),
        }
    }
    Ok(repos)
}

/// The repos that are a profile's knowledge bases, which are fetched whatever their clone's checkout is, for the agents
/// that have worktrees of them.
fn knowledge_bases(config_path: &Path) -> BTreeSet<PathBuf> {
    // A profile that can't be read is logged by `repos`.
    profile::registered_paths(config_path)
        .unwrap_or_default()
        .iter()
        .filter_map(|path| config::expand_tilde(path).ok())
        .filter_map(|path| bases::list(Path::new(&path)).ok())
        .flatten()
        .filter_map(|base| match base.resolved {
            Resolved::Repo(path) => Some(path),
            Resolved::Folder | Resolved::Missing(_) => None,
        })
        .collect()
}

/// Waits out a global hold; false once the worker is to stop.
async fn released(work: &Work, changes: &Subscription<bool>) -> bool {
    while work.pause.paused() && !work.stop.load(Ordering::Acquire) {
        tokio::select! { _ = changes.next_batch(32) => {}, _ = work.wake.notified() => {} }
    }
    !work.stop.load(Ordering::Acquire)
}

/// Runs one repo's update on a thread of its own. A periodic one runs in the background; one the user waits for, since
/// they asked for this round or for the one that follows it, doesn't, even if they ask while it runs.
async fn run_update(
    work: &Arc<Work>,
    repo: &Path,
    always_fetch: bool,
    requested: bool,
) -> Result<repo_update::Outcome, String> {
    let background = !requested && !work.requested.load(Ordering::Acquire);
    let update = work.clone();
    let path = repo.to_owned();
    let (ended, mut outcome) = oneshot::channel();
    let thread = std::thread::Builder::new()
        .name("devora-repo-update".into())
        .spawn(move || {
            if background {
                if let Err(error) = SystemThreadPriority.background() {
                    update.log.write(Level::Warn, &error);
                }
            }
            let _ = ended.send((update.update)(&path, always_fetch, &update.stop));
        })
        .map_err(|e| e.to_string())?;
    let mut lift = None;
    loop {
        tokio::select! {
            outcome = &mut outcome => {
                return outcome.unwrap_or_else(|_| Err("the update panicked".into()));
            }
            _ = work.wake.notified(), if background && lift.is_none() => {
                if work.requested.load(Ordering::Acquire) {
                    lift = Some(Lift::new(&thread));
                }
            }
        }
    }
}

async fn run_round(work: Arc<Work>, changes: &Subscription<bool>, requested: bool) {
    let repos = match repos(&work.config_path, &work.log) {
        Ok(repos) => repos,
        Err(error) => {
            work.log.write(
                Level::Warn,
                &format!("repo-update enumeration failed: {error}"),
            );
            return;
        }
    };
    let bases = knowledge_bases(&work.config_path);
    let mut completed = 0;
    for repo in &repos {
        if !released(&work, changes).await || !work.admit() {
            break;
        }
        let outcome = run_update(&work, repo, bases.contains(repo), requested).await;
        work.release();
        let (level, detail) = match outcome {
            Ok(repo_update::Outcome::Updated(target)) => {
                (Level::Info, format!("updated to {target}"))
            }
            Ok(repo_update::Outcome::Fetched(reason)) => (
                Level::Info,
                format!("fetched, its checkout left as it is: {reason}"),
            ),
            Ok(repo_update::Outcome::Skipped(reason)) => {
                (Level::Info, format!("skipped: {reason}"))
            }
            Err(error) => (Level::Warn, format!("failed: {error}")),
        };
        work.log
            .write(level, &format!("repo-update {} {detail}", repo.display()));
        completed += 1;
    }
    work.log.write(
        Level::Info,
        &format!(
            "repo-update round completed {completed}/{} repos",
            repos.len()
        ),
    );
    if let Some(after_round) = &work.after_round {
        if released(&work, changes).await {
            after_round().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use devora_state::Command;
    use std::sync::mpsc;

    /// How long a test waits for the worker to do what it expects. Generous: a periodic update runs at background
    /// priority, which macOS starves while the normal-priority cores are busy, and a deadline costs time only when the
    /// test fails anyway.
    const WAIT: Duration = Duration::from_secs(60);

    #[test]
    fn clock_controls_launch_completion_wake_and_reconfiguration() {
        let now = Duration::from_secs(100);
        let on = Settings {
            enabled: true,
            interval_minutes: 60,
        };
        let mut schedule = Schedule::new(on, now);
        assert!(!schedule.due(now + Duration::from_secs(9)));
        assert!(schedule.due(now + LAUNCH_DELAY));
        let wake = now + Duration::from_secs(86_400);
        assert!(schedule.due(wake));
        schedule.completed(wake);
        assert_eq!(schedule.next, Some(wake + Duration::from_secs(3600)));
        assert!(!schedule.due(wake));
        schedule.configure(
            Settings {
                interval_minutes: 5,
                ..on
            },
            wake,
        );
        assert_eq!(schedule.next, Some(wake + Duration::from_secs(300)));
        schedule.configure(
            Settings {
                enabled: false,
                ..on
            },
            wake,
        );
        assert_eq!(schedule.next, None);
        schedule.configure(on, wake);
        assert_eq!(schedule.next, Some(wake + LAUNCH_DELAY));
    }

    fn fixture() -> (tempfile::TempDir, PathBuf, BTreeSet<PathBuf>) {
        let root = tempfile::tempdir().unwrap();
        let profiles = [root.path().join("A"), root.path().join("B")];
        let mut expected = BTreeSet::new();
        for profile in &profiles {
            std::fs::create_dir_all(profile.join("repos/clone/.git")).unwrap();
            std::fs::write(profile.join("config.json"), r#"{"name":"Work"}"#).unwrap();
            expected.insert(profile.join("repos/clone").canonicalize().unwrap());
        }
        let external = root.path().join("external");
        std::fs::create_dir_all(external.join(".git")).unwrap();
        std::os::unix::fs::symlink(&external, profiles[0].join("repos/escaped")).unwrap();
        std::os::unix::fs::symlink(
            profiles[0].join("repos/clone"),
            profiles[0].join("repos/alias"),
        )
        .unwrap();
        let config = root.path().join("config.json");
        std::fs::write(
            &config,
            serde_json::json!({"profiles": profiles}).to_string(),
        )
        .unwrap();
        (root, config, expected)
    }

    struct ObservedPause {
        state: Store,
        held: mpsc::Sender<()>,
    }
    impl PauseSource for ObservedPause {
        fn paused(&self) -> bool {
            let paused = self.state.global_paused();
            if paused {
                let _ = self.held.send(());
            }
            paused
        }
        fn subscribe(&self) -> Subscription<bool> {
            self.state.subscribe_global_pause()
        }
    }

    #[test]
    fn manual_rounds_coalesce_while_disabled_and_pause_at_the_next_repo() {
        let (root, config, expected) = fixture();
        let log = Log::open(&root.path().join("enumeration.log")).unwrap();
        assert_eq!(repos(&config, &log).unwrap(), expected);
        let (held, observed) = mpsc::channel();
        let pause = Arc::new(ObservedPause {
            state: Store::new(),
            held,
        });
        pause
            .state
            .dispatch(Command::SetGlobalPaused { paused: true })
            .unwrap();
        let (started, received) = mpsc::channel();
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let unblock = gate.clone();
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let update: Update = Arc::new(move |path, _, _| {
            started.send(path.to_owned()).unwrap();
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                let open = gate.0.lock().unwrap();
                drop(gate.1.wait_while(open, |open| !*open).unwrap());
            }
            Ok(repo_update::Outcome::Updated("test".into()))
        });
        let log = Arc::new(Log::open(&root.path().join("app.log")).unwrap());
        let worker = RepoUpdater::with_update(
            config,
            Settings {
                enabled: false,
                interval_minutes: 60,
            },
            pause.clone(),
            log,
            update,
            None,
            Arc::new(ContinuousClock),
        )
        .unwrap();
        worker.run_now();
        worker.run_now();
        observed.recv_timeout(WAIT).unwrap();
        assert!(received.try_recv().is_err());
        pause
            .state
            .dispatch(Command::SetGlobalPaused { paused: false })
            .unwrap();
        let first = received.recv_timeout(WAIT).unwrap();
        worker.run_now();
        worker.run_now();
        worker.run_now();
        while observed.try_recv().is_ok() {}
        pause
            .state
            .dispatch(Command::SetGlobalPaused { paused: true })
            .unwrap();
        *unblock.0.lock().unwrap() = true;
        unblock.1.notify_all();
        observed.recv_timeout(WAIT).unwrap();
        assert!(
            received.try_recv().is_err(),
            "the admitted repo finishes and the next stays held"
        );
        pause
            .state
            .dispatch(Command::SetGlobalPaused { paused: false })
            .unwrap();
        let second = received.recv_timeout(WAIT).unwrap();
        assert_ne!(first, second);
        assert_eq!(received.recv_timeout(WAIT).unwrap(), first);
        assert_eq!(received.recv_timeout(WAIT).unwrap(), second);
        worker.shutdown().unwrap();
        assert!(
            received.try_recv().is_err(),
            "overlapping requests produce one pending round"
        );
    }
    #[test]
    fn wake_rechecks_an_overdue_continuous_deadline_without_catch_up_rounds() {
        struct Clock {
            now: Mutex<Duration>,
            reads: mpsc::Sender<()>,
        }
        impl MonotonicClock for Clock {
            fn now(&self) -> std::io::Result<Duration> {
                let now = *self.now.lock().unwrap();
                let _ = self.reads.send(());
                Ok(now)
            }
        }
        let (root, config, expected) = fixture();
        let (read, observed) = mpsc::channel();
        let clock = Arc::new(Clock {
            now: Mutex::new(Duration::from_secs(100)),
            reads: read,
        });
        let (updated, received) = mpsc::channel();
        let update: Update = Arc::new(move |repo, _, _| {
            updated.send(repo.to_owned()).unwrap();
            Ok(repo_update::Outcome::Updated("test".into()))
        });
        let worker = RepoUpdater::with_update(
            config,
            Settings {
                enabled: true,
                interval_minutes: 60,
            },
            Arc::new(Store::new()),
            Arc::new(Log::open(&root.path().join("wake.log")).unwrap()),
            update,
            None,
            clock.clone(),
        )
        .unwrap();
        // The scheduler has read its initial deadline and entered the wait loop.
        observed.recv_timeout(WAIT).unwrap();
        observed.recv_timeout(WAIT).unwrap();
        *clock.now.lock().unwrap() = Duration::from_secs(86_500);
        worker.woke();
        let actual = [
            received.recv_timeout(WAIT).unwrap(),
            received.recv_timeout(WAIT).unwrap(),
        ]
        .into_iter()
        .collect();
        assert_eq!(expected, actual);
        worker.shutdown().unwrap();
        assert!(received.try_recv().is_err());
    }
    #[tokio::test(start_paused = true)]
    async fn overdue_continuous_deadline_runs_within_a_minute_without_wake_notification() {
        struct Clock {
            now: Mutex<Duration>,
            reads: std::sync::atomic::AtomicUsize,
        }
        impl MonotonicClock for Clock {
            fn now(&self) -> std::io::Result<Duration> {
                self.reads.fetch_add(1, Ordering::Release);
                Ok(*self.now.lock().unwrap())
            }
        }
        let (root, config, expected) = fixture();
        let clock = Arc::new(Clock {
            now: Mutex::new(Duration::from_secs(100)),
            reads: std::sync::atomic::AtomicUsize::new(0),
        });
        let (updated, mut received) = tokio::sync::mpsc::unbounded_channel();
        let work = Arc::new(Work {
            config_path: config,
            pause: Arc::new(Store::new()),
            log: Arc::new(Log::open(&root.path().join("deadline.log")).unwrap()),
            update: Arc::new(move |repo, _, _| {
                updated.send(repo.to_owned()).unwrap();
                Ok(repo_update::Outcome::Updated("test".into()))
            }),
            after_round: None,
            clock: clock.clone(),
            requested: AtomicBool::new(true),
            stop: AtomicBool::new(false),
            wake: Notify::new(),
            progress: Default::default(),
        });
        let (_settings, changes) = watch::channel(Settings {
            enabled: true,
            interval_minutes: 60,
        });
        let run = work.clone();
        let worker = tokio::spawn(async move { run_worker(run, changes).await });
        for repo in &expected {
            assert_eq!(received.recv().await.unwrap(), *repo);
        }
        // Completion establishes the hour-long deadline, then the next loop waits.
        while clock.reads.load(Ordering::Acquire) < 4 {
            tokio::task::yield_now().await;
        }
        *clock.now.lock().unwrap() = Duration::from_secs(7300);
        let waiting_since = tokio::time::Instant::now();
        tokio::time::advance(Duration::from_secs(60)).await;
        for repo in &expected {
            assert_eq!(received.recv().await.unwrap(), *repo);
        }
        assert!(waiting_since.elapsed() <= Duration::from_secs(60));
        work.stop.store(true, Ordering::Release);
        work.wake.notify_one();
        worker.await.unwrap().unwrap();
        assert!(received.try_recv().is_err());
    }

    /// A gate a test opens: what waits on it blocks until then.
    #[derive(Default)]
    struct Gate(Mutex<bool>, Condvar);
    impl Gate {
        fn wait(&self) {
            let open = self.0.lock().unwrap();
            drop(self.1.wait_while(open, |open| !*open).unwrap());
        }
        fn open(&self) {
            *self.0.lock().unwrap() = true;
            self.1.notify_all();
        }
    }

    #[test]
    fn shutdown_of_an_idle_worker_never_waits_for_its_thread() {
        // The worker's thread stops at its next clock read once `stuck` is set, as a thread a busy machine
        // doesn't schedule would: the shutdown returns at once anyway.
        struct Clock {
            stuck: AtomicBool,
            gate: Arc<Gate>,
            reads: mpsc::Sender<()>,
        }
        impl MonotonicClock for Clock {
            fn now(&self) -> std::io::Result<Duration> {
                if self.stuck.load(Ordering::Acquire) {
                    self.gate.wait();
                }
                let _ = self.reads.send(());
                Ok(Duration::from_secs(100))
            }
        }
        let (root, config, _) = fixture();
        let (read, observed) = mpsc::channel();
        let gate = Arc::new(Gate::default());
        let clock = Arc::new(Clock {
            stuck: AtomicBool::new(false),
            gate: gate.clone(),
            reads: read,
        });
        let worker = RepoUpdater::with_update(
            config,
            Settings {
                enabled: false,
                interval_minutes: 60,
            },
            Arc::new(Store::new()),
            Arc::new(Log::open(&root.path().join("idle.log")).unwrap()),
            Arc::new(|_, _, _| panic!("no round was asked for")),
            None,
            clock.clone(),
        )
        .unwrap();
        // The worker has read its clock and waits.
        observed.recv_timeout(WAIT).unwrap();
        observed.recv_timeout(WAIT).unwrap();
        clock.stuck.store(true, Ordering::Release);
        let started = std::time::Instant::now();
        worker.shutdown().unwrap();
        assert!(
            started.elapsed() < SHUTDOWN_WAIT / 2,
            "the shutdown waited for the idle worker"
        );
        gate.open();
    }

    #[test]
    fn shutdown_waits_for_the_update_under_way_and_admits_no_other() {
        let (root, config, _) = fixture();
        let gate = Arc::new(Gate::default());
        let release = gate.clone();
        let (started, running) = mpsc::channel();
        let update: Update = Arc::new(move |path, _, _| {
            started.send(path.to_owned()).unwrap();
            gate.wait();
            Ok(repo_update::Outcome::Updated("test".into()))
        });
        let worker = Arc::new(
            RepoUpdater::with_update(
                config,
                Settings {
                    enabled: false,
                    interval_minutes: 60,
                },
                Arc::new(Store::new()),
                Arc::new(Log::open(&root.path().join("busy.log")).unwrap()),
                update,
                None,
                Arc::new(ContinuousClock),
            )
            .unwrap(),
        );
        worker.run_now();
        running.recv_timeout(WAIT).unwrap();
        let (stopped, shut) = mpsc::channel();
        let stopping = worker.clone();
        std::thread::spawn(move || stopped.send(stopping.shutdown()).unwrap());
        // The shutdown has set the stop once the worker admits nothing more; it is still waiting for the update.
        while !worker.work.stop.load(Ordering::Acquire) {
            std::thread::yield_now();
        }
        assert!(
            shut.try_recv().is_err(),
            "the shutdown didn't wait for the update"
        );
        release.open();
        shut.recv_timeout(WAIT).unwrap().unwrap();
        assert!(
            running.try_recv().is_err(),
            "the fixture's second repo was admitted after the stop"
        );
    }

    /// The priority macOS schedules the calling thread at, lifts included: 4 at most in the background, about
    /// 31 normally.
    #[cfg(target_os = "macos")]
    fn scheduled_priority() -> i32 {
        unsafe {
            let mut info: libc::thread_extended_info = std::mem::zeroed();
            let mut count = (std::mem::size_of_val(&info) / 4) as libc::mach_msg_type_number_t;
            let port = libc::pthread_mach_thread_np(libc::pthread_self());
            let result = libc::thread_info(
                port,
                libc::THREAD_EXTENDED_INFO as _,
                (&raw mut info).cast(),
                &mut count,
            );
            assert_eq!(result, libc::KERN_SUCCESS);
            info.pth_curpri
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_update_runs_in_the_background_only_until_the_user_asks_for_a_round() {
        const BACKGROUND: i32 = 4;
        let (root, config, expected) = fixture();
        let (started, running) = mpsc::channel();
        let (lifted, seen) = mpsc::channel();
        let first = AtomicBool::new(true);
        let update: Update = Arc::new(move |_, _, _| {
            started.send(scheduled_priority()).unwrap();
            if first.swap(false, Ordering::AcqRel) {
                let deadline = std::time::Instant::now() + WAIT;
                while scheduled_priority() <= BACKGROUND && std::time::Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(5));
                }
                lifted.send(scheduled_priority()).unwrap();
            }
            Ok(repo_update::Outcome::Updated("test".into()))
        });
        // The launch delay passes between the worker's first two reads, so the periodic round is due at once.
        struct Clock(Mutex<Duration>);
        impl MonotonicClock for Clock {
            fn now(&self) -> std::io::Result<Duration> {
                let mut now = self.0.lock().unwrap();
                *now += LAUNCH_DELAY;
                Ok(*now)
            }
        }
        let worker = RepoUpdater::with_update(
            config,
            Settings {
                enabled: true,
                interval_minutes: 60,
            },
            Arc::new(Store::new()),
            Arc::new(Log::open(&root.path().join("priority.log")).unwrap()),
            update,
            None,
            Arc::new(Clock(Mutex::new(Duration::ZERO))),
        )
        .unwrap();
        assert!(running.recv_timeout(WAIT).unwrap() <= BACKGROUND);
        worker.run_now();
        assert!(
            seen.recv_timeout(WAIT * 2).unwrap() > BACKGROUND,
            "the periodic update under way kept the requested round waiting in the background"
        );
        // The rest of the periodic round, then the whole requested one.
        for _ in 0..expected.len() * 2 - 1 {
            assert!(running.recv_timeout(WAIT).unwrap() > BACKGROUND);
        }
        worker.shutdown().unwrap();
    }

    #[test]
    fn missing_and_unreadable_profiles_are_logged_without_losing_good_repos() {
        let (root, config, expected) = fixture();
        let missing = root.path().join("missing-profile");
        let bad = root.path().join("bad-repos");
        std::fs::create_dir(&bad).unwrap();
        std::fs::write(bad.join("config.json"), r#"{"name":"Bad"}"#).unwrap();
        std::fs::write(bad.join("repos"), "a file instead of a directory").unwrap();
        let mut value = config::read_json_file(&config).unwrap();
        value["profiles"]
            .as_array_mut()
            .unwrap()
            .insert(0, serde_json::json!(missing));
        value["profiles"]
            .as_array_mut()
            .unwrap()
            .insert(1, serde_json::json!(bad));
        std::fs::write(&config, value.to_string()).unwrap();
        let log_path = root.path().join("profiles.log");
        let log = Log::open(&log_path).unwrap();
        assert_eq!(repos(&config, &log).unwrap(), expected);
        let text = std::fs::read_to_string(log_path).unwrap();
        assert!(text.contains("skipped profile") && text.contains("missing-profile"));
        assert!(text.contains("bad-repos"));
    }

    // A knowledge base's clone is fetched whatever its checkout is, and the host's step runs once the whole round is over.
    #[test]
    fn a_round_marks_the_knowledge_bases_and_ends_with_the_hosts_step() {
        let (root, config, expected) = fixture();
        let base = expected.first().unwrap().clone();
        let profile = root.path().join("A");
        std::fs::write(
            profile.join("config.json"),
            serde_json::json!({"name":"Work", "agent":{"bases":[
                {"repo":"clone", "purpose":"Rules", "contribute":"Open a PR"}]}})
            .to_string(),
        )
        .unwrap();
        let (sent, received) = mpsc::channel();
        let updated = sent.clone();
        let update: Update = Arc::new(move |repo, always_fetch, _| {
            updated.send(Some((repo.to_owned(), always_fetch))).unwrap();
            Ok(repo_update::Outcome::Updated("test".into()))
        });
        let after_round: AfterRound = Arc::new(move || {
            let sent = sent.clone();
            Box::pin(async move { sent.send(None).unwrap() })
        });
        let worker = RepoUpdater::with_update(
            config,
            Settings {
                enabled: false,
                interval_minutes: 60,
            },
            Arc::new(Store::new()),
            Arc::new(Log::open(&root.path().join("app.log")).unwrap()),
            update,
            Some(after_round),
            Arc::new(ContinuousClock),
        )
        .unwrap();
        worker.run_now();
        for repo in expected {
            let is_base = repo == base;
            assert_eq!(received.recv_timeout(WAIT).unwrap(), Some((repo, is_base)));
        }
        assert_eq!(received.recv_timeout(WAIT).unwrap(), None);
        worker.shutdown().unwrap();
    }
}
