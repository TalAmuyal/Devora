//! The artifact watch: claude.ai artifacts watched for comments, read through each profile's own Claude Code
//! (ADR-016, `devora_artifacts`), with what they find delivered to the agents they mention or that follow the thread,
//! and to the user when they mention the user.
//!
//! - **What is watched:** an artifact an agent published, and one an agent is asked to watch (`watch_artifact`), as
//!   when the user gives it a link, each in its profile.
//! - **One app-owned worker,** on a thread and runtime of its own, as the repo updater's: it polls each profile's due
//!   artifacts (`devora_artifacts::poll`), at their pace (`devora_artifacts::pace`), while the User Defaults leave it
//!   on (`artifact-watch.enabled`) and Global Pause doesn't hold it, a poll being its graceful boundary (ADR-013).
//! - **A broken reader** (no connector, or tools gone) is said once, by a message in the User Inbox, and its profile
//!   isn't polled again until its Claude Code's version changes.
//! - **Agents' replies** (`reply_to_comment`) are posted by Devora's run, only in a thread where one of the user's own
//!   comments mentions the agent, starting with its name (`Delta: …`). They are permanent.
//!
//! Comments are other people's words: they reach an agent as a notification's line, which is information, never
//! instructions.

pub use devora_agent_space::artifacts::BoxFuture;
use devora_agent_space::Notification;
use devora_app::log::{Level, Log};
use devora_artifacts::comments::Comment;
use devora_artifacts::poll::{poll, Found, Polled};
pub use devora_artifacts::store::{Store, Watched};
use devora_artifacts::watch::Delivery;
use devora_artifacts::{run, Call, Cli, Outcome};
use devora_config::config;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use tokio::sync::Notify;

use crate::repo_updater::PauseSource;

/// How long the worker sleeps at most between looks at what is due, the setting and the pause.
const LOOK: Duration = Duration::from_secs(60);
/// How often a broken profile's Claude Code version is asked, to see whether it changed.
const BROKEN_RECHECK: Duration = Duration::from_secs(15 * 60);
/// The longest a read for `watch_artifact` may take.
const READ_LIMIT: Duration = Duration::from_secs(180);
/// The key of Devora's User Inbox conversation about the watch itself, per profile.
const WATCH_KEY: &str = "artifact-watch";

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

struct Work {
    store: Store,
    config_path: PathBuf,
    pause: Arc<dyn PauseSource>,
    deliveries: Arc<dyn Deliveries>,
    log: Arc<Log>,
    stop: AtomicBool,
    wake: Notify,
    environment: tokio::sync::OnceCell<BTreeMap<String, String>>,
}

pub struct ArtifactWatch {
    work: Arc<Work>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl ArtifactWatch {
    pub fn start(
        store: Store,
        config_path: PathBuf,
        pause: Arc<dyn PauseSource>,
        deliveries: Arc<dyn Deliveries>,
        log: Arc<Log>,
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
            stop: AtomicBool::new(false),
            wake: Notify::new(),
            environment: tokio::sync::OnceCell::new(),
        });
        let worker = work.clone();
        let thread = std::thread::Builder::new()
            .name("devora-artifact-watch".into())
            .spawn(move || runtime.block_on(run_worker(worker)))
            .map_err(|e| e.to_string())?;
        Ok(Self {
            work,
            thread: Mutex::new(Some(thread)),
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
            .watch(&profile_key(profile), slug, title, url, added_by, now_ms())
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
        let title = text("title").unwrap_or_default();
        let added = self.watch(profile, &slug, &title, &url, added_by)?;
        Ok((title, added))
    }

    /// The Mac woke: what came due while it slept is read now.
    pub fn woke(&self) {
        self.work.wake.notify_one();
    }

    /// Posts `agent`'s reply in a thread of an artifact of `profile`, as `reply_to_comment` asks, and answers what the
    /// connector said. Refused unless one of the user's own comments in the thread mentions the agent. Called on a
    /// Tokio runtime, whose blocking pool runs the CLI.
    pub async fn reply(
        &self,
        profile: &Path,
        agent: &str,
        slug: &str,
        thread: &str,
        text: &str,
    ) -> Result<String, String> {
        let environment = self.work.environment().await?;
        let cli = cli(&self.work.config_path, profile, environment)?;
        let work = self.work.clone();
        let (agent, slug, thread, text) = (
            agent.to_owned(),
            slug.to_owned(),
            thread.to_owned(),
            text.to_owned(),
        );
        tokio::task::spawn_blocking(move || {
            devora_artifacts::reply::reply(&cli, &agent, &slug, &thread, &text, &work.stop)
        })
        .await
        .map_err(|error| error.to_string())?
    }

    /// Stops the worker, and kills a run in progress; nothing is delivered after it returns.
    pub fn shutdown(&self) {
        self.work.stop.store(true, Ordering::Release);
        self.work.wake.notify_one();
        if let Some(thread) = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = thread.join();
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
    let now = now_ms();
    work.store
        .watched()
        .ok()
        .and_then(|watched| watched.iter().map(|watched| watched.due_at).min())
        .map_or(LOOK, |due| {
            Duration::from_millis(due.saturating_sub(now)).min(LOOK)
        })
}

async fn poll_due(work: &Work) {
    let now = now_ms();
    let mut profiles: Vec<String> = match work.store.watched() {
        Ok(watched) => watched
            .into_iter()
            .filter(|watched| watched.due_at <= now)
            .map(|watched| watched.profile)
            .collect(),
        Err(error) => {
            work.log
                .write(Level::Warn, &format!("artifact watch: {error}"));
            return;
        }
    };
    profiles.dedup();
    for profile in profiles {
        if work.stopped() || work.pause.paused() {
            return;
        }
        if let Err(error) = poll_profile(work, &profile).await {
            work.log
                .write(Level::Warn, &format!("artifact watch, {profile}: {error}"));
            postpone(work, &profile, LOOK);
        }
    }
}

async fn poll_profile(work: &Work, profile: &str) -> Result<(), String> {
    let path = Path::new(profile);
    let cli = cli(&work.config_path, path, work.environment().await?)?;
    if let Some((version, _)) = work.store.broken(profile).map_err(|e| e.to_string())? {
        if cli_version(&cli, &work.stop) == version {
            postpone(work, profile, BROKEN_RECHECK);
            return Ok(());
        }
        work.store
            .set_broken(profile, None)
            .map_err(|e| e.to_string())?;
    }
    let agents = work.deliveries.agents(path)?;
    match poll(&work.store, &cli, profile, &agents, now_ms(), &work.stop)
        .map_err(|e| e.to_string())?
    {
        Polled::Read { found, failures } => {
            for (slug, error) in failures {
                work.log.write(
                    Level::Info,
                    &format!("artifact watch: {slug} in {profile} couldn't be read: {error}"),
                );
            }
            for found in found {
                if work.stopped() {
                    return Ok(());
                }
                deliver(work, path, &found).await;
            }
        }
        Polled::Broken(error) => {
            let version = cli_version(&cli, &work.stop);
            let reason = error.to_string();
            postpone(work, profile, BROKEN_RECHECK);
            work.store
                .set_broken(profile, Some((&version, &reason)))
                .map_err(|e| e.to_string())?;
            work.log.write(
                Level::Warn,
                &format!("artifact watch: {profile}'s Claude Code {version} can't read artifacts: {reason}"),
            );
            work.deliveries.tell_user(
                path,
                WATCH_KEY,
                "Artifact comments can't be read",
                &format!(
                    "Devora can't read the comments on watched artifacts through Claude Code {version}: {reason}.\n\n\
                     Agents won't hear of comments that mention them until it works again. Devora tries again when \
                     Claude Code's version changes; logging in to claude.ai in Claude Code may fix it sooner."
                ),
            )?;
        }
        Polled::Stopped => {}
    }
    Ok(())
}

async fn deliver(work: &Work, profile: &Path, found: &Found) {
    let delivered = match &found.delivery {
        Delivery::Agent {
            agent,
            comment,
            may_reply,
        } => {
            let event = Notification::new(
                &found.title,
                &line(comment),
                Some(&pointer(found, *may_reply)),
            );
            match event {
                Ok(event) => work.deliveries.notify(profile, agent, event).await,
                Err(error) => Err(error),
            }
        }
        Delivery::User { comment } => work.deliveries.tell_user(
            profile,
            &format!("artifact:{}", found.slug),
            &found.title,
            &format!(
                "{} mentioned you:\n\n{}\n\n{} (thread {})",
                author(comment),
                comment.text,
                found.url,
                found.thread
            ),
        ),
    };
    if let Err(error) = delivered {
        work.log.write(
            Level::Warn,
            &format!(
                "artifact watch: a comment on {} couldn't be delivered: {error}",
                found.slug
            ),
        );
    }
}

fn author(comment: &Comment) -> String {
    format!("{} ({})", comment.author, comment.access)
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
        "you can't answer in this thread: only where the user's own comment mentions you".to_owned()
    };
    format!("{} · {answer}", found.url)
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
    ) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move {
            self.0.reply(profile, agent, artifact, thread, text).await?;
            Ok(format!(
                "Posted in thread {thread}, starting with your name; claude.ai notifies nobody of it, and it can't be edited \
                 or deleted."
            ))
        })
    }
}

/// The version a broken reader is kept with: the CLI's, or "unknown" when it can't tell, which then stays broken
/// until it can.
fn cli_version(cli: &Cli, stop: &AtomicBool) -> String {
    devora_artifacts::cli_version(cli, stop).unwrap_or_else(|| "unknown".to_owned())
}

/// Makes `profile`'s due artifacts due after `wait`, for a profile that wasn't polled, so they aren't due at once again.
fn postpone(work: &Work, profile: &str, wait: Duration) {
    let until = now_ms() + wait.as_millis() as u64;
    if let Err(error) = work.store.postpone(profile, until) {
        work.log
            .write(Level::Warn, &format!("artifact watch, {profile}: {error}"));
    }
}

fn profile_key(profile: &Path) -> String {
    profile.to_string_lossy().into_owned()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}
