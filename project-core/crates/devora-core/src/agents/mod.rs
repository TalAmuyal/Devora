//! Agent Space ownership independent of UI subscriptions. Closing a tab removes
//! it immediately and signals pause. Its entry remains reserved until the process
//! is reaped and C's StopInfo persistence completes. Reopen waits for that barrier.
mod command;
mod completion;
mod drift_report;
mod events;
mod global_pause;
mod instructions;
mod knowledge_bases;
mod launch;
mod models;
mod operations;
mod plan;
mod prompt_sections;
mod prompt_templates;
pub mod quick_open;
mod templates_migration;
pub use prompt_sections::{ListedSection, MIGRATED_INTRO, MIGRATED_SECTIONS};
pub use prompt_templates::ListedTemplate;
mod running;
mod user_inbox;
pub use devora_agent_space::artifacts::{Artifacts, Unavailable as ArtifactsUnavailable};
pub use devora_agent_space::user_messages::UserMessages;
pub use user_inbox::{AgentMessages, Started};

pub use command::CommandRefusal;
pub use completion::Completion;
pub use devora_agent::models::{same_model, ModelList, ModelRow, ModelSections};
use devora_agent::protocol::{KnownMessage, Message, TurnResult};
use devora_agent::session::SessionEvent;
pub use devora_agent::session::{PermissionAnswer, Plugin};
pub use devora_agent_space::github_identity::{GitHubIdentity, Secret, PASTED_SERVICE};
use devora_agent_space::inbox::{Inbox, InboxSummary};
use devora_agent_space::memory_core::{self, Budget as MemoryBudget};
pub use devora_agent_space::sections::{
    Change as SectionsChange, Link as SectionLink, Problem as SectionProblem,
    Scope as SectionScope, Sections, TemplateLink, TemplateScope,
};
use devora_agent_space::{
    ActiveModel, ChosenEffort, ChosenModel, RunningSpace, SpaceEvent, SpaceHandle,
};
use devora_agent_space::{AppRun, Space, AGENT_KEY};
pub use devora_agent_space::{
    CreationForm, Entry as SpaceEntry, Field, LaunchContext, ModelChoice, Notification, Source,
    CONVERSATION_CLEARED,
};
use devora_app::log::{Level, Log};
pub use devora_config::agent::Scope;
use devora_ipc::{AgentGitHub, AgentMemoryCore};
use devora_state::{
    AgentPause, ChatCommand, ChatPhase, ChatUpdate, Command, Event, SessionKind, Store,
};
use devora_workspace::operation::Operations;
pub use launch::Launch;
pub use models::{ModelOptions, MODEL_LOOKUP_GRACE};
pub use operations::{Creation, CreationEvent};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use tokio::runtime::Handle;
use tokio::sync::{mpsc, oneshot, watch, Notify};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    profile: PathBuf,
    name: String,
}

impl Key {
    fn new(profile: &Path, name: &str) -> Result<Self, String> {
        devora_agent_space::validate_name(name)?;
        Ok(Self {
            profile: std::fs::canonicalize(profile).map_err(|e| e.to_string())?,
            name: name.into(),
        })
    }
}

struct Owner {
    run_id: u64,
    tab: Option<u64>,
    generation: u64,
    handle: Option<SpaceHandle>,
    /// Stops its actor now: a pause, a closed tab, shutting down. Why it is paused is `paused`.
    pause: watch::Sender<bool>,
    paused: AgentPause,
    done: watch::Sender<bool>,
    /// From launching its runtime until the runtime has stopped.
    live: bool,
    /// The models its live CLI's launch was offered, as Claude Code listed them at `Ready`, which its replies are named
    /// and its model and effort changes checked against. Dropped when a launch starts, so a launch through another
    /// command never goes by the previous one's list; none while it isn't running, when what its next launch would be
    /// offered is asked of Claude Code (`ModelOptions::offered`). Not in `ModelOptions`' cache, whose lookups launch the
    /// CLI with other settings (no memory core hook).
    offered: Option<devora_agent::models::ModelList>,
    /// Its Claude Code command as its chat shows it (`command`).
    command: Option<devora_state::ChatClaudeCommand>,
    /// The command its live CLI was launched with.
    launched_command: Option<String>,
    /// Takes what is written to the agent's space while its task holds it (`Agents::deliver`); it stops answering
    /// when that task ends.
    inbox: Option<mpsc::UnboundedSender<Notified>>,
    /// The key its live CLI's `debi gh` and memory core hook prove themselves with on the app's IPC server
    /// (`DEVORA_AGENT_KEY`), new at each launch.
    agent_key: Option<String>,
    /// Its space, and its memory core's budget as its launch read it and each compaction boundary since publishes it
    /// (`SpaceEvent::MemoryBudget`), which answer its SessionStart hook (`agent_memory_core`).
    memory: Option<(PathBuf, MemoryBudget)>,
    /// What its CLI reported of its plan's limits, and the login it runs as, for its Plan widget.
    plan: plan::AgentPlan,
}

/// The live agent a key is: its key in the registry, its actor's handle once it runs, and its `Owner::memory`.
type AgentByKey = (Key, Option<SpaceHandle>, Option<(PathBuf, MemoryBudget)>);

/// What is written to an agent's space from outside it, whatever the agent is doing, or read from it as its holder
/// has it.
#[derive(Clone, Debug)]
pub enum ForAgent {
    /// An event for it (`devora_agent_space`'s notifications).
    Event(Notification),
    /// What it posted through its `gh`, which its polls leave out.
    Posted(devora_agent_space::github::Posted),
    /// The GitHub identity the user set for it; none: it acts as the user.
    GitHubIdentity(Option<GitHubIdentity>),
    /// The user's view of its subscriptions and queue (`devora_agent_space::inbox`), answered as JSON.
    ReadInbox,
    /// The user removed its subscription `id`, saying `message` to it if anything.
    RemoveSubscription { id: i64, message: Option<String> },
    /// The user dropped the notification `id` queued for it.
    DropQueued(i64),
    /// A change to its prompt sections (`devora_agent_space::sections::Change`).
    Sections(SectionsChange),
    /// What its worktree of a knowledge base has of it (`devora_agent_space::base_notice`).
    Base(devora_agent_space::base_notice::BaseState),
}

impl ForAgent {
    /// Writes it to `space`, which the caller holds and no actor runs, answering what it reads. What changes or reads
    /// the agent's inbox also returns its summary, which the caller publishes, since no actor will.
    fn write(&self, space: &mut Space, log: &Log) -> Result<(Value, Option<InboxSummary>), String> {
        let changed_inbox = |space: &mut Space| -> Result<_, String> {
            Ok((Value::Null, Some(space.inbox()?.summary())))
        };
        match self {
            ForAgent::Event(event) => {
                space.notify(event)?;
                changed_inbox(space)
            }
            ForAgent::Posted(posted) => space.posted(posted).map(|()| (Value::Null, None)),
            ForAgent::GitHubIdentity(identity) => space
                .set_github_identity(identity.as_ref())
                .map(|()| (Value::Null, None)),
            // The summary comes from the inbox it read, which isn't read again.
            ForAgent::ReadInbox => {
                let inbox = space.inbox()?;
                let summary = inbox.summary();
                let value = serde_json::to_value(inbox).map_err(|e| e.to_string())?;
                Ok((value, Some(summary)))
            }
            ForAgent::RemoveSubscription { id, message } => {
                space.remove_subscription(*id, message.as_deref())?;
                changed_inbox(space)
            }
            ForAgent::DropQueued(id) => {
                space.drop_queued(*id, log)?;
                changed_inbox(space)
            }
            ForAgent::Base(base) => {
                space.base_changed(base)?;
                changed_inbox(space)
            }
            // Not running, it renders them again at its next launch.
            ForAgent::Sections(change) => space
                .change_sections(change, log)
                .map(|_| (Value::Null, None)),
        }
    }

    /// Hands it to the running agent's actor, which publishes its inbox's changes itself.
    async fn hand(self, handle: &SpaceHandle) -> Result<Value, String> {
        match self {
            ForAgent::Event(event) => handle.notify(event).await.map(|()| Value::Null),
            ForAgent::Posted(posted) => handle.posted(posted).await.map(|()| Value::Null),
            ForAgent::GitHubIdentity(identity) => handle
                .set_github_identity(identity)
                .await
                .map(|()| Value::Null),
            ForAgent::ReadInbox => {
                serde_json::to_value(handle.inbox().await?).map_err(|e| e.to_string())
            }
            ForAgent::RemoveSubscription { id, message } => handle
                .remove_subscription(id, message)
                .await
                .map(|()| Value::Null),
            ForAgent::DropQueued(id) => handle.drop_queued(id).await.map(|()| Value::Null),
            ForAgent::Base(base) => handle.base_changed(base).await.map(|()| Value::Null),
            ForAgent::Sections(change) => {
                handle.change_sections(change).await.map(|()| Value::Null)
            }
        }
    }
}

/// Whether two keys are the same, in a time that depends on their lengths only.
fn same_key(known: &str, asked: &str) -> bool {
    known.len() == asked.len()
        && known
            .bytes()
            .zip(asked.bytes())
            .fold(0u8, |differs, (a, b)| differs | (a ^ b))
            == 0
}

/// What is written to an agent's space, and where its sender hears that it is stored.
type Notified = (ForAgent, oneshot::Sender<Result<Value, String>>);

/// How long `Agents::notify` keeps trying to hand over an event whose agent's space is held by a task that isn't
/// taking it yet (a launch in between opening the space and serving its inbox).
const NOTIFY_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

struct Inner {
    owners: BTreeMap<Key, Owner>,
    generation: u64,
    closing: bool,
    operations: Arc<Operations>,
    deletions: BTreeMap<Key, watch::Sender<bool>>,
    /// Woken whenever an owner's runtime starts or stops, for `running::track`.
    changed: Arc<Notify>,
    /// What went wrong while shutting down, for `shutdown` to return.
    shutdown_problems: Vec<String>,
    /// The launch of the latest open, for reopening an agent from Keep paused.
    launch: Option<LaunchContext>,
    /// The models each profile's agents are offered, as lookups find them (`models`).
    models: Arc<ModelOptions>,
    /// What agents' prompts complete to (`completion`).
    completions: Arc<completion::Completions>,
    /// This app process, which an agent launched in another one was restarted
    /// from (its restart notice, `devora_agent_space::AppRun`).
    run: AppRun,
    /// The app's IPC server's port, which agents' `debi gh` reaches it on (`agent_github`).
    ipc_port: Option<u16>,
    /// Why each profile's agents' instructions couldn't be rendered, as the user was last told (`instructions`).
    instruction_failures: BTreeMap<PathBuf, String>,
    /// The protocol drifts the user was asked to report in this app run (`Drift::key`).
    drift_reports: HashSet<(String, Option<String>, String)>,
    /// How many reports of a plan's limits the agents' CLIs have made, which orders them (`plan::AgentPlan`).
    plan_reports: u64,
}

/// What a setter needs of the agent it acts on, besides being on its tab, of the generation the caller saw, while the
/// registry isn't closing.
#[derive(Clone, Copy)]
enum Guard {
    /// Whatever its runtime is doing.
    Open,
    /// Not pausing: its runtime still takes commands.
    Running,
}

impl Inner {
    /// The agent on `tab`, as `guard` needs it: every setter finds its agent here. `generation` is the one the caller
    /// saw; `None` for a caller that saw none.
    fn owner_for(
        &self,
        tab: u64,
        generation: Option<u64>,
        guard: Guard,
    ) -> Result<(&Key, &Owner), String> {
        let closing = self.closing;
        let found = self.owners.iter().find(|(_, owner)| owner.tab == Some(tab));
        admit(closing, found, generation, guard)
    }

    /// `owner_for`, for a setter that changes the owner.
    fn owner_for_mut(
        &mut self,
        tab: u64,
        generation: Option<u64>,
        guard: Guard,
    ) -> Result<(&Key, &mut Owner), String> {
        let closing = self.closing;
        let found = self
            .owners
            .iter_mut()
            .find(|(_, owner)| owner.tab == Some(tab));
        admit(closing, found, generation, guard)
    }
}

fn admit<O: std::ops::Deref<Target = Owner>>(
    closing: bool,
    found: Option<(&Key, O)>,
    generation: Option<u64>,
    guard: Guard,
) -> Result<(&Key, O), String> {
    if closing {
        return Err("agents are shutting down".into());
    }
    let (key, owner) = found.ok_or("agent is not open")?;
    let stale = generation.is_some_and(|generation| owner.generation != generation);
    match guard {
        Guard::Open if stale => Err("agent generation is stale".into()),
        Guard::Running if stale || *owner.pause.borrow() => {
            Err("agent generation is stale or pausing".into())
        }
        _ => Ok((key, owner)),
    }
}

/// Each facade has one event-loop thread. UI async exports need no Tokio context.
/// Explicit shutdown awaits all pauses. Drop also joins the same shutdown path.
pub struct Agents {
    inner: Arc<Mutex<Inner>>,
    state: Arc<Store>,
    log: Arc<Log>,
    runtime: Handle,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

/// The launch context from the user's login shell and the app bundle's `Resources` directory, for a host without the
/// agent registry (Ember's settings, which list the models Claude Code offers).
pub async fn resolve_launch_context(
    global_config: PathBuf,
    resources: Option<PathBuf>,
    log: Arc<Log>,
) -> Result<LaunchContext, String> {
    launch::resolve(global_config, resources, &log).await
}

/// The user's login-shell environment, for their own subscriptions; the app's own, logged, when the shell can't give it.
pub async fn user_environment(log: Arc<Log>) -> BTreeMap<String, String> {
    launch::user_environment(&log).await.unwrap_or_else(|error| {
        log.write(
            Level::Warn,
            &format!("the user's subscriptions run with the app's environment: the login shell's couldn't be read: {error}"),
        );
        std::env::vars().collect()
    })
}

/// Whether this is a test run (`DEVORA_TEST_MODE`) that names no fake Claude CLI (`DEVORA_TEST_CLAUDE_PROGRAM`): such a
/// run must look up no models, which would launch the user's own `claude`.
pub fn test_run_without_fake_claude() -> bool {
    test_run() && std::env::var_os("DEVORA_TEST_CLAUDE_PROGRAM").is_none()
}

/// Whether this is a test run that names a fake Claude CLI, which then stands for `claude`
/// (`devora_agent_space::claude_program`).
fn test_run_with_fake_claude() -> bool {
    test_run() && std::env::var_os("DEVORA_TEST_CLAUDE_PROGRAM").is_some()
}

fn test_run() -> bool {
    std::env::var("DEVORA_TEST_MODE").is_ok_and(|mode| mode == "1")
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|e| e.into_inner())
}

impl Agents {
    pub fn new(state: Arc<Store>, log: Arc<Log>) -> Result<Self, String> {
        let inner = Arc::new(Mutex::new(Inner {
            owners: BTreeMap::new(),
            generation: 0,
            closing: false,
            operations: Arc::new(Operations::default()),
            deletions: BTreeMap::new(),
            changed: Arc::new(Notify::new()),
            shutdown_problems: Vec::new(),
            models: Arc::new(ModelOptions::new(log.clone())),
            completions: Arc::new(completion::Completions::new(log.clone())),
            launch: None,
            run: AppRun::new(),
            ipc_port: None,
            instruction_failures: BTreeMap::new(),
            drift_reports: HashSet::new(),
            plan_reports: 0,
        }));
        let (stop, stopped) = oneshot::channel();
        let (ready, receive) = std::sync::mpsc::sync_channel(1);
        let shutdown_inner = inner.clone();
        let shutdown_state = state.clone();
        let thread = std::thread::Builder::new()
            .name("devora-agents".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                match runtime {
                    Ok(runtime) => {
                        if ready.send(Ok(runtime.handle().clone())).is_err() {
                            return;
                        }
                        runtime.block_on(async {
                            let _ = stopped.await;
                            shutdown(&shutdown_inner, &shutdown_state).await;
                        });
                    }
                    Err(error) => {
                        let _ = ready.send(Err(error.to_string()));
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        let runtime = receive.recv().map_err(|e| e.to_string())??;
        runtime.spawn(running::track(inner.clone(), state.clone(), log.clone()));
        Ok(Self {
            inner,
            state,
            log,
            runtime,
            stop: Some(stop),
            thread: Some(thread),
        })
    }

    /// What agents launch with, read by `read` while their tabs are open already (`Launch`).
    pub fn launch(
        &self,
        read: impl std::future::Future<Output = Result<LaunchContext, String>> + Send + 'static,
    ) -> Launch {
        let (launch, work) = Launch::reading(read);
        self.runtime.spawn(work);
        launch
    }

    /// Opens its tab and starts launching immediately. Ready/failure is delivered through the Store.
    /// A request during pause waits for ownership release, then opens again.
    /// The user's own open (Resume, Retry, the Workspace Hub) clears an individual pause first.
    pub async fn open(
        &self,
        profile: &Path,
        name: &str,
        launch: impl Into<Launch>,
    ) -> Result<u64, String> {
        let key = Key::new(profile, name)?;
        // During a hold, opening only goes to the agent's tab; Keep paused is how its pause changes then.
        if !self.state.global_paused() {
            set_paused(&self.state, &key, false)?;
        }
        self.open_key(key, launch.into(), false).await
    }

    /// Opens the agent as its stored pause says: a paused one shows Paused, and launches only once the user resumes it.
    /// `reopen` opens a stopped agent anew during a hold, held, so that it launches with the others on release.
    async fn open_key(&self, key: Key, launch: Launch, reopen: bool) -> Result<u64, String> {
        loop {
            let mut done = {
                let mut inner = lock(&self.inner);
                if inner.closing {
                    return Err("agents are shutting down".into());
                }
                if inner.deletions.contains_key(&key) {
                    return Err("agent space is being deleted".into());
                }
                if self.state.global_paused() {
                    if let Some(tab) = inner
                        .owners
                        .get(&key)
                        .filter(|owner| !reopen || !*owner.done.borrow())
                        .and_then(|owner| owner.tab)
                    {
                        self.state
                            .dispatch(Command::ActivateTab { tab })
                            .map_err(|e| e.to_string())?;
                        return Ok(tab);
                    }
                }
                let waiting = inner.owners.get(&key).filter(|owner| !*owner.done.borrow());
                if let Some(owner) = waiting {
                    if !*owner.pause.borrow()
                        && matches!(
                            owner.paused,
                            AgentPause::None
                                | AgentPause::Held {
                                    keep_paused: false,
                                    ..
                                }
                        )
                    {
                        let tab = owner.tab.ok_or("agent has no tab")?;
                        self.state
                            .dispatch(Command::ActivateTab { tab })
                            .map_err(|e| e.to_string())?;
                        return Ok(tab);
                    }
                    owner.done.subscribe()
                } else {
                    let tab = self.open_tab(&inner, &key)?;
                    inner.generation += 1;
                    let generation = inner.generation;
                    let (pause, paused) = watch::channel(false);
                    let (done, _) = watch::channel(false);
                    let view = self.state.snapshot().agent_views.into_iter().find(|view| {
                        view.profile_path == key.profile.to_string_lossy() && view.name == key.name
                    });
                    inner.owners.insert(
                        key.clone(),
                        Owner {
                            run_id: generation,
                            tab: Some(tab),
                            generation,
                            handle: None,
                            pause,
                            // During a hold, a stored pause is the Keep paused choice; without one, it keeps the agent from launching.
                            paused: if view.as_ref().is_some_and(|view| view.paused) {
                                AgentPause::PausedAtOpen
                            } else {
                                AgentPause::None
                            },
                            done,
                            live: false,
                            offered: None,
                            command: None,
                            launched_command: None,
                            inbox: None,
                            agent_key: None,
                            memory: None,
                            plan: plan::AgentPlan::default(),
                        },
                    );
                    inner.changed.notify_one();
                    self.state
                        .dispatch_chat(ChatCommand::Start { tab, generation })
                        .map_err(|e| e.to_string())?;
                    let worker_inner = self.inner.clone();
                    let state = self.state.clone();
                    let log = self.log.clone();
                    self.runtime.spawn(async move {
                        run(worker_inner, state, log, key, generation, paused, launch).await;
                    });
                    return Ok(tab);
                }
            };
            done.wait_for(|done| *done)
                .await
                .map_err(|e| e.to_string())?;
        }
    }

    pub async fn restore(&self, launch: impl Into<Launch>) -> Result<(), String> {
        let launch = launch.into();
        let snapshot = self.state.snapshot();
        for tab in &snapshot.window.tabs {
            if let SessionKind::AgentSpace { name } = &tab.session.kind {
                let result = match tab.session.profile_path.as_deref() {
                    Some(profile) => match Key::new(Path::new(profile), name) {
                        Ok(key) => self.open_key(key, launch.clone(), false).await.map(|_| ()),
                        Err(error) => Err(error),
                    },
                    None => Err("agent tab has no owning profile".into()),
                };
                if let Err(error) = result {
                    let mut inner = lock(&self.inner);
                    inner.generation += 1;
                    let generation = inner.generation;
                    self.state
                        .dispatch_chat(ChatCommand::Start {
                            tab: tab.id,
                            generation,
                        })
                        .map_err(|e| e.to_string())?;
                    events::update(
                        &self.state,
                        tab.id,
                        generation,
                        ChatUpdate::Failure {
                            message: error.clone(),
                        },
                    );
                    events::update(
                        &self.state,
                        tab.id,
                        generation,
                        ChatUpdate::Phase {
                            phase: ChatPhase::Failed,
                        },
                    );
                    // The tab's chat says it, so it gets no error banner too.
                    self.log.write(Level::Error, &format!("{name}: {error}"));
                }
            }
        }
        if let Some(tab) = snapshot.window.active_tab {
            self.state
                .dispatch(Command::ActivateTab { tab })
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn open_tab(&self, inner: &Inner, key: &Key) -> Result<u64, String> {
        let existing = inner.owners.get(key).and_then(|o| o.tab).or_else(|| {
            self.state.snapshot().window.tabs.iter().find(|tab| {
                tab.session.profile_path.as_deref() == key.profile.to_str()
                    && matches!(&tab.session.kind, SessionKind::AgentSpace { name } if *name == key.name)
            }).map(|tab| tab.id)
        });
        if let Some(tab) = existing {
            self.state
                .dispatch(Command::ActivateTab { tab })
                .map_err(|e| e.to_string())?;
            return Ok(tab);
        }
        self.state
            .dispatch(Command::OpenSession {
                title: key.name.clone(),
                kind: SessionKind::AgentSpace {
                    name: key.name.clone(),
                },
                profile_path: Some(
                    key.profile
                        .to_str()
                        .ok_or("profile path is not UTF-8")?
                        .into(),
                ),
            })
            .map_err(|e| e.to_string())?
            .into_iter()
            .find_map(|event| match event {
                Event::SessionOpened { tab, .. } => Some(tab.id),
                _ => None,
            })
            .ok_or_else(|| "agent tab was not opened".into())
    }

    /// Handles generic tab closure as well as the explicit Agent Space export.
    pub fn close_tab(&self, tab: u64) -> Result<(), String> {
        let mut inner = lock(&self.inner);
        self.state
            .dispatch(Command::CloseSession { tab })
            .map_err(|e| e.to_string())?;
        self.state
            .dispatch_chat(ChatCommand::Close { tab })
            .map_err(|e| e.to_string())?;
        if let Some(owner) = inner.owners.values_mut().find(|o| o.tab == Some(tab)) {
            owner.tab = None;
            owner.pause.send_replace(true);
        }
        inner.changed.notify_one();
        Ok(())
    }

    /// During a global hold: whether the agent stays paused when Devora resumes (one stored flag with Pause).
    /// A held owner changes only its release choice. An agent paused before the hold has stopped: unticking it
    /// reopens it, held, so that it launches with the others on release.
    pub async fn set_keep_paused(
        &self,
        tab: u64,
        generation: u64,
        keep_paused: bool,
    ) -> Result<(), String> {
        let reopen = {
            let mut inner = lock(&self.inner);
            let launch = inner.launch.clone();
            let (key, owner) = inner.owner_for_mut(tab, Some(generation), Guard::Running)?;
            if !self.state.global_paused() {
                return Err("Keep paused requires an active global hold".into());
            }
            if *owner.done.borrow() {
                // Paused before the hold, so already stopped and kept paused.
                if keep_paused {
                    return Ok(());
                }
                set_paused(&self.state, key, false)?;
                Some((key.clone(), launch.ok_or("the agent's launch is unknown")?))
            } else {
                let AgentPause::Held {
                    keep_paused: kept,
                    released,
                } = owner.paused
                else {
                    return Err("agent is not globally held".into());
                };
                if kept == keep_paused {
                    return Ok(());
                }
                set_paused(&self.state, key, keep_paused)?;
                set_pause(
                    &self.state,
                    owner,
                    AgentPause::Held {
                        keep_paused,
                        released,
                    },
                );
                None
            }
        };
        if let Some((key, launch)) = reopen {
            self.open_key(key, launch.into(), true).await?;
        }
        Ok(())
    }

    /// Pauses at once, interrupting a running turn, and returns once the agent has stopped: only `delete` does this.
    async fn pause_now(&self, tab: u64) -> Result<(), String> {
        let mut done = {
            let mut inner = lock(&self.inner);
            let (key, owner) = inner
                .owners
                .iter_mut()
                .find(|(_, o)| o.tab == Some(tab))
                .ok_or("agent is not open")?;
            set_paused(&self.state, key, true)?;
            set_pause(&self.state, owner, AgentPause::ByUser);
            if *owner.done.borrow() {
                return Ok(());
            }
            phase(&self.state, owner, ChatPhase::Pausing);
            owner.pause.send_replace(true);
            owner.done.subscribe()
        };
        done.wait_for(|done| *done)
            .await
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Reserve a pause without interrupting the active turn. Permission answers
    /// and Stop remain available, while further sends are rejected immediately.
    /// Returns once the actor command is queued; the actor orders the pause
    /// against compaction, and its completion is awaited here, apart from the
    /// caller. A repeated request reuses the pending one.
    pub fn pause_after_turn(&self, tab: u64, generation: u64) -> Result<(), String> {
        let mut inner = lock(&self.inner);
        let (key, owner) = inner.owner_for_mut(tab, Some(generation), Guard::Running)?;
        if *owner.done.borrow() {
            return Err("agent generation is stale or pausing".into());
        }
        if owner.paused == AgentPause::ByUser {
            return Ok(());
        }
        // Committed when requested, not at the turn's boundary: an app killed mid-turn brings the agent back
        // paused, as the user asked, rather than running.
        set_paused(&self.state, key, true)?;
        let key = key.clone();
        if matches!(owner.paused, AgentPause::Held { .. }) && owner.handle.is_none() {
            set_pause(&self.state, owner, AgentPause::ByUser);
            owner.pause.send_replace(true);
            return Ok(());
        }
        let completion = owner
            .handle
            .as_ref()
            .ok_or("agent is not ready")?
            .pause_after_turn();
        set_pause(&self.state, owner, AgentPause::ByUser);
        let run_id = owner.run_id;
        drop(inner);

        let inner = self.inner.clone();
        let state = self.state.clone();
        let log = self.log.clone();
        self.runtime.spawn(async move {
            if let Err(error) = completion.await {
                let report = {
                    let mut inner = lock(&inner);
                    if let Some(owner) = inner.owners.values_mut().find(|o| {
                        o.tab == Some(tab)
                            && o.run_id == run_id
                            && !*o.done.borrow()
                            && !*o.pause.borrow()
                    }) {
                        let _ = set_paused(&state, &key, false);
                        set_pause(&state, owner, AgentPause::None);
                        true
                    } else {
                        false
                    }
                };
                if report {
                    log.report_error(&format!("pause after turn failed: {error}"));
                }
            }
        });
        Ok(())
    }

    /// Stops every agent, interrupting live turns, and every model and command lookup; returns what went wrong, if
    /// anything did.
    pub async fn shutdown(&self) -> Vec<String> {
        // On the registry's runtime, where the lookups run (a UI calls this from its own executor).
        let (models, completions) = {
            let inner = lock(&self.inner);
            (inner.models.clone(), inner.completions.clone())
        };
        let _ = self
            .runtime
            .spawn(async move {
                tokio::join!(
                    models.shutdown(MODEL_LOOKUP_GRACE),
                    completions.shutdown(MODEL_LOOKUP_GRACE)
                );
            })
            .await;
        shutdown(&self.inner, &self.state).await
    }

    /// Runs `work` on the registry's runtime and waits for its answer. The work goes on to its end if the caller stops
    /// waiting (a UI's cancelled call), so what it commits isn't cut short; one that ends without an answer (a panic,
    /// the runtime stopping) is "channel closed".
    async fn on_runtime<T: Send + 'static>(
        &self,
        work: impl std::future::Future<Output = Result<T, String>> + Send + 'static,
    ) -> Result<T, String> {
        let (reply, received) = oneshot::channel();
        self.runtime.spawn(async move {
            let _ = reply.send(work.await);
        });
        received.await.map_err(|e| e.to_string())?
    }

    /// Opens the agent's space on the runtime's blocking pool and runs `act` on it: what an agent that isn't running is
    /// read and changed through.
    async fn with_space<T: Send + 'static>(
        &self,
        key: &Key,
        act: impl FnOnce(&mut Space) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let (profile, name) = (key.profile.clone(), key.name.clone());
        self.runtime
            .spawn_blocking(move || act(&mut Space::open(&profile, &name)?))
            .await
            .map_err(|e| e.to_string())?
    }

    pub async fn history_before(
        &self,
        profile: &Path,
        name: &str,
        before: Option<u64>,
        limit: u32,
    ) -> Result<Vec<devora_agent::transcript::TranscriptItem>, String> {
        let profile = profile.to_path_buf();
        let name = name.to_owned();
        let (sent, received) = oneshot::channel();
        self.runtime.spawn_blocking(move || {
            let _ = sent.send(Space::history_before(&profile, &name, before, limit));
        });
        received.await.map_err(|e| e.to_string())?
    }

    /// The slash commands of `profile`'s agent `name` that `typed` starts (`completion`): those its own Claude Code
    /// command lists, launched as `context` in its space. The command is the one its chat shows for an agent the
    /// registry holds, else the one stored in its space, read without taking it, so a running agent's is read too.
    pub async fn complete_command(
        &self,
        profile: &Path,
        name: &str,
        typed: String,
        context: LaunchContext,
    ) -> Result<Vec<Completion>, String> {
        let key = Key::new(profile, name)?;
        let space = devora_agent_space::agent_spaces(profile)?.join(name);
        let (completions, held) = {
            let inner = lock(&self.inner);
            let held = inner
                .owners
                .get(&key)
                .and_then(|owner| owner.command.as_ref())
                .map(|command| command.set_to.clone());
            (inner.completions.clone(), held)
        };
        let profile = profile.to_path_buf();
        let name = name.to_owned();
        self.runtime
            .spawn(async move {
                let options = || {
                    let command = match held {
                        Some(command) => command,
                        None => Space::read_form(&profile, &name)?
                            .command
                            .unwrap_or_else(|| {
                                devora_config::config::DEFAULT_CLAUDE_COMMAND.to_owned()
                            }),
                    };
                    let mut options = Space::command_probe_options(&context, &profile, &command)?;
                    options.working_directory = space.clone();
                    options.plugins = context.plugins.clone();
                    Ok(options)
                };
                completions.commands(&space, options, &typed).await
            })
            .await
            .map_err(|e| e.to_string())?
    }

    /// The paths in the space of `profile`'s agent `name` that `typed` completes to (`completion`).
    pub async fn complete_path(
        &self,
        profile: &Path,
        name: &str,
        typed: String,
    ) -> Result<Vec<Completion>, String> {
        let space = devora_agent_space::agent_spaces(profile)?.join(name);
        let completions = lock(&self.inner).completions.clone();
        self.runtime
            .spawn(async move { completions.paths(&space, &typed).await })
            .await
            .map_err(|e| e.to_string())?
    }

    /// What Quick Open's `query` finds: a path query's entries ([`quick_open::by_path`], `~` being `home`), or the files
    /// of `space` (a workspace or an agent space) it matches fuzzily, from the listing the `@` completion
    /// shares; none without a space. `ignored` lists what git ignores, and hidden entries, too. Matched off the main
    /// thread, on the registry's runtime.
    pub async fn quick_open(
        &self,
        space: Option<quick_open::Space>,
        query: String,
        ignored: bool,
        home: PathBuf,
    ) -> Result<quick_open::Answer, String> {
        let space = space.map(|space| space.directory()).transpose()?;
        let completions = lock(&self.inner).completions.clone();
        self.runtime
            .spawn(async move {
                if quick_open::is_path(&query) {
                    return tokio::task::spawn_blocking(move || quick_open::Answer {
                        hits: quick_open::by_path(&query, &home, ignored),
                        cut: false,
                    })
                    .await
                    .map_err(|e| e.to_string());
                }
                let Some(space) = space else {
                    return Ok(quick_open::Answer::default());
                };
                let listing = completions.listed(&space, ignored).await?;
                tokio::task::spawn_blocking(move || quick_open::Answer {
                    hits: quick_open::fuzzy(&space, &listing.paths, &query),
                    cut: listing.cut,
                })
                .await
                .map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| e.to_string())?
    }

    pub fn list(&self, profile: &Path) -> Result<Vec<SpaceEntry>, String> {
        Space::list(profile)
    }

    /// The launch context from the user's login shell and the app bundle's
    /// `Resources` directory, for hosts that supply nothing of their own (`resolve_launch_context`, on the registry's
    /// runtime).
    pub async fn resolve_launch(
        &self,
        global_config: PathBuf,
        resources: Option<PathBuf>,
    ) -> Result<LaunchContext, String> {
        self.runtime
            .spawn(resolve_launch_context(
                global_config,
                resources,
                self.log.clone(),
            ))
            .await
            .map_err(|e| e.to_string())?
    }

    /// The template's fields for the creation form, as `form` would render them.
    pub fn creation_fields(
        &self,
        profile: &Path,
        global_config: &Path,
        form: &CreationForm,
    ) -> Result<Vec<Field>, String> {
        devora_agent_space::fields(profile, global_config, form)
    }

    /// The instructions `form` would create, as creation renders them.
    pub fn creation_preview(
        &self,
        profile: &Path,
        global_config: &Path,
        form: &CreationForm,
    ) -> Result<String, String> {
        devora_agent_space::preview(profile, global_config, form)
    }

    /// The model and effort the New Agent form starts with.
    pub fn model_defaults(
        &self,
        profile: &Path,
        global_config: &Path,
    ) -> Result<ModelChoice, String> {
        devora_agent_space::model_defaults(global_config, profile)
    }

    /// Saves a creation-form value to the global or profile config, so later
    /// agents start from it.
    pub fn save_field(
        &self,
        profile: &Path,
        global_config: &Path,
        scope: Scope,
        key: &str,
        value: &str,
    ) -> Result<(), String> {
        let file = match scope {
            Scope::Global => global_config.to_path_buf(),
            Scope::Profile => profile.join("config.json"),
        };
        devora_config::agent::write(&file, key, value)
    }

    /// Deletes an agent's space. An open agent is paused at once and its tab closed first, as separate steps that each
    /// stay done if a later one fails: a failed delete leaves it paused, its tab closed. One whose tab is already closed
    /// but which is still stopping is refused.
    pub async fn delete(&self, profile: &Path, name: &str) -> Result<(), String> {
        let key = Key::new(profile, name)?;
        let open = lock(&self.inner)
            .owners
            .get(&key)
            .and_then(|owner| owner.tab);
        if let Some(tab) = open {
            self.pause_now(tab).await?;
            self.close_tab(tab)?;
        }
        let (done, _) = watch::channel(false);
        {
            let mut inner = lock(&self.inner);
            if inner.closing {
                return Err("agents are shutting down".into());
            }
            if inner.deletions.contains_key(&key)
                || inner
                    .owners
                    .get(&key)
                    .is_some_and(|o| !*o.done.borrow() || o.tab.is_some())
            {
                return Err("close and pause the agent before deleting its space".into());
            }
            inner.deletions.insert(key.clone(), done.clone());
        }
        let inner = self.inner.clone();
        let state = self.state.clone();
        let (reply, received) = oneshot::channel();
        self.runtime.spawn_blocking(move || {
            let result = Space::delete(&key.profile, &key.name).and_then(|()| {
                state
                    .dispatch(Command::ClearAgentView {
                        profile_path: key.profile.to_string_lossy().into_owned(),
                        name: key.name.clone(),
                    })
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            });
            {
                let mut inner = lock(&inner);
                inner.deletions.remove(&key);
                if result.is_ok() {
                    inner.owners.remove(&key);
                }
                inner.changed.notify_one();
            }
            done.send_replace(true);
            let _ = reply.send(result);
        });
        received.await.map_err(|e| e.to_string())?
    }

    /// Queues `event` for the agent `name` of `profile` (`devora_agent_space`'s notifications), whatever it is doing,
    /// and without opening or launching it: a running agent gets it in its next batch, and a paused or held one, or
    /// one whose tab is closed, after its next launch.
    pub async fn notify(
        &self,
        profile: &Path,
        name: &str,
        event: Notification,
    ) -> Result<(), String> {
        self.deliver(profile, name, ForAgent::Event(event)).await
    }

    /// The subscriptions of the agent `name` of `profile` and the notifications waiting for it, as the user sees them,
    /// through whoever holds its space (`deliver`): its actor while it runs, else its space, opened for the read, which
    /// also publishes its summary (`ChatEvent::Inbox`), so the first read of an agent after a launch fills it in.
    pub async fn inbox(&self, profile: &Path, name: &str) -> Result<Inbox, String> {
        let read = self.answer(profile, name, ForAgent::ReadInbox).await?;
        serde_json::from_value(read).map_err(|e| e.to_string())
    }

    /// Removes the subscription `id` of the agent `name` of `profile` for the user, through whoever holds its space: the
    /// agent is told in its queue, with `message` if the user gave one (untrusted text, as any notification's line).
    pub async fn remove_subscription(
        &self,
        profile: &Path,
        name: &str,
        id: i64,
        message: Option<String>,
    ) -> Result<(), String> {
        self.deliver(profile, name, ForAgent::RemoveSubscription { id, message })
            .await
    }

    /// Drops the notification `id` queued for the agent `name` of `profile`, for the user, through whoever holds its
    /// space; the agent isn't told. An error says a batch took it already.
    pub async fn drop_queued(&self, profile: &Path, name: &str, id: i64) -> Result<(), String> {
        self.deliver(profile, name, ForAgent::DropQueued(id)).await
    }

    /// The GitHub identity of the agent `name` of `profile`; none when it acts as the user.
    pub async fn github_identity(
        &self,
        profile: &Path,
        name: &str,
    ) -> Result<Option<GitHubIdentity>, String> {
        let (profile, name) = (profile.to_path_buf(), name.to_owned());
        self.runtime
            .spawn_blocking(move || Space::read_github_identity(&profile, &name))
            .await
            .map_err(|e| e.to_string())?
    }

    /// Sets the GitHub identity of the agent `name` of `profile`, whatever it is doing: a running agent's polls use it
    /// from the next one, and its launch environment (the git credential helper) from its next launch.
    pub async fn set_github_identity(
        &self,
        profile: &Path,
        name: &str,
        identity: Option<GitHubIdentity>,
    ) -> Result<(), String> {
        self.deliver(profile, name, ForAgent::GitHubIdentity(identity))
            .await
    }

    /// Whether `secret` can be read as an agent's polls will read it, from `keychain`, asking GitHub nothing: why not,
    /// when it can't. Run on a blocking thread, since it reads a file or runs `security`, which may wait on macOS's
    /// prompt for an item Devora didn't make.
    pub async fn check_github_secret(
        &self,
        secret: Secret,
        keychain: Arc<dyn devora_platform::credentials::Keychain>,
    ) -> Result<(), String> {
        let home = std::env::var("HOME").ok();
        self.runtime
            .spawn_blocking(move || secret.read(home.as_deref(), keychain.as_ref()).map(|_| ()))
            .await
            .map_err(|e| e.to_string())?
    }

    /// Who `identity` acts as on GitHub, as an agent launched with `context` would (`check_github_identity`).
    pub async fn check_github_identity(
        &self,
        identity: GitHubIdentity,
        repo: Option<String>,
        context: LaunchContext,
    ) -> Result<String, String> {
        self.runtime
            .spawn(async move {
                devora_agent_space::check_github_identity(
                    &identity,
                    repo.as_deref(),
                    &context.environment,
                    context.keychain.clone(),
                )
                .await
            })
            .await
            .map_err(|e| e.to_string())?
    }

    /// Tells agents launched from now on where the app's IPC server is, which their `debi gh` asks for their GitHub
    /// token and tells what they posted (`agent_github`).
    pub fn set_ipc_port(&self, port: u16) {
        lock(&self.inner).ipc_port = Some(port);
    }

    /// Answers an agent's `debi gh` (`devora_ipc::AgentGitHub`), once its key is that of a live agent: the token its
    /// `gh` runs with (`{"token": …}`, null when it acts as the user), or `{}` once what it posted is recorded.
    pub async fn agent_github(&self, request: AgentGitHub) -> Result<serde_json::Value, String> {
        let asked = match &request {
            AgentGitHub::Token { key, .. }
            | AgentGitHub::Refused { key, .. }
            | AgentGitHub::Posted { key, .. } => key.clone(),
        };
        let (key, handle, _) = self.by_agent_key(&asked)?;
        match request {
            AgentGitHub::Token { repo, .. } => {
                let handle = handle.ok_or("the agent isn't running")?;
                let token = handle.github_token(repo, false).await?;
                Ok(serde_json::json!({ "token": token }))
            }
            AgentGitHub::Refused { repo, .. } => {
                let handle = handle.ok_or("the agent isn't running")?;
                handle.github_token(repo, true).await?;
                Ok(serde_json::json!({}))
            }
            AgentGitHub::Posted { repo, id, text, .. } => {
                let posted = devora_agent_space::github::Posted {
                    repo,
                    id,
                    text: text.as_deref().map(devora_agent_space::github::normalized),
                    at: std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |since| since.as_millis() as u64),
                };
                self.deliver(&key.profile, &key.name, ForAgent::Posted(posted))
                    .await?;
                Ok(serde_json::json!({}))
            }
        }
    }

    /// The live agent whose key `asked` is: its key, its actor's handle once it runs, and what its launch read of its
    /// memory core.
    fn by_agent_key(&self, asked: &str) -> Result<AgentByKey, String> {
        let inner = lock(&self.inner);
        // Every key is compared, in constant time, so the answer's timing says nothing of any key.
        let mut found = None;
        for (key, owner) in &inner.owners {
            if owner
                .agent_key
                .as_deref()
                .is_some_and(|known| same_key(known, asked))
            {
                found = Some((key.clone(), owner.handle.clone(), owner.memory.clone()));
            }
        }
        found.ok_or_else(|| "not a running agent's key".to_owned())
    }

    /// Answers an agent's SessionStart hook (`devora_ipc::AgentMemoryCore`), at every source, with what it prints
    /// (`devora_agent_space::memory_core`): it only reads. Claude Code holds back its `initialize` reply until the hook
    /// has finished, so at a session's start the actor isn't running yet; this answers from `Owner::memory` instead,
    /// without the actor.
    pub async fn agent_memory_core(&self, request: AgentMemoryCore) -> Result<String, String> {
        let (_, _, memory) = self.by_agent_key(&request.key)?;
        let (space, budget) = memory.ok_or("the agent's launch read no memory core")?;
        Ok(memory_core::text(
            memory_core::read(&space).as_deref(),
            budget,
        ))
    }

    /// Writes `what` to the space of the agent `name` of `profile`, whatever it is doing, and without opening or
    /// launching it.
    ///
    /// Only the holder of an agent's space writes to it. While the agent's task holds it (launching, held by the
    /// Global Pause, running), it goes through that task's inbox; otherwise this opens the space for the write, as a
    /// paused agent's model is stored. The two can meet: the space found in use means a task took it meanwhile, so
    /// this looks for its inbox again, and an inbox whose task ended before answering means the space is free again.
    /// An agent that doesn't exist is an error, and nothing is created.
    pub async fn deliver(&self, profile: &Path, name: &str, what: ForAgent) -> Result<(), String> {
        self.answer(profile, name, what).await.map(|_| ())
    }

    /// As `deliver`, answering what it reads.
    async fn answer(&self, profile: &Path, name: &str, what: ForAgent) -> Result<Value, String> {
        let event = what;
        let key = Key::new(profile, name)?;
        let started = std::time::Instant::now();
        loop {
            let inbox = lock(&self.inner)
                .owners
                .get(&key)
                .and_then(|owner| owner.inbox.clone());
            if let Some(inbox) = inbox {
                let (reply, stored) = oneshot::channel();
                if inbox.send((event.clone(), reply)).is_ok() {
                    if let Ok(outcome) = stored.await {
                        return outcome;
                    }
                }
            }
            let event = event.clone();
            // The open's refusal (another holder has the space) stays in `written`, to be retried as the write's is.
            let log = self.log.clone();
            let written = self
                .with_space(&key, move |space| event.write(space, &log))
                .await;
            match written {
                Err(error)
                    if devora_agent_space::is_in_use(&error) && started.elapsed() < NOTIFY_WAIT =>
                {
                    // Made on the runtime: a sleep needs its timer, which a UI's caller thread doesn't have.
                    let _ = self
                        .runtime
                        .spawn(async {
                            tokio::time::sleep(std::time::Duration::from_millis(20)).await
                        })
                        .await;
                }
                Ok((value, summary)) => {
                    if let Some(summary) = summary {
                        events::inbox(&self.state, &key.profile, &key.name, summary);
                    }
                    return Ok(value);
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Sets the agent on `tab` to `model`, which must be one the agent is offered: a running agent's by the list its own
    /// launch was offered, a paused one's by the list its next launch would be (asking Claude Code when that isn't
    /// cached, so it works after a restart too). A running agent stores it and tells its CLI between turns
    /// (`SpaceHandle::set_model`); a paused one stores it for its next launch.
    pub async fn set_model(&self, tab: u64, generation: u64, model: String) -> Result<(), String> {
        let (key, running, next_launch) = {
            let inner = lock(&self.inner);
            let (key, owner) = inner.owner_for(tab, Some(generation), Guard::Open)?;
            let running = match (owner.live, &owner.handle, &owner.offered) {
                (false, ..) => None,
                (true, Some(handle), Some(offered)) if !*owner.pause.borrow() => {
                    Some((handle.clone(), offered.clone()))
                }
                (true, ..) => {
                    return Err(
                        "This agent is starting or pausing. Set its model once it has.".into(),
                    )
                }
            };
            (key.clone(), running, inner.launch.clone())
        };
        let models = lock(&self.inner).models.clone();
        let offered = match &running {
            Some((_, offered)) => offered.clone(),
            None => {
                let context =
                    next_launch.ok_or("Devora doesn't know how to launch this agent yet.")?;
                let probe = self
                    .with_space(&key, move |space| space.own_probe_options(&context))
                    .await?;
                let profile = key.profile.clone();
                self.runtime
                    .spawn(async move { models.offered(&profile, probe).await })
                    .await
                    .map_err(|e| e.to_string())??
            }
        };
        if !offered.offers(&model) {
            return Err(format!(
                "Claude Code doesn't offer the model {model} to this agent."
            ));
        }
        // Asking Claude Code takes seconds, in which a paused agent may have resumed: its running session takes it then.
        let running = match running {
            Some((handle, _)) => Some(handle),
            None => {
                let inner = lock(&self.inner);
                let owner = inner.owners.get(&key).ok_or("agent is not open")?;
                match (owner.live, &owner.handle) {
                    (false, _) => None,
                    (true, Some(handle)) if !*owner.pause.borrow() => Some(handle.clone()),
                    (true, _) => {
                        return Err(
                            "This agent is starting or pausing. Set its model once it has.".into(),
                        )
                    }
                }
            }
        };
        match running {
            Some(handle) => handle.set_model(model).await,
            None => {
                self.with_space(&key, move |space| space.set_model(&model))
                    .await?;
                // The levels the effort offers are the new model's.
                self.present_paused_effort(&key).await;
                Ok(())
            }
        }
    }

    // `set_effort` and `set_model` route a pick the same way (find the owner, running or paused, check what it's
    // offered, look again after the wait, then tell the session or write the space): a third setter shares that routing
    // with them rather than copying it.
    /// Sets the effort of the agent on `tab` (none is Claude Code's default) to a level its model takes, which the
    /// models it's offered say, as `set_model` checks a model: a running agent's model is the one its chat shows it set
    /// to, a paused one's the one its next launch would run. A level the model doesn't take is refused, since the CLI
    /// would take it silently and run another. A running agent stores it and tells its CLI between turns
    /// (`SpaceHandle::set_effort`); a paused one stores it for its next launch.
    pub async fn set_effort(
        &self,
        tab: u64,
        generation: u64,
        effort: Option<String>,
    ) -> Result<(), String> {
        let (key, running, next_launch) = {
            let inner = lock(&self.inner);
            let (key, owner) = inner.owner_for(tab, Some(generation), Guard::Open)?;
            let running = match (owner.live, &owner.handle, &owner.offered) {
                (false, ..) => None,
                (true, Some(handle), Some(offered)) if !*owner.pause.borrow() => {
                    Some((handle.clone(), offered.clone()))
                }
                (true, ..) => {
                    return Err(
                        "This agent is starting or pausing. Set its effort once it has.".into(),
                    )
                }
            };
            (key.clone(), running, inner.launch.clone())
        };
        let models = lock(&self.inner).models.clone();
        let (offered, model) = match &running {
            Some((_, offered)) => {
                let offered = offered.clone();
                let model = self
                    .state
                    .chat_snapshot()
                    .into_iter()
                    .find(|chat| chat.tab == tab)
                    .and_then(|chat| chat.model)
                    .map(|model| model.set_to)
                    .ok_or("Devora doesn't know this agent's model yet.")?;
                (offered, model)
            }
            None => {
                let context =
                    next_launch.ok_or("Devora doesn't know how to launch this agent yet.")?;
                let (model, probe) = self
                    .with_space(&key, move |space| {
                        let model = space.session_options(&context)?.model;
                        Ok((model, space.own_probe_options(&context)?))
                    })
                    .await?;
                let profile = key.profile.clone();
                let offered = self
                    .runtime
                    .spawn(async move { models.offered(&profile, probe).await })
                    .await
                    .map_err(|e| e.to_string())??;
                (offered, model)
            }
        };
        if let Some(level) = &effort {
            let levels = offered.effort_levels(&model).ok_or_else(|| {
                format!("Claude Code doesn't list the model {model}, so which effort levels it takes isn't known.")
            })?;
            if !levels.contains(level) {
                return Err(if levels.is_empty() {
                    format!("The model {model} takes no effort level.")
                } else {
                    format!(
                        "The model {model} takes {}, not {level}.",
                        levels.join(", ")
                    )
                });
            }
        }
        // Asking Claude Code takes seconds, in which a paused agent may have resumed: its running session takes it then.
        let running = match running {
            Some((handle, _)) => Some(handle),
            None => {
                let inner = lock(&self.inner);
                let owner = inner.owners.get(&key).ok_or("agent is not open")?;
                match (owner.live, &owner.handle) {
                    (false, _) => None,
                    (true, Some(handle)) if !*owner.pause.borrow() => Some(handle.clone()),
                    (true, _) => {
                        return Err(
                            "This agent is starting or pausing. Set its effort once it has.".into(),
                        )
                    }
                }
            }
        };
        match running {
            Some(handle) => handle.set_effort(effort).await,
            None => {
                self.with_space(&key, move |space| {
                    space.set_effort(effort.as_deref(), &model)
                })
                .await?;
                self.present_paused_effort(&key).await;
                Ok(())
            }
        }
    }

    /// Shows a paused agent's stored effort on its chat again, after a pick changed it or its model.
    async fn present_paused_effort(&self, key: &Key) {
        let (run_id, context) = {
            let inner = lock(&self.inner);
            let Some(owner) = inner.owners.get(key) else {
                return;
            };
            (owner.run_id, inner.launch.clone())
        };
        let Some(context) = context else { return };
        let options = self
            .with_space(key, move |space| {
                Ok((
                    space.session_options(&context)?,
                    space.own_probe_options(&context)?,
                ))
            })
            .await;
        if let Ok((options, probe)) = options {
            let _ = self
                .runtime
                .spawn(present_stored_effort(
                    self.inner.clone(),
                    self.state.clone(),
                    key.clone(),
                    run_id,
                    options,
                    probe,
                ))
                .await;
        }
    }

    fn handle(&self, tab: u64, generation: u64) -> Result<SpaceHandle, String> {
        let inner = lock(&self.inner);
        let (_, owner) = inner.owner_for(tab, Some(generation), Guard::Running)?;
        owner
            .handle
            .clone()
            .ok_or_else(|| "agent is not ready".into())
    }

    pub async fn send_turn(&self, tab: u64, generation: u64, text: String) -> Result<(), String> {
        if self.state.global_paused() {
            return Err("Globally paused — resume Devora to send".into());
        }
        let (handle, key) = {
            let inner = lock(&self.inner);
            let (key, owner) = inner.owner_for(tab, Some(generation), Guard::Running)?;
            if owner.paused == AgentPause::ByUser {
                return Err("agent generation is stale or pausing".into());
            }
            let handle = owner.handle.clone().ok_or("agent is not ready")?;
            let chat = self
                .state
                .chat_snapshot()
                .into_iter()
                .find(|c| c.tab == tab)
                .ok_or("agent chat is missing")?;
            // A prompt sent during a turn the agent started itself waits for it to end (the space holds it), then goes.
            if chat.phase != ChatPhase::Running || (chat.turn_running && !chat.agent_turn) {
                return Err("agent is not ready for a new turn".into());
            }
            events::update(
                &self.state,
                tab,
                generation,
                ChatUpdate::Turn {
                    running: true,
                    by_agent: false,
                },
            );
            (handle, key.clone())
        };

        let state = self.state.clone();
        self.on_runtime(async move {
            let result = handle.send_turn(text.clone()).await.map_err(stopped_send);
            if result.is_err() {
                events::update(
                    &state,
                    tab,
                    generation,
                    ChatUpdate::Turn {
                        running: false,
                        by_agent: false,
                    },
                );
            }

            // Clear only the submitted draft, independently of the caller's
            // lifetime. A newer draft in a reopened tab must remain untouched.
            result.and_then(|()| {
                state
                    .dispatch(Command::ClearAgentDraft {
                        profile_path: key.profile.to_string_lossy().into_owned(),
                        name: key.name,
                        text,
                    })
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            })
        })
        .await
    }

    pub async fn interrupt(&self, tab: u64, generation: u64) -> Result<(), String> {
        let handle = self.handle(tab, generation)?;
        self.on_runtime(async move { handle.interrupt().await.map(|_| ()) })
            .await
    }

    /// Sets the agent's own compaction threshold, or clears it to follow its
    /// profile's. Needs the agent running: its actor owns the space's database.
    pub async fn set_compact_threshold(
        &self,
        tab: u64,
        generation: u64,
        percent: Option<u8>,
    ) -> Result<(), String> {
        let handle = self.handle(tab, generation)?;
        self.on_runtime(async move { handle.set_compact_threshold(percent).await })
            .await
    }

    /// Compacts the agent's conversation as reaching its threshold would: now,
    /// or when its running turn ends.
    pub async fn compact_now(&self, tab: u64, generation: u64) -> Result<(), String> {
        let handle = self.handle(tab, generation)?;
        self.on_runtime(async move { handle.compact_now().await })
            .await
    }

    /// Asks the agent to refresh its session at a good stopping point; it gets that once it's idle.
    pub async fn ask_session_refresh(&self, tab: u64, generation: u64) -> Result<(), String> {
        let handle = self.handle(tab, generation)?;
        self.on_runtime(async move { handle.ask_session_refresh().await })
            .await
    }

    pub async fn answer_permission(
        &self,
        tab: u64,
        generation: u64,
        request_id: String,
        answer: PermissionAnswer,
    ) -> Result<(), String> {
        let handle = self.handle(tab, generation)?;
        let state = self.state.clone();
        self.on_runtime(async move {
            let result = handle.answer_permission(request_id.clone(), answer).await;
            if result.is_ok() {
                events::update(
                    &state,
                    tab,
                    generation,
                    ChatUpdate::PermissionRemoved { request_id },
                );
            }
            result
        })
        .await
    }
}

impl Drop for Agents {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn phase(state: &Store, owner: &Owner, phase: ChatPhase) {
    if let Some(tab) = owner.tab {
        events::update(state, tab, owner.generation, ChatUpdate::Phase { phase });
    }
}

async fn shutdown(inner: &Mutex<Inner>, state: &Store) -> Vec<String> {
    let (operations, waits) = {
        let mut inner = lock(inner);
        inner.closing = true;
        let operations = inner.operations.clone();
        let mut waits: Vec<_> = inner
            .deletions
            .values()
            .map(|done| done.subscribe())
            .collect();
        waits.extend(inner.owners.values().map(|owner| {
            if !*owner.done.borrow() {
                phase(state, owner, ChatPhase::Pausing);
                owner.pause.send_replace(true);
            }
            owner.done.subscribe()
        }));
        (operations, waits)
    };
    // A thread of its own, since this may run on the caller's executor rather than the registry's runtime.
    let (shut_down, creations) = oneshot::channel();
    std::thread::spawn(move || {
        operations.shut_down(None);
        let _ = shut_down.send(());
    });
    for mut done in waits {
        let _ = done.wait_for(|done| *done).await;
    }
    let _ = creations.await;
    std::mem::take(&mut lock(inner).shutdown_problems)
}

async fn run(
    inner: Arc<Mutex<Inner>>,
    state: Arc<Store>,
    log: Arc<Log>,
    key: Key,
    generation: u64,
    mut pause: watch::Receiver<bool>,
    mut launch: Launch,
) {
    // Before the space is opened, so that what is delivered to the agent meanwhile is written to it directly.
    let context = launch.context(&mut pause).await;
    if let Ok(Some(context)) = &context {
        lock(&inner).launch = Some(context.clone());
    }
    loop {
        let outcome = match context.clone() {
            Ok(Some(context)) => {
                run_session(&inner, &state, &log, &key, generation, &mut pause, context).await
            }
            Ok(None) => Ok(false),
            Err(error) => Err(error),
        };
        // The space asked for a new launch, which a pause since (the user's, or a hold's) leaves for its own end.
        let relaunching;
        {
            let mut inner = lock(&inner);
            let inner = &mut *inner;
            let Some(owner) = inner
                .owners
                .get_mut(&key)
                .filter(|o| o.run_id == generation)
            else {
                return;
            };
            owner.handle = None;
            owner.live = false;
            owner.launched_command = None;
            owner.agent_key = None;
            owner.memory = None;
            inner.changed.notify_one();
            relaunching = outcome == Ok(true) && !matches!(owner.paused, AgentPause::Held { .. });
            if let Err(error) = outcome {
                // The agent's chat says it, beside Retry, so it gets no error banner too; with no tab to say it, it
                // is reported.
                if owner.tab.is_some() {
                    log.write(Level::Error, &format!("{}: {error}", key.name));
                } else {
                    log.report_error(&format!("{}: {error}", key.name));
                }
                if inner.closing {
                    inner
                        .shutdown_problems
                        .push(format!("{}: {error}", key.name));
                }
                if let Some(tab) = owner.tab {
                    events::update(
                        &state,
                        tab,
                        owner.generation,
                        ChatUpdate::Failure { message: error },
                    );
                }
                phase(&state, owner, ChatPhase::Failed);
                owner.done.send_replace(true);
                return;
            }
            // A relaunch goes straight to its launch, with no Paused between.
            if !relaunching {
                phase(&state, owner, ChatPhase::Paused);
            }
        }
        if !relaunching
            && !global_pause::wait_for_release(&inner, &state, &key, generation, &mut pause).await
        {
            let inner = lock(&inner);
            if let Some(owner) = inner.owners.get(&key).filter(|o| o.run_id == generation) {
                owner.done.send_replace(true);
            }
            inner.changed.notify_one();
            return;
        }
        let mut inner = lock(&inner);
        let eligible = inner.owners.get(&key).is_some_and(|o| {
            o.run_id == generation
                && o.tab.is_some()
                && o.paused != AgentPause::ByUser
                && !*o.pause.borrow()
        });
        if !eligible || inner.closing {
            if let Some(owner) = inner
                .owners
                .get_mut(&key)
                .filter(|o| o.run_id == generation)
            {
                if relaunching {
                    phase(&state, owner, ChatPhase::Paused);
                }
                owner.done.send_replace(true);
            }
            inner.changed.notify_one();
            return;
        }
        inner.generation += 1;
        let next = inner.generation;
        let owner = inner.owners.get_mut(&key).expect("checked owner");
        owner.generation = next;
        owner.paused = global_pause::relaunched(&owner.paused);
        if let Some(tab) = owner.tab {
            let _ = state.dispatch_chat(ChatCommand::Start {
                tab,
                generation: next,
            });
        }
    }
}

async fn run_session(
    inner: &Arc<Mutex<Inner>>,
    state: &Arc<Store>,
    log: &Arc<Log>,
    key: &Key,
    generation: u64,
    pause: &mut watch::Receiver<bool>,
    context: LaunchContext,
) -> Result<bool, String> {
    let path = key.profile.clone();
    let name = key.name.clone();
    let (space, history) = tokio::task::spawn_blocking(move || {
        let space = Space::open(&path, &name)?;
        let history = space.history()?;
        Ok::<_, String>((space, history))
    })
    .await
    .map_err(|e| e.to_string())??;
    // From here on this task holds the agent's space, so it takes the agent's notifications.
    let (inbox, mut notified) = mpsc::unbounded_channel::<Notified>();
    if let Some(owner) = lock(inner).owners.get_mut(key) {
        owner.inbox = Some(inbox);
    }
    let mut space = space;
    let changes = state.subscribe_global_pause();
    let globally_paused =
        global_pause::check(inner.clone(), state.clone(), key.clone(), generation);
    publish(inner, state, key, generation, SpaceEvent::Restored(history));
    if let Some(owner) = lock(inner).owners.get_mut(key) {
        owner.command = Some(command::stored(&space, key, &context));
        command::show(state, owner, |_| {});
    }
    // What a launch that can't resume the conversation through a changed command can go back to.
    let resumes_from = if space.saved_session().has_conversation {
        space.changed_command()?
    } else {
        None
    };
    let launching = space.command().to_owned();
    // What it will launch with, shown before it launches, so a paused or held agent shows its effort too.
    if let (Ok(options), Ok(probe)) = (
        space.session_options(&context),
        space.own_probe_options(&context),
    ) {
        tokio::spawn(present_stored_effort(
            inner.clone(),
            state.clone(),
            key.clone(),
            generation,
            options,
            probe,
        ));
    }
    while globally_paused() && state.global_paused() && !*pause.borrow() {
        if let Some(owner) = lock(inner).owners.get(key) {
            phase(state, owner, ChatPhase::Paused);
        }
        tokio::select! {
            _ = pause.changed() => {},
            _ = changes.next_batch(32) => {},
            // Held before its launch: stored for the batch its launch delivers.
            Some((event, stored)) = notified.recv() => {
                let written = event.write(&mut space, log).map(|(value, summary)| {
                    if let Some(summary) = summary {
                        events::inbox(state, &key.profile, &key.name, summary);
                    }
                    value
                });
                let _ = stored.send(written);
            },
        }
    }
    if *pause.borrow() {
        return Ok(false);
    }
    // Paused until the user resumes it: shown Paused, never launched.
    if lock(inner).owners.get(key).is_some_and(|owner| {
        matches!(
            owner.paused,
            AgentPause::PausedAtOpen
                | AgentPause::Held {
                    keep_paused: true,
                    ..
                }
        )
    }) {
        return Ok(false);
    }
    if let Some(owner) = lock(inner).owners.get_mut(key) {
        owner.live = true;
        phase(state, owner, ChatPhase::Opening);
        set_pause(state, owner, AgentPause::None);
    }
    let run = lock(inner).run.clone();
    let mut context = context;
    let ipc_port = lock(inner).ipc_port;
    if let Some(port) = ipc_port {
        let agent_key = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        context
            .environment
            .insert(AGENT_KEY.into(), agent_key.clone());
        context
            .environment
            .insert("DEVORA_IPC_PORT".into(), port.to_string());
        let memory = (space.path().to_owned(), space.memory_budget()?);
        if let Some(owner) = lock(inner).owners.get_mut(key) {
            owner.agent_key = Some(agent_key);
            owner.memory = Some(memory);
        }
    }
    let mut running = match space
        .start_with_global_pause(&context, log.clone(), globally_paused, &run)
        .await
    {
        Ok(running) => running,
        Err(error) => {
            let profile = key.profile.clone();
            let name = key.name.clone();
            let restored = tokio::task::spawn_blocking(move || {
                Space::history_before(&profile, &name, None, 200)
            })
            .await;
            if let Ok(Ok(items)) = restored {
                publish(inner, state, key, generation, SpaceEvent::Restored(items));
            }
            // Only a Claude Code that ran and exited before it was ready can be a conversation it didn't find: a launch
            // that failed before it ran (a command gone since it was set) is shown as what it is.
            let Some(previous) = resumes_from.filter(|_| error.exited_before_ready) else {
                return Err(error.message);
            };
            if let Some(owner) = lock(inner).owners.get_mut(key) {
                command::show(state, owner, |shown| {
                    shown.resume_failed_from = Some(previous)
                });
            }
            return Err(format!(
                "This agent's conversation couldn't be resumed through “{launching}”: {}",
                error.message
            ));
        }
    };
    {
        let mut inner = lock(inner);
        let owner = inner.owners.get_mut(key).ok_or("agent owner disappeared")?;
        owner.handle = Some(running.handle());
        owner.launched_command = Some(launching);
        owner.offered = None;
    }
    // The model the user set the agent to in this run, as the space last said.
    let mut chosen = ChosenModel::default();
    // The effort the user set the agent to in this run, as the space last said.
    let mut chosen_effort: Option<ChosenEffort> = None;
    // The model the agent's replies come from, as the space last said.
    let mut active = ActiveModel {
        latest: None,
        fallback: None,
    };
    // The space ends its session for the next launch to take over (`SpaceEvent::Relaunching`).
    let mut relaunch = false;
    loop {
        if *pause.borrow() {
            log.write(
                Level::Info,
                &format!("{}: pausing, as its owner asked", key.name),
            );
            let result = running.pause().await;
            log.write(Level::Info, &format!("{}: its space paused", key.name));
            while let Some(event) = running.next_update().await {
                publish(inner, state, key, generation, event);
            }
            log.write(
                Level::Info,
                &format!("{}: its space's events ended", key.name),
            );
            note_forced_stop(inner, key, &result?);
            return Ok(false);
        }
        tokio::select! {
            biased;
            _ = pause.changed() => {},
            _ = changes.next_batch(32) => {
                global_pause::changed(inner.clone(), state.clone(), key.clone(), generation, running.handle());
            },
            Some((event, stored)) = notified.recv() => {
                let handle = running.handle();
                tokio::spawn(async move {
                    match event.hand(&handle).await {
                        // An actor that stopped before answering leaves `stored` unanswered, and the sender tries again.
                        Err(error) if devora_agent_space::actor_stopped(&error) => {}
                        outcome => { let _ = stored.send(outcome); }
                    }
                });
            },
            event = running.next_update() => {
                let Some(event) = event else {
                    log.write(Level::Info, &format!("{}: its space's events ended", key.name));
                    let _ = running.pause().await;
                    log.write(Level::Info, &format!("{}: its space paused", key.name));
                    return Ok(relaunch);
                };
                let failed = match &event { SpaceEvent::Session(SessionEvent::Failed(message)) => Some(message.clone()), _ => None };
                if let Some(error) = failed {
                    let _ = running.pause().await;
                    return Err(error);
                }
                let ready = matches!(&event, SpaceEvent::Session(SessionEvent::Ready { .. }));
                if let SpaceEvent::Session(SessionEvent::Ready { capabilities, resumed, .. }) = &event {
                    let mut inner = lock(inner);
                    let offered = devora_agent::models::decode(capabilities);
                    inner.models.logged(&key.profile, &offered);
                    if let Some(owner) = inner.owners.get_mut(key).filter(|o| o.run_id == generation) {
                        owner.offered = Some(offered);
                        let before = owner.plan.clone();
                        owner.plan.ready(plan::Account::of(capabilities), *resumed);
                        if owner.plan.spend.is_none() {
                            owner.plan.spend = spend(state, log, key);
                        }
                        let after = owner.plan.clone();
                        // The agents of the login it ran as before lose its windows too.
                        present_plans(&inner, state, |k, o| {
                            k == key || o.plan.shares_with(&after) || o.plan.shares_with(&before)
                        });
                    }
                }
                if let SpaceEvent::Session(SessionEvent::Message(Message::Known(KnownMessage::Result(result)))) = &event {
                    spent(inner, state, log, key, generation, result);
                }
                match event {
                    SpaceEvent::Model(model) => {
                        active = model;
                        present_model(inner, state, key, generation, &running, &active, &chosen, chosen_effort.as_ref());
                    }
                    SpaceEvent::ChosenEffort(effort) => {
                        chosen_effort = Some(effort);
                        present_model(inner, state, key, generation, &running, &active, &chosen, chosen_effort.as_ref());
                    }
                    SpaceEvent::ChosenModel(model) => {
                        chosen = model;
                        present_model(inner, state, key, generation, &running, &active, &chosen, chosen_effort.as_ref());
                    }
                    SpaceEvent::Instructions(shown) => {
                        instructions::rendered(inner, log, key, context.user_messages.as_ref(), shown.failure.as_deref());
                        publish(inner, state, key, generation, SpaceEvent::Instructions(shown));
                    }
                    SpaceEvent::Relaunching => relaunch = true,
                    SpaceEvent::Session(SessionEvent::ProtocolDrift(drift)) => {
                        report_drift(inner, log, key, generation, &context, &drift);
                        publish(inner, state, key, generation, SpaceEvent::Session(SessionEvent::ProtocolDrift(drift)));
                    }
                    SpaceEvent::Session(SessionEvent::PlanUsage(usage)) => {
                        let mut inner = lock(inner);
                        inner.plan_reports += 1;
                        let sequence = inner.plan_reports;
                        if let Some(owner) = inner.owners.get_mut(key).filter(|o| o.run_id == generation) {
                            owner.plan.reported(usage, sequence);
                        }
                        if let Some(owner) = inner.owners.get(key) {
                            present_plans(&inner, state, |k, o| k == key || o.plan.shares_with(&owner.plan));
                        }
                    }
                    SpaceEvent::MemoryBudget(budget) => {
                        if let Some((_, known)) = lock(inner).owners.get_mut(key).and_then(|owner| owner.memory.as_mut()) {
                            *known = budget;
                        }
                    }
                    event => publish(inner, state, key, generation, event),
                }
                // The list this launch was just offered names the model, and says whether it's the one set.
                if ready {
                    present_model(inner, state, key, generation, &running, &active, &chosen, chosen_effort.as_ref());
                }
            }
        }
    }
}

/// Shows `active` on the agent's tab, named and checked against the models its launch was offered, and the effort it's
/// set to, with the levels its model takes.
#[allow(clippy::too_many_arguments)]
fn present_model(
    inner: &Mutex<Inner>,
    state: &Store,
    key: &Key,
    run_id: u64,
    running: &RunningSpace,
    active: &ActiveModel,
    chosen: &ChosenModel,
    chosen_effort: Option<&ChosenEffort>,
) {
    let list = {
        let inner = lock(inner);
        let offered = inner
            .owners
            .get(key)
            .filter(|o| o.run_id == run_id)
            .and_then(|owner| owner.offered.clone());
        offered
            .zip(inner.launch.as_ref())
            .map(|(offered, context)| {
                inner
                    .models
                    .described(offered, &key.profile, &context.global_config)
            })
    };
    let model = events::model(active, chosen, running.launch_model(), list.as_ref());
    let effort = events::effort(
        chosen_effort,
        chosen.set_to.as_deref().unwrap_or(running.launch_model()),
        running.launch_effort(),
        list.as_ref(),
    );
    let inner = lock(inner);
    if let Some(owner) = inner.owners.get(key).filter(|o| o.run_id == run_id) {
        if let Some(tab) = owner.tab {
            events::update(state, tab, owner.generation, ChatUpdate::Model { model });
            events::update(state, tab, owner.generation, ChatUpdate::Effort { effort });
        }
    }
}

/// Shows the effort an agent not running yet will launch with (`options`), with the levels its model takes, from the
/// models its launch would be offered (asking Claude Code when that list isn't cached): a paused or held agent's widget
/// has it before any launch, and a running one's is replaced by `present_model` once it runs.
async fn present_stored_effort(
    inner: Arc<Mutex<Inner>>,
    state: Arc<Store>,
    key: Key,
    run_id: u64,
    options: devora_agent::session::SessionOptions,
    probe: devora_agent::session::SessionOptions,
) {
    let models = lock(&inner).models.clone();
    let list = models.offered(&key.profile, probe).await.ok();
    let effort = events::effort(
        None,
        &options.model,
        options.effort.as_deref(),
        list.as_ref(),
    );
    let inner = lock(&inner);
    if let Some(owner) = inner
        .owners
        .get(&key)
        .filter(|o| o.run_id == run_id && !o.live)
    {
        if let Some(tab) = owner.tab {
            events::update(&state, tab, owner.generation, ChatUpdate::Effort { effort });
        }
    }
}

/// Commits whether the user has the agent individually paused, so that a restore keeps it paused.
/// Sets why `owner` is paused, and shows it in its chat.
fn set_pause(state: &Store, owner: &mut Owner, pause: AgentPause) {
    owner.paused = pause.clone();
    if let Some(tab) = owner.tab {
        events::update(state, tab, owner.generation, ChatUpdate::Pause { pause });
    }
}

fn set_paused(state: &Store, key: &Key, paused: bool) -> Result<(), String> {
    state
        .dispatch(Command::SetAgentPaused {
            profile_path: key.profile.to_string_lossy().into_owned(),
            name: key.name.clone(),
            paused,
        })
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Asks the user, in the inbox, to report a protocol drift: once per problem in this app run, whichever agent hit it.
fn report_drift(
    inner: &Mutex<Inner>,
    log: &Log,
    key: &Key,
    run_id: u64,
    context: &LaunchContext,
    drift: &devora_agent::session::Drift,
) {
    let cli_version = {
        let mut inner = lock(inner);
        if !inner.drift_reports.insert(drift.key()) {
            return;
        }
        inner
            .owners
            .get(key)
            .filter(|owner| owner.run_id == run_id)
            .and_then(|owner| owner.offered.as_ref()?.cli_version.clone())
    };
    let version = if context.app_version.is_empty() {
        "unknown"
    } else {
        &context.app_version
    };
    let body = drift_report::body(drift, version, cli_version.as_deref());
    if let Err(error) =
        context
            .user_messages
            .post_from_devora(&key.profile, drift_report::SUBJECT, &body)
    {
        log.write(
            Level::Warn,
            &format!(
                "{}: couldn't ask the user to report a protocol drift: {error}",
                key.name
            ),
        );
    }
}

/// Shows the Plan widget of every agent `which` picks.
fn present_plans(inner: &Inner, state: &Store, which: impl Fn(&Key, &Owner) -> bool) {
    for (other_key, owner) in &inner.owners {
        if !which(other_key, owner) {
            continue;
        }
        if let Some(tab) = owner.tab {
            let others = inner
                .owners
                .iter()
                .filter(|(k, _)| *k != other_key)
                .map(|(_, o)| &o.plan);
            let plan = owner.plan.shown(others);
            events::update(state, tab, owner.generation, ChatUpdate::Plan { plan });
        }
    }
}

/// What the agent `key` and its profile's agents spent, as the ledger sums it today; logged and none when it can't.
fn spend(state: &Store, log: &Log, key: &Key) -> Option<devora_state::ChatSpend> {
    let day = crate::today()?;
    state
        .spend(&key.profile.to_string_lossy(), &key.name, &day)
        .inspect_err(|error| log.write(Level::Warn, &format!("{}: {error}", key.name)))
        .ok()
        .flatten()
}

/// Counts what `result` says the agent `key`'s session cost since the ledger last counted it, and shows the sums anew to every agent of its profile, whose "all agents" it changes.
fn spent(
    inner: &Mutex<Inner>,
    state: &Store,
    log: &Log,
    key: &Key,
    run_id: u64,
    result: &TurnResult,
) {
    let (Some(total_usd), Some(day)) = (result.total_cost_usd(), crate::today()) else {
        return;
    };
    // The write and the reads stay under the registry's lock, deliberately: a result racing a restart must not count against the next run, and the sums presented must include this one.
    let mut inner = lock(inner);
    let Some(owner) = inner.owners.get(key).filter(|o| o.run_id == run_id) else {
        return;
    };
    let report = devora_state::SpendReport {
        profile_path: key.profile.to_string_lossy().into_owned(),
        agent: key.name.clone(),
        session_id: result.session_id.clone(),
        total_usd,
        cost_basis: result.cost_basis().map(str::to_owned),
        resumed: owner.plan.resumed,
        day,
    };
    if let Err(error) = state.record_spend(&report) {
        log.write(Level::Warn, &format!("{}: {error}", key.name));
        return;
    }
    for (other_key, owner) in inner.owners.iter_mut() {
        if other_key.profile == key.profile {
            owner.plan.spend = spend(state, log, other_key);
        }
    }
    present_plans(&inner, state, |k, _| k.profile == key.profile);
}

/// A stop that had to kill Claude during shutdown is one of the shutdown's problems.
fn note_forced_stop(inner: &Mutex<Inner>, key: &Key, stop: &devora_agent::session::StopInfo) {
    let mut inner = lock(inner);
    if inner.closing && !stop.graceful {
        inner.shutdown_problems.push(format!(
            "{}: Claude didn't stop within the grace period and was terminated",
            key.name
        ));
    }
}

fn publish(inner: &Mutex<Inner>, state: &Store, key: &Key, run_id: u64, event: SpaceEvent) {
    if let SpaceEvent::Inbox(summary) = event {
        events::inbox(state, &key.profile, &key.name, summary);
        return;
    }
    let mut inner = lock(inner);
    if matches!(event, SpaceEvent::Session(SessionEvent::Exited { .. })) {
        inner.generation += 1;
        let generation = inner.generation;
        if let Some(owner) = inner.owners.get_mut(key).filter(|o| o.run_id == run_id) {
            if let Some(tab) = owner.tab {
                events::update(
                    state,
                    tab,
                    owner.generation,
                    ChatUpdate::Generation { generation },
                );
            }
            owner.generation = generation;
        }
    }
    if let Some(owner) = inner.owners.get(key).filter(|o| o.run_id == run_id) {
        if let Some(tab) = owner.tab {
            events::publish(state, tab, owner.generation, event);
        }
    }
}

/// What the user is told of a prompt whose agent's space stopped before answering it: whether it was sent decides what
/// they do next. The space's own words are for the code (`devora_agent_space::actor_stopped`); any other refusal stays as it
/// is.
fn stopped_send(error: String) -> String {
    if devora_agent_space::stopped_before_running(&error) {
        PROMPT_NOT_SENT.into()
    } else if devora_agent_space::actor_stopped(&error) {
        PROMPT_MAYBE_SENT.into()
    } else {
        error
    }
}

const PROMPT_NOT_SENT: &str =
    "This agent stopped before your prompt was sent. Send it again once the agent is running.";
const PROMPT_MAYBE_SENT: &str =
    "This agent stopped while sending your prompt, so your prompt may not have reached it. Check the chat before sending it again.";

#[cfg(test)]
mod tests {
    use super::*;

    // A prompt its space stopped before answering tells the user whether it was sent; other refusals reach them unchanged.
    // The space's own words, as `devora_agent_space::actor_stopped` knows them: a change there must show here.
    #[test]
    fn a_stopped_space_tells_the_user_whether_the_prompt_was_sent() {
        assert_eq!(stopped_send("agent space stopped".into()), PROMPT_NOT_SENT);
        assert_eq!(
            stopped_send("agent space stopped before recording the outcome".into()),
            PROMPT_MAYBE_SENT
        );
        let pausing = "This agent is pausing. It starts no new turn until it resumes.";
        assert_eq!(stopped_send(pausing.into()), pausing);
    }

    fn owner(generation: u64, pausing: bool) -> Owner {
        Owner {
            run_id: 1,
            tab: Some(7),
            generation,
            handle: None,
            pause: watch::channel(pausing).0,
            paused: AgentPause::None,
            done: watch::channel(false).0,
            live: true,
            offered: None,
            command: None,
            launched_command: None,
            inbox: None,
            agent_key: None,
            memory: None,
            plan: plan::AgentPlan::default(),
        }
    }

    fn admitted(
        closing: bool,
        owner: Option<&Owner>,
        generation: Option<u64>,
        guard: Guard,
    ) -> Result<(), String> {
        let key = Key {
            profile: PathBuf::from("/profile"),
            name: "Agent".into(),
        };
        admit(closing, owner.map(|owner| (&key, owner)), generation, guard).map(|_| ())
    }

    #[test]
    fn a_setter_reaches_the_agent_of_the_generation_it_saw() {
        let current = owner(3, false);
        for guard in [Guard::Open, Guard::Running] {
            assert_eq!(admitted(false, Some(&current), Some(3), guard), Ok(()));
            assert_eq!(
                admitted(false, Some(&current), None, guard),
                Ok(()),
                "a caller that saw no generation"
            );
        }
        assert_eq!(
            admitted(false, Some(&current), Some(2), Guard::Open),
            Err("agent generation is stale".into())
        );
        assert_eq!(
            admitted(false, Some(&current), Some(2), Guard::Running),
            Err("agent generation is stale or pausing".into())
        );
    }

    #[test]
    fn only_a_setter_that_needs_the_runtime_is_refused_while_the_agent_pauses() {
        let pausing = owner(3, true);
        assert_eq!(
            admitted(false, Some(&pausing), Some(3), Guard::Open),
            Ok(())
        );
        assert_eq!(
            admitted(false, Some(&pausing), Some(3), Guard::Running),
            Err("agent generation is stale or pausing".into())
        );
    }

    #[test]
    fn every_setter_says_so_while_the_agents_shut_down_or_when_the_agent_isnt_open() {
        let current = owner(3, false);
        for guard in [Guard::Open, Guard::Running] {
            assert_eq!(
                admitted(true, Some(&current), Some(3), guard),
                Err("agents are shutting down".into())
            );
            assert_eq!(
                admitted(true, None, Some(3), guard),
                Err("agents are shutting down".into())
            );
            assert_eq!(
                admitted(false, None, Some(3), guard),
                Err("agent is not open".into())
            );
        }
    }
}
