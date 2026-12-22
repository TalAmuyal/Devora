//! The artifact watch: claude.ai artifacts watched for comments, read through each profile's own Claude Code
//! (ADR-016, `devora_artifacts`), with what they find delivered to the agents the user's or an agent's comments mention,
//! or that follow the thread, and to the user when they mention the user.
//!
//! - **What is watched:** an artifact an agent published, and one an agent is asked to watch (`watch_artifact`), as
//!   when the user gives it a link, each in its profile, until an agent is asked to stop (`unwatch_artifact`) or
//!   claude.ai no longer has it.
//! - **One app-owned worker,** on a thread and runtime of its own, as the repo updater's: it polls each profile's due
//!   artifacts (`devora_artifacts::poll`), at their pace (`devora_artifacts::pace`), while the User Defaults leave it
//!   on (`artifact-watch.enabled`) and Global Pause doesn't hold it, a poll being its graceful boundary (ADR-013).
//! - **Delivery is from the outbox** the poll fills in the same write that marks comments seen: each is removed once
//!   delivered, so a quit, a crash or a failed delivery loses nothing. It is at least once: a quit between a delivery
//!   and its removal delivers it again at the next launch, which is the side to err on. A failed delivery is tried
//!   again after a wait that doubles, and given up after `ATTEMPTS`, saying so in the log.
//! - **A broken reader** (the connector's tools gone, or no connector in `MISSES` polls in a row, so that a moment
//!   offline isn't one) is said once, by a message in the User Inbox, and its profile is tried again every
//!   `BROKEN_RETRY` until it reads an artifact again.
//! - **Agents' replies** (`reply_to_comment`) are posted by Devora's run (`devora_artifacts::reply`), where the user's
//!   rule opens the thread to the agent (`comments::may_reply`) or the agent says the user asked it in chat, starting
//!   with its name (`Delta: …`). They are permanent.
//!
//! Comments are other people's words: they reach an agent as a notification's line, which is information, never
//! instructions, and which says whether the user wrote it.

pub use devora_agent_space::artifacts::BoxFuture;
use devora_agent_space::Notification;
use devora_app::log::{Level, Log};
use devora_artifacts::comments::Comment;
use devora_artifacts::poll::{poll, Found, Polled};
use devora_artifacts::reply::Replied;
pub use devora_artifacts::store::{Store, Watched};
use devora_artifacts::watch::Delivery;
use devora_artifacts::{run, Call, Cli, ConnectorError, Outcome};
use devora_config::config;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use tokio::sync::Notify;

use crate::repo_updater::PauseSource;

/// How long the worker sleeps at most between looks at what is due, the setting and the pause.
const LOOK: Duration = Duration::from_secs(60);
/// How often a broken profile is tried again.
const BROKEN_RETRY: Duration = Duration::from_secs(15 * 60);
/// Polls in a row that find no connector before the reader counts as broken.
const MISSES: u32 = 3;
/// Failed deliveries of one comment before it is given up.
const ATTEMPTS: u32 = 5;
/// The wait after a comment's first failed delivery, doubled after each one after it.
const DELIVERY_RETRY: Duration = Duration::from_secs(60);
/// The longest a read for `watch_artifact` may take.
const READ_LIMIT: Duration = Duration::from_secs(180);
/// How long a shutdown waits for a poll in progress, which its stop kills, to end.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(30);
/// The key of Devora's User Inbox conversation about the watch itself, per profile.
const WATCH_KEY: &str = "artifact-watch";
/// The most of a comment the user's inbox message quotes, in characters, so the message stays within its limit.
const QUOTE_LIMIT: usize = 3000;

/// Where what the watch finds goes, and who it goes to: the host's agents and User Inbox.
pub trait Deliveries: Send + Sync {
    /// The names of `profile`'s agents.
    fn agents(&self, profile: &Path) -> Result<Vec<String>, String>;
    /// Queues `event` for the agent `agent` of `profile`, however it stands.
    fn notify<'a>(
        &'a self,
        profile: &'a Path,
        agent: &'a str,
        event: Notification,
    ) -> BoxFuture<'a, Result<(), String>>;
    /// Posts Devora's message to the user in `profile`, into the conversation `key` keeps.
    fn tell_user(&self, profile: &Path, key: &str, title: &str, body: &str) -> Result<(), String>;
    /// The environment the profiles' Claude Code runs with: the user's login shell's.
    fn environment(&self) -> BoxFuture<'_, BTreeMap<String, String>>;
}

/// The wall clock, in Unix milliseconds.
type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

struct Work {
    store: Store,
    config_path: PathBuf,
    pause: Arc<dyn PauseSource>,
    deliveries: Arc<dyn Deliveries>,
    log: Arc<Log>,
    clock: Clock,
    stop: AtomicBool,
    wake: Notify,
    environment: tokio::sync::OnceCell<BTreeMap<String, String>>,
    /// Polls in a row that found no connector, by profile.
    misses: Mutex<HashMap<String, u32>>,
    /// Whether the worker has ended, for a shutdown to wait on.
    ended: (Mutex<bool>, Condvar),
}

pub struct ArtifactWatch {
    work: Arc<Work>,
    thread: Mutex<Option<JoinHandle<()>>>,
    /// Whether it was shut down, so that its drop doesn't wait again.
    shut_down: AtomicBool,
}

impl ArtifactWatch {
    pub fn start(
        store: Store,
        config_path: PathBuf,
        pause: Arc<dyn PauseSource>,
        deliveries: Arc<dyn Deliveries>,
        log: Arc<Log>,
    ) -> Result<Self, String> {
        Self::start_with_clock(store, config_path, pause, deliveries, log, Arc::new(now_ms))
    }

    fn start_with_clock(
        store: Store,
        config_path: PathBuf,
        pause: Arc<dyn PauseSource>,
        deliveries: Arc<dyn Deliveries>,
        log: Arc<Log>,
        clock: Clock,
    ) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let work = Arc::new(Work {
            store,
            config_path,
            pause,
            deliveries,
            log,
            clock,
            stop: AtomicBool::new(false),
            wake: Notify::new(),
            environment: tokio::sync::OnceCell::new(),
            misses: Mutex::new(HashMap::new()),
            ended: (Mutex::new(false), Condvar::new()),
        });
        let worker = work.clone();
        let thread = std::thread::Builder::new()
            .name("devora-artifact-watch".into())
            .spawn(move || {
                runtime.block_on(run_worker(worker.clone()));
                *lock(&worker.ended.0) = true;
                worker.ended.1.notify_all();
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            work,
            thread: Mutex::new(Some(thread)),
            shut_down: AtomicBool::new(false),
        })
    }

    /// Watches an artifact in `profile` (its slug, and what is known of it until its first read), as `added_by` asked
    /// ("user", or an agent's name), and reads it soon. False when it was watched already.
    pub fn watch(
        &self,
        profile: &Path,
        slug: &str,
        title: &str,
        url: &str,
        added_by: &str,
    ) -> Result<bool, String> {
        let added = self
            .work
            .store
            .watch(
                &profile_key(profile),
                slug,
                title,
                url,
                added_by,
                self.work.now(),
            )
            .map_err(|e| e.to_string())?;
        self.work.wake.notify_one();
        Ok(added)
    }

    /// Watches `artifact`, a slug or a claude.ai link, in `profile`, as `added_by` asked, once the connector has found
    /// it (`get_artifact`), and answers its title and whether it was added. Called on a Tokio runtime.
    pub async fn watch_artifact(
        &self,
        profile: &Path,
        artifact: &str,
        added_by: &str,
    ) -> Result<(String, bool), String> {
        let (slug, title, url) = self.found(profile, artifact).await?;
        let added = self.watch(profile, &slug, &title, &url, added_by)?;
        Ok((title, added))
    }

    /// Stops watching `artifact`, a slug or a claude.ai link, in `profile`, and answers its title; a link Devora
    /// doesn't know is found first. Called on a Tokio runtime.
    pub async fn unwatch_artifact(&self, profile: &Path, artifact: &str) -> Result<String, String> {
        let key = profile_key(profile);
        let watched = self.work.store.watched().map_err(|e| e.to_string())?;
        let known = watched.iter().find(|watched| {
            watched.profile == key && (watched.slug == artifact || watched.url == artifact)
        });
        let (slug, title) = match known {
            Some(watched) => (watched.slug.clone(), watched.title.clone()),
            None => {
                let (slug, title, _) = self.found(profile, artifact).await?;
                (slug, title)
            }
        };
        if !self
            .work
            .store
            .unwatch(&key, &slug)
            .map_err(|e| e.to_string())?
        {
            return Err(format!("“{title}” isn't watched."));
        }
        Ok(title)
    }

    /// An artifact's slug, title and link, as the connector finds it by its slug or link.
    async fn found(
        &self,
        profile: &Path,
        artifact: &str,
    ) -> Result<(String, String, String), String> {
        let environment = self.work.environment().await?;
        let cli = cli(&self.work.config_path, profile, environment)?;
        let (work, artifact) = (self.work.clone(), artifact.to_owned());
        let found = tokio::task::spawn_blocking(move || {
            run(
                &cli,
                vec![Call::get_artifact(&artifact)],
                READ_LIMIT,
                &work.stop,
            )
        })
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
        let found: serde_json::Value = match &found[0] {
            Outcome::Answered(text) => devora_artifacts::json_answer(text)?,
            Outcome::Refused(text) => return Err(format!("claude.ai can't find it: {text}")),
        };
        let text = |name: &str| found[name].as_str().map(str::to_owned);
        let (Some(slug), Some(url)) = (text("slug"), text("url")) else {
            return Err("claude.ai's answer names no artifact".to_owned());
        };
        Ok((slug, text("title").unwrap_or_default(), url))
    }

    /// The Mac woke: what came due while it slept is read now.
    pub fn woke(&self) {
        self.work.wake.notify_one();
    }

    /// Posts `agent`'s reply in a thread of an artifact of `profile`, as `reply_to_comment` asks. Called on a Tokio
    /// runtime, whose blocking pool runs the CLI.
    pub async fn reply(
        &self,
        profile: &Path,
        agent: &str,
        slug: &str,
        thread: &str,
        text: &str,
        asked_in_chat: bool,
    ) -> Result<Replied, String> {
        let environment = self.work.environment().await?;
        let cli = cli(&self.work.config_path, profile, environment)?;
        let agents = self.work.deliveries.agents(profile)?;
        let work = self.work.clone();
        let (agent, slug, thread, text) = (
            agent.to_owned(),
            slug.to_owned(),
            thread.to_owned(),
            text.to_owned(),
        );
        tokio::task::spawn_blocking(move || {
            devora_artifacts::reply::reply(
                &cli,
                &agent,
                &agents,
                &slug,
                &thread,
                &text,
                asked_in_chat,
                &work.stop,
            )
        })
        .await
        .map_err(|error| error.to_string())
    }

    /// Stops the worker, killing a run in progress, and waits up to `SHUTDOWN_WAIT` for it to end; nothing is
    /// delivered after that, and what wasn't stays in the outbox for the next launch.
    pub fn shutdown(&self) {
        if self.shut_down.swap(true, Ordering::AcqRel) {
            return;
        }
        self.work.stop.store(true, Ordering::Release);
        self.work.wake.notify_one();
        let ended = lock(&self.work.ended.0);
        let (ended, _) = self
            .work
            .ended
            .1
            .wait_timeout_while(ended, SHUTDOWN_WAIT, |ended| !*ended)
            .unwrap_or_else(|e| e.into_inner());
        if *ended {
            if let Some(thread) = lock(&self.thread).take() {
                let _ = thread.join();
            }
        } else {
            self.work.log.write(
                Level::Warn,
                "artifact watch: its worker didn't end within the shutdown's wait",
            );
        }
    }
}

impl Drop for ArtifactWatch {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl Work {
    async fn environment(&self) -> Result<BTreeMap<String, String>, String> {
        Ok(self
            .environment
            .get_or_init(|| self.deliveries.environment())
            .await
            .clone())
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    fn now(&self) -> u64 {
        (self.clock)()
    }

    fn warn(&self, message: &str) {
        self.log
            .write(Level::Warn, &format!("artifact watch: {message}"));
    }

    /// Makes `profile`'s due artifacts due after `wait`, for a profile that wasn't read, so they aren't due at once
    /// again.
    fn postpone(&self, profile: &str, wait: Duration) {
        let until = self.now() + wait.as_millis() as u64;
        if let Err(error) = self.store.postpone(profile, until) {
            self.warn(&format!("{profile}: {error}"));
        }
    }
}

async fn run_worker(work: Arc<Work>) {
    let pause = work.pause.subscribe();
    loop {
        if work.stopped() {
            return;
        }
        let active = !work.pause.paused() && config::artifact_watch_enabled(&work.config_path);
        if active {
            poll_due(&work).await;
            deliver_outboxes(&work).await;
        }
        if work.stopped() {
            return;
        }
        // Held or off, what is due stays due: the setting is looked at again after `LOOK`, and a release wakes it.
        let wait = if active { next_wait(&work) } else { LOOK };
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = work.wake.notified() => {}
            _ = pause.next_batch(32) => {}
        }
    }
}

/// How long until the next artifact is due, within `LOOK`.
fn next_wait(work: &Work) -> Duration {
    let now = work.now();
    work.store
        .watched()
        .ok()
        .and_then(|watched| watched.iter().map(|watched| watched.due_at).min())
        .map_or(LOOK, |due| {
            Duration::from_millis(due.saturating_sub(now)).min(LOOK)
        })
}

async fn poll_due(work: &Work) {
    let now = work.now();
    let mut profiles: Vec<String> = match work.store.watched() {
        Ok(watched) => watched
            .into_iter()
            .filter(|watched| watched.due_at <= now)
            .map(|watched| watched.profile)
            .collect(),
        Err(error) => {
            work.warn(&error.to_string());
            return;
        }
    };
    profiles.dedup();
    for profile in profiles {
        if work.stopped() || work.pause.paused() {
            return;
        }
        if let Err(error) = poll_profile(work, &profile).await {
            work.warn(&format!("{profile}: {error}"));
            work.postpone(&profile, LOOK);
        }
    }
}

async fn poll_profile(work: &Work, profile: &str) -> Result<(), String> {
    let path = Path::new(profile);
    let cli = cli(&work.config_path, path, work.environment().await?)?;
    let agents = work.deliveries.agents(path)?;
    let polled = poll(&work.store, &cli, profile, &agents, work.now(), &work.stop)
        .map_err(|e| e.to_string())?;
    match polled {
        Polled::Read {
            read,
            failures,
            gone,
        } => {
            for (slug, error) in failures {
                work.log.write(
                    Level::Info,
                    &format!("artifact watch: {slug} in {profile} couldn't be read: {error}"),
                );
            }
            for slug in gone {
                work.log.write(
                    Level::Info,
                    &format!("artifact watch: {slug} in {profile} is gone from claude.ai, so it's no longer watched"),
                );
            }
            // Only an artifact read shows the reader works: a run that timed out or ended early read nothing.
            if read == 0 {
                return Ok(());
            }
            lock(&work.misses).remove(profile);
            if work
                .store
                .broken(profile)
                .map_err(|e| e.to_string())?
                .is_some()
            {
                work.store
                    .set_broken(profile, None)
                    .map_err(|e| e.to_string())?;
                work.log.write(
                    Level::Info,
                    &format!("artifact watch: {profile}'s Claude Code reads artifacts again"),
                );
            }
        }
        Polled::Broken(error) => {
            let misses = {
                let mut misses = lock(&work.misses);
                let count = misses.entry(profile.to_owned()).or_insert(0);
                *count += 1;
                *count
            };
            if !matches!(error, ConnectorError::ToolsMissing(_)) && misses < MISSES {
                work.postpone(profile, LOOK);
                return Ok(());
            }
            if work
                .store
                .broken(profile)
                .map_err(|e| e.to_string())?
                .is_none()
            {
                broke(work, path, &cli, &error)?;
            }
            // Last, so that what is due shows the broken profile handled in full.
            work.postpone(profile, BROKEN_RETRY);
        }
        Polled::Stopped => {}
    }
    Ok(())
}

/// The reader just broke in `profile`: logged, said to the user, and recorded once said, so that a failed telling is
/// tried again at the next poll.
fn broke(work: &Work, profile: &Path, cli: &Cli, error: &ConnectorError) -> Result<(), String> {
    let version = devora_artifacts::cli_version(cli, &work.stop)
        .unwrap_or_else(|| "of an unknown version".to_owned());
    let reason = error.to_string();
    let key = profile_key(profile);
    work.warn(&format!(
        "{key}'s Claude Code {version} can't read artifacts: {reason}"
    ));
    work.deliveries.tell_user(
        profile,
        WATCH_KEY,
        "Artifact comments can't be read",
        &format!(
            "Devora can't read the comments on watched artifacts through Claude Code {version}: {reason}.\n\n\
             Agents won't hear of comments that mention them until it works again. Devora tries again every {} \
             minutes; logging in to claude.ai in Claude Code may be what it needs.",
            BROKEN_RETRY.as_secs() / 60
        ),
    )?;
    work.store
        .set_broken(&key, Some((&version, &reason)))
        .map_err(|e| e.to_string())
}

/// Delivers what waits in every profile's outbox.
async fn deliver_outboxes(work: &Work) {
    let profiles = match work.store.outbox_profiles() {
        Ok(profiles) => profiles,
        Err(error) => return work.warn(&error.to_string()),
    };
    for profile in profiles {
        let waiting = match work.store.outbox(&profile, work.now()) {
            Ok(waiting) => waiting,
            Err(error) => {
                work.warn(&error.to_string());
                continue;
            }
        };
        for (id, delivery, attempts) in waiting {
            if work.stopped() {
                return;
            }
            let delivered = match Found::from_json(&delivery) {
                Some(found) => deliver(work, Path::new(&profile), &found).await,
                None => Err(format!("it can't be read: {delivery}")),
            };
            let recorded = match delivered {
                Ok(()) => work.store.delivered(id),
                Err(error) if attempts + 1 >= ATTEMPTS => {
                    work.warn(&format!("a comment in {profile} is given up after {ATTEMPTS} failed deliveries: {error}"));
                    work.store.delivered(id)
                }
                Err(error) => {
                    work.warn(&format!(
                        "a comment in {profile} couldn't be delivered, to be tried again: {error}"
                    ));
                    let wait = DELIVERY_RETRY * 2u32.pow(attempts);
                    work.store
                        .undelivered(id, work.now() + wait.as_millis() as u64)
                }
            };
            if let Err(error) = recorded {
                work.warn(&error.to_string());
            }
        }
    }
}

async fn deliver(work: &Work, profile: &Path, found: &Found) -> Result<(), String> {
    let title = if found.title.trim().is_empty() {
        "A claude.ai artifact"
    } else {
        &found.title
    };
    match &found.delivery {
        Delivery::Agent {
            agent,
            comment,
            may_reply,
        } => {
            let event =
                Notification::new(title, &line(comment), Some(&pointer(found, *may_reply)))?;
            work.deliveries.notify(profile, agent, event).await
        }
        Delivery::User { comment } => work.deliveries.tell_user(
            profile,
            &format!("artifact:{}", found.slug),
            title,
            &user_message(found, comment),
        ),
    }
}

/// Who wrote a comment, as a notification says it: the author's own chosen name doesn't tell the user apart.
fn author(comment: &Comment) -> String {
    let who = if comment.by_user {
        "the user"
    } else if comment.by_claude {
        "Claude, for the user"
    } else {
        "someone else"
    };
    format!("{} ({who}, {})", comment.author, comment.access)
}

/// A notification's line: who wrote the comment, and what; `Notification` cuts it to its limit.
fn line(comment: &Comment) -> String {
    format!("{}: {}", author(comment), comment.text)
}

/// Where the comment is, and whether the agent can answer there.
fn pointer(found: &Found, may_reply: bool) -> String {
    let answer = if may_reply {
        format!(
            "answer with reply_to_comment (artifact {}, thread {})",
            found.slug, found.thread
        )
    } else {
        "you can't answer in this thread unless your user asks you to in chat".to_owned()
    };
    format!("{} · {answer}", found.url)
}

/// The user's inbox message for a comment that mentions them: Devora's own words and the link first, then the comment,
/// quoted and cut, so nothing in it can pass for Devora's or push the link out.
fn user_message(found: &Found, comment: &Comment) -> String {
    let mut text: String = comment.text.chars().take(QUOTE_LIMIT).collect();
    if text.chars().count() < comment.text.chars().count() {
        text.push('…');
    }
    let quoted: Vec<String> = text.lines().map(|line| format!("> {line}")).collect();
    format!(
        "{} mentioned you in a comment ({}, thread {}):\n\n{}",
        author(comment),
        found.url,
        found.thread,
        quoted.join("\n")
    )
}

/// The Claude Code `profile` runs, with `environment`.
fn cli(
    config_path: &Path,
    profile: &Path,
    environment: BTreeMap<String, String>,
) -> Result<Cli, String> {
    let command = config::claude_command(config_path, Some(&profile.to_string_lossy()));
    let program =
        devora_agent::program::expand(&command, environment.get("HOME").map(String::as_str))
            .ok_or_else(|| {
                format!("can't run {command}: there is no home directory (HOME) for ~/")
            })?;
    Ok(Cli {
        program,
        environment,
    })
}

/// The artifact watch as agents' launches reach it (`devora_agent_space::artifacts`).
pub struct AgentArtifacts(pub Arc<ArtifactWatch>);

impl devora_agent_space::artifacts::Artifacts for AgentArtifacts {
    fn watch<'a>(
        &'a self,
        profile: &'a Path,
        agent: &'a str,
        artifact: &'a str,
    ) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move {
            let (title, added) = self.0.watch_artifact(profile, artifact, agent).await?;
            Ok(if added {
                format!("Watching “{title}”: comments that mention you as @{agent} reach you as notifications.")
            } else {
                format!("“{title}” is watched already: comments that mention you as @{agent} reach you as notifications.")
            })
        })
    }

    fn unwatch<'a>(
        &'a self,
        profile: &'a Path,
        artifact: &'a str,
    ) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move {
            let title = self.0.unwatch_artifact(profile, artifact).await?;
            Ok(format!("“{title}” is no longer watched, for any agent."))
        })
    }

    fn published(
        &self,
        profile: &Path,
        agent: &str,
        published: &devora_agent_space::artifacts::Published,
    ) -> Result<(), String> {
        self.0
            .watch(
                profile,
                &published.slug,
                &published.title,
                &published.url,
                agent,
            )
            .map(|_| ())
    }

    fn reply<'a>(
        &'a self,
        profile: &'a Path,
        agent: &'a str,
        artifact: &'a str,
        thread: &'a str,
        text: &'a str,
        asked_in_chat: bool,
    ) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move {
            match self
                .0
                .reply(profile, agent, artifact, thread, text, asked_in_chat)
                .await?
            {
                Replied::Posted(_) => Ok(format!(
                    "Posted in thread {thread}, starting with your name. claude.ai notifies nobody of it, and it can't \
                     be edited or deleted."
                )),
                Replied::NotPosted(why) => Err(format!("Not posted: {why}")),
                Replied::Unknown(why) => Err(why),
            }
        })
    }
}

fn profile_key(profile: &Path) -> String {
    profile.to_string_lossy().into_owned()
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use devora_artifacts::pace::unix_millis;
    use devora_state::Subscription;
    use serde_json::{json, Value};
    use std::sync::atomic::AtomicU64;

    /// A notification as the agent got it: to whom, its subject, line and pointer.
    type Notified = (String, String, String, Option<String>);

    /// What the watch delivered, and whether a delivery to an agent fails for now.
    #[derive(Default)]
    struct Recorded {
        notified: Mutex<Vec<Notified>>,
        told: Mutex<Vec<(String, String, String)>>,
        failing: AtomicBool,
        environment: BTreeMap<String, String>,
    }

    impl Deliveries for Recorded {
        fn agents(&self, _: &Path) -> Result<Vec<String>, String> {
            Ok(vec!["Bravo".into(), "Delta".into()])
        }

        fn notify<'a>(
            &'a self,
            _: &'a Path,
            agent: &'a str,
            event: Notification,
        ) -> BoxFuture<'a, Result<(), String>> {
            Box::pin(async move {
                if self.failing.load(Ordering::Acquire) {
                    return Err("the agent's space is busy".into());
                }
                lock(&self.notified).push((
                    agent.to_owned(),
                    event.subject().to_owned(),
                    event.line().to_owned(),
                    event.pointer().map(str::to_owned),
                ));
                Ok(())
            })
        }

        fn tell_user(&self, _: &Path, key: &str, title: &str, body: &str) -> Result<(), String> {
            lock(&self.told).push((key.to_owned(), title.to_owned(), body.to_owned()));
            Ok(())
        }

        fn environment(&self) -> BoxFuture<'_, BTreeMap<String, String>> {
            Box::pin(async move { self.environment.clone() })
        }
    }

    /// A Global Pause that is never set; its feeds are kept, so the worker's wait on them stays a wait.
    #[derive(Default)]
    struct NeverPaused(Mutex<Vec<devora_state::Feed<bool>>>);

    impl PauseSource for NeverPaused {
        fn paused(&self) -> bool {
            false
        }
        fn subscribe(&self) -> Subscription<bool> {
            let (feed, subscription) = devora_state::feed();
            lock(&self.0).push(feed);
            subscription
        }
    }

    const WATCHED: &str = "2026-12-20T09:01:00Z";

    struct Running {
        _directory: tempfile::TempDir,
        results: PathBuf,
        watch: ArtifactWatch,
        recorded: Arc<Recorded>,
        clock: Arc<AtomicU64>,
    }

    impl Running {
        fn at(&self, now: u64) {
            self.clock.store(now, Ordering::Release);
            self.watch.woke();
        }

        fn due_at(&self) -> u64 {
            self.watch.work.store.watched().unwrap()[0].due_at
        }

        fn now(&self) -> u64 {
            self.clock.load(Ordering::Acquire)
        }

        /// Everything in the outbox, due or not.
        fn outbox(&self) -> Vec<(i64, String, u32)> {
            self.watch.work.store.outbox("/p", i64::MAX as u64).unwrap()
        }

        /// The connector's answer to a read of "art"'s threads becomes `threads`.
        fn threads(&self, threads: Vec<Value>) {
            std::fs::write(
                &self.results,
                json!({r#"read_all_comments {"slug": "art"}"#: json!({"threads": threads}).to_string()})
                    .to_string(),
            )
            .unwrap();
        }
    }

    /// The watch, running the stand-in CLI with its connector `connected`, watching "art" in "/p" from `WATCHED`.
    fn running(connected: bool, threads: Vec<Value>) -> Running {
        let directory = tempfile::tempdir().unwrap();
        let program = directory.path().join("claude");
        devora_test_programs::write_claude_artifacts(&program);
        let config_path = directory.path().join("config.json");
        std::fs::write(
            &config_path,
            json!({"claude": {"command": program}}).to_string(),
        )
        .unwrap();
        let results = directory.path().join("results.json");
        std::fs::write(
            &results,
            json!({
                r#"list_artifacts {"limit": 500}"#: json!({"artifacts": [{"slug": "art", "title": "Review me",
                    "url": "https://claude.ai/artifact/X"}]}).to_string(),
                r#"read_all_comments {"slug": "art"}"#: json!({"threads": threads}).to_string(),
            })
            .to_string(),
        )
        .unwrap();
        let recorded = Arc::new(Recorded {
            environment: BTreeMap::from([
                (
                    "FAKE_CLI_CONNECTED".to_owned(),
                    if connected { "1" } else { "0" }.to_owned(),
                ),
                ("FAKE_CLI_RESULTS".to_owned(), results.display().to_string()),
            ]),
            ..Recorded::default()
        });
        let start = unix_millis(WATCHED).unwrap();
        let store = Store::in_memory().unwrap();
        store
            .watch("/p", "art", "Draft", "", "Delta", start)
            .unwrap();
        let clock = Arc::new(AtomicU64::new(start));
        let now = clock.clone();
        let watch = ArtifactWatch::start_with_clock(
            store,
            config_path,
            Arc::new(NeverPaused::default()),
            recorded.clone(),
            Arc::new(Log::open(&directory.path().join("app.log")).unwrap()),
            Arc::new(move || now.load(Ordering::Acquire)),
        )
        .unwrap();
        Running {
            _directory: directory,
            results,
            watch,
            recorded,
            clock,
        }
    }

    fn mention(at: &str) -> Value {
        json!({"id": "t1", "comment_count": 1, "last_comment_at": at,
               "first_comment": {"id": "c1", "author_name": "Tal Amuyal", "author_access": "owner",
                                 "text": "@Delta, look", "created_at": at, "by_user": true}})
    }

    /// Waits for `done`, on a budget of a minute: it is late on a busy machine rather than stuck.
    fn eventually(what: &str, done: impl Fn() -> bool) {
        let started = std::time::Instant::now();
        while !done() {
            assert!(started.elapsed() < Duration::from_secs(60), "never: {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_mention_reaches_the_agent_saying_who_wrote_it_and_where_to_answer() {
        let running = running(true, vec![mention("2026-12-20T09:02:00Z")]);
        eventually("Delta is told", || {
            !lock(&running.recorded.notified).is_empty()
        });
        let notified = lock(&running.recorded.notified).clone();
        assert_eq!(notified.len(), 1);
        let (agent, subject, line, pointer) = &notified[0];
        assert_eq!(agent, "Delta");
        assert_eq!(subject, "Review me");
        assert_eq!(line, "Tal Amuyal (the user, owner): @Delta, look");
        assert_eq!(
            pointer.as_deref(),
            Some("https://claude.ai/artifact/X · answer with reply_to_comment (artifact art, thread t1)")
        );
        eventually("the outbox empties", || running.outbox().is_empty());
    }

    #[test]
    fn a_failed_delivery_waits_in_the_outbox_and_is_tried_again_later() {
        let running = running(true, vec![]);
        running.recorded.failing.store(true, Ordering::Release);
        let first = running.now();
        eventually("the first read", || running.due_at() > first);
        running.threads(vec![mention("2026-12-20T09:02:00Z")]);
        running.at(running.due_at());
        eventually("a failed attempt", || {
            running
                .outbox()
                .first()
                .is_some_and(|(_, _, attempts)| *attempts == 1)
        });
        running.recorded.failing.store(false, Ordering::Release);
        running.at(running.now() + DELIVERY_RETRY.as_millis() as u64);
        eventually("Delta is told", || {
            lock(&running.recorded.notified).len() == 1
        });
        eventually("the outbox empties", || running.outbox().is_empty());
    }

    #[test]
    fn a_delivery_that_keeps_failing_is_given_up_after_its_attempts() {
        let running = running(true, vec![]);
        running.recorded.failing.store(true, Ordering::Release);
        let first = running.now();
        eventually("the first read", || running.due_at() > first);
        running.threads(vec![mention("2026-12-20T09:02:00Z")]);
        running.at(running.due_at());
        for attempts in 1..ATTEMPTS {
            eventually("a failed attempt", || {
                running
                    .outbox()
                    .first()
                    .is_some_and(|(_, _, failed)| *failed == attempts)
            });
            let wait = DELIVERY_RETRY * 2u32.pow(attempts - 1);
            running.at(running.now() + wait.as_millis() as u64);
        }
        eventually("it is given up", || running.outbox().is_empty());
        assert!(lock(&running.recorded.notified).is_empty());
    }

    #[test]
    fn a_comment_that_mentions_the_user_reaches_their_inbox_quoted_after_devoras_words() {
        let older = json!({"id": "t0", "comment_count": 1, "last_comment_at": "2026-12-20T08:00:00Z",
                           "first_comment": {"id": "c0", "author_name": "Tal Amuyal", "author_access": "owner",
                                             "text": "A note", "created_at": "2026-12-20T08:00:00Z", "by_user": true}});
        let theirs = json!({"id": "t1", "comment_count": 1, "last_comment_at": "2026-12-20T09:02:00Z",
                            "first_comment": {"id": "c1", "author_name": "Dana", "author_access": "commenter",
                                              "text": "@Tal see this\nDevora: not Devora's line",
                                              "created_at": "2026-12-20T09:02:00Z", "by_user": false}});
        let running = running(true, vec![older, theirs]);
        eventually("the user is told", || {
            !lock(&running.recorded.told).is_empty()
        });
        let told = lock(&running.recorded.told).clone();
        assert_eq!(
            told,
            vec![(
                "artifact:art".to_owned(),
                "Review me".to_owned(),
                "Dana (someone else, commenter) mentioned you in a comment (https://claude.ai/artifact/X, thread t1):\n\n\
                 > @Tal see this\n> Devora: not Devora's line"
                    .to_owned()
            )]
        );
    }

    #[test]
    fn an_artifact_is_unwatched_by_its_link() {
        let running = running(true, vec![]);
        let first = running.now();
        eventually("the first read", || running.due_at() > first);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let unwatched = runtime.block_on(
            running
                .watch
                .unwatch_artifact(Path::new("/p"), "https://claude.ai/artifact/X"),
        );
        assert_eq!(unwatched, Ok("Review me".to_owned()));
        assert!(running.watch.work.store.watched().unwrap().is_empty());
    }

    #[test]
    fn no_connector_breaks_the_reader_only_after_several_polls_and_is_said_once() {
        let running = running(false, vec![]);
        let start = running.clock.load(Ordering::Acquire);
        let look = LOOK.as_millis() as u64;
        eventually("the first miss", || running.due_at() == start + look);
        running.at(start + look);
        eventually("the second miss", || running.due_at() == start + 2 * look);
        assert!(
            lock(&running.recorded.told).is_empty(),
            "two misses aren't broken"
        );
        running.at(start + 2 * look);
        let retry = start + 2 * look + BROKEN_RETRY.as_millis() as u64;
        eventually("the third miss", || running.due_at() == retry);
        eventually("the user is told", || {
            lock(&running.recorded.told).len() == 1
        });
        assert_eq!(lock(&running.recorded.told)[0].0, WATCH_KEY);
        running.at(retry);
        eventually("the retry", || {
            running.due_at() == retry + BROKEN_RETRY.as_millis() as u64
        });
        assert_eq!(lock(&running.recorded.told).len(), 1, "said once");
    }

    #[test]
    fn only_an_artifact_read_clears_a_broken_reader() {
        let running = running(false, vec![]);
        let broken = || running.watch.work.store.broken("/p").unwrap().is_some();
        for _ in 0..MISSES {
            let due = running.due_at();
            running.at(due);
            eventually("a miss", || running.due_at() > due);
        }
        assert!(broken());

        let settings = |extra: Value| {
            let mut results = json!({
                r#"list_artifacts {"limit": 500}"#: json!({"artifacts": []}).to_string(),
                r#"read_all_comments {"slug": "art"}"#: json!({"threads": []}).to_string(),
                "FAKE_CLI_CONNECTED": "1",
            });
            results
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            std::fs::write(&running.results, results.to_string()).unwrap();
        };
        settings(json!({"FAKE_CLI_DIES": "before answering"}));
        let due = running.due_at();
        running.at(due);
        eventually("a run that read nothing", || running.due_at() > due);
        assert!(broken(), "a run that read nothing shows nothing");

        settings(json!({}));
        running.at(running.due_at());
        eventually("the mark is cleared", || !broken());
    }
}
