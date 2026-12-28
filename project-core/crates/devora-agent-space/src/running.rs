use crate::compaction::{Compaction, Context, Next, Progress, Step, COMPACTION_FAILED};
use crate::github::Posted;
use crate::github_identity::GitHubIdentity;
use crate::notifications::{Batch, Countdown, Notification};
use crate::restart_notice::{AppRun, RestartNotice, StoppedTask};
use crate::sources::{Clock, GitHubAccess, Report, Sources, Submitting, WallClock};
use crate::subscriptions::{self, Asked};
use crate::Space;
use devora_agent::protocol::{BackgroundTask, CommandState, KnownMessage, Message, System};
use devora_agent::session::tools::Call;
use devora_agent::session::{
    saved_model, saved_turn, PermissionAnswer, Resume, Session, SessionEvent, SessionHandle,
    SessionOptions, StopInfo, UsageSource,
};
use devora_agent::session::{stop_tree, LaunchFailure};
use devora_agent::transcript::{
    Delivery, SystemKind, Transcript, TranscriptChange, TranscriptItem,
};
use devora_app::log::{Level, Log};
use devora_platform::processes::SystemProcessTable;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

#[derive(Debug, Clone)]
pub enum SpaceEvent {
    Restored(Vec<TranscriptItem>),
    Transcript(TranscriptChange),
    Session(SessionEvent),
    /// How full the context is, whenever that changes.
    Context(Context),
    /// The model the agent's replies come from, at the start and whenever that changes.
    Model(ActiveModel),
    /// The model the user set the agent to in this run, whenever that or its telling changes.
    ChosenModel(ChosenModel),
    /// The effort the user set the agent to in this run, whenever that or its telling changes.
    ChosenEffort(ChosenEffort),
    /// What the agent's subscriptions and queue come to, at the start and whenever that changes: after a report, a
    /// command, a tool call, a batch, a change of the system's state, and when the first failing subscription becomes
    /// a Warning.
    Inbox(crate::inbox::InboxSummary),
    /// A turn the space sent itself: compaction's, the restart notice, or a batch of notifications.
    TurnStarted,
    /// The CLI answered the running turn, or exited during it. Results the CLI
    /// produces by itself (background work finishing, a resume) end nothing.
    TurnEnded,
    /// The CLI started a turn itself (`ActiveTurn::Agents`), as when a background task reports.
    AgentTurnStarted,
    /// The turn the CLI started itself ended. One a turn Devora sent joined becomes that turn, and ends as it does.
    AgentTurnEnded,
    /// The memory core's budget, as a compaction boundary just counted it (`crate::memory_core`), for the host that
    /// answers its hook.
    MemoryBudget(crate::memory_core::Budget),
    /// Whether a change to the agent's instructions waits for its next session, and why rendering them failed, at
    /// the start and whenever that changes (`crate::refresh`).
    Instructions(crate::refresh::InstructionsState),
    /// The session is ending so that the next launch takes over: a new session the agent asked for
    /// (`crate::session_refresh`), or a compaction that needs a process launched with the current instructions
    /// (`crate::refresh`). The host launches the agent again once it has stopped, unless it was paused meanwhile. A stop
    /// for a relaunch must send it: without it the host relaunches only when a hold is released, so the agent stays
    /// paused (a session refresh did, which tests that relaunch a space by hand can't show).
    Relaunching,
}

/// The model of the latest reply in the agent's own conversation (a full ID; none before one is known), and Claude
/// Code's sentence for the fallback it came from, while replies still come from that fallback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveModel {
    pub latest: Option<String>,
    pub fallback: Option<String>,
}

/// Tells the CLI the model the user set, off the pump, reporting the outcome back to it.
fn tell_model(
    runtime: SessionHandle,
    model: String,
    told: mpsc::UnboundedSender<(String, Result<Value, String>)>,
) {
    let telling = runtime.set_model(model.clone());
    tokio::spawn(async move {
        let outcome = telling.await;
        let _ = told.send((model, outcome));
    });
}

/// Tells the CLI the effort the user set, off the pump, reporting the outcome back to it.
fn tell_effort(
    runtime: SessionHandle,
    effort: Option<String>,
    told: mpsc::UnboundedSender<(Option<String>, Result<Value, String>)>,
) {
    let telling = runtime.set_effort(effort.clone());
    tokio::spawn(async move {
        let outcome = telling.await;
        let _ = told.send((effort, outcome));
    });
}

/// A reply in the agent's own conversation from a model (not one Claude Code made up), which a chosen model awaits.
fn is_reply(event: &SessionEvent) -> bool {
    match event {
        SessionEvent::Message(
            message @ Message::Known(KnownMessage::Assistant { message: turn, .. }),
        ) => {
            message.is_main_thread()
                && turn
                    .extra
                    .get("model")
                    .and_then(Value::as_str)
                    .is_some_and(devora_agent::protocol::is_model)
        }
        _ => false,
    }
}

/// A model the user set the agent to while it runs (`SpaceHandle::set_model`): what it is, whether a reply has come
/// since (until one has, the agent hasn't answered on it yet), and why its CLI didn't take it, if it didn't. A relaunch
/// starts with none: the stored model is then simply what the agent runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChosenModel {
    pub set_to: Option<String>,
    pub awaiting_reply: bool,
    pub not_taken: Option<String>,
}

/// An effort the user set the agent to while it runs (`SpaceHandle::set_effort`; none is Claude Code's default): whether
/// the CLI hasn't been told yet (a turn is running), and why it refused it, if it did. The CLI answers an effort it can't
/// apply with a success (it runs the nearest level the model takes), so a refusal is an error answer, such as from a CLI
/// that doesn't know the request. A relaunch starts with none: the stored effort is then what the agent runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChosenEffort {
    pub set_to: Option<String>,
    pub pending: bool,
    pub not_taken: Option<String>,
}

impl ActiveModel {
    fn of(transcript: &Transcript) -> Self {
        Self {
            latest: transcript.latest_model().map(str::to_owned),
            fallback: transcript.fallback_note().map(str::to_owned),
        }
    }
}

/// How long a pause waits for the agent's background tasks to stop, and a
/// stopped subagent's notification turn to end, before closing the CLI's input.
const PREPARE_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// How long a launch waits for a CLI left running by an earlier Devora to exit after `SIGKILL`.
const LEFT_RUNNING_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Observes the host-owned global hold at turn admission and turn boundaries.
/// The host callback may also record eligibility and publish hold status.
pub type GlobalPauseCheck = Arc<dyn Fn() -> bool + Send + Sync>;

enum Action {
    Turn {
        id: String,
        text: String,
    },
    RestartNotice {
        id: String,
        notice: RestartNotice,
    },
    /// A refreshed session's first turn (`crate::session_refresh`): the agent's handoff, with Devora's additions.
    Handoff {
        id: String,
        handoff: String,
        prompt: String,
    },
    /// A compaction step's turn (`compaction::Step::prompt`): Devora's, so its row is a system message, not the user's.
    Step {
        id: String,
        text: String,
    },
    Interrupt,
    Permission(String, PermissionAnswer),
    PauseAfterTurn,
    GlobalPauseChanged,
    /// The host is pausing the session, which interrupts a running turn: its result is a stop, not a failure.
    ExpectStop,
    /// The agent's own threshold, or none to follow the profile's.
    SetCompactThreshold(Option<u8>),
    SetCommand(String),
    /// The GitHub identity the agent acts as from now on (`crate::github_identity`; none: as the user).
    SetGitHubIdentity(Option<GitHubIdentity>),
    /// What the agent posted through its `gh`, for its polls to leave out.
    Posted(Posted),
    /// The token the agent's `gh` runs with for a repository (`owner/name`), or none to act as the user; `stale`
    /// mints it afresh, after GitHub refused the one before.
    GitHubToken {
        repo: String,
        stale: bool,
    },
    CompactNow,
    /// The host wrote what the agent's instructions are rendered from (`crate::refresh`).
    RefreshInstructions,
    ChangeSections(crate::sections::Change),
    /// What the agent's worktree of a knowledge base has of it (`crate::base_notice`).
    BaseChanged(crate::base_notice::BaseState),
    /// The model the agent runs from now on: stored, then told to the CLI between turns.
    SetModel(String),
    /// The effort the agent runs from now on (none is Claude Code's default): stored, then told to the CLI between turns.
    SetEffort(Option<String>),
    /// An event for the agent: queued, and its countdown started again.
    Notify(Notification),
    /// The user asks the agent to refresh its session (`SpaceHandle::ask_session_refresh`).
    AskSessionRefresh,
    /// The user's view of the agent's subscriptions and queue (`crate::inbox`), as JSON.
    Inbox,
    /// The user removed the subscription `id`, saying `message` to the agent if anything.
    RemoveSubscription {
        id: i64,
        message: Option<String>,
    },
    /// The user dropped the queued notification `id`.
    DropQueued(i64),
    /// The pump's own: a batch of the queued notifications, sent as the turn `id`.
    Batch {
        id: String,
        batch: Batch,
    },
}
struct Command {
    action: Action,
    reply: oneshot::Sender<Result<Value, String>>,
}

impl Action {
    /// A command that starts a turn, which the actor refuses while it is pausing.
    fn starts_turn(&self) -> bool {
        matches!(
            self,
            Action::Turn { .. } | Action::RestartNotice { .. } | Action::Handoff { .. }
        )
    }
}

/// The actor's commands: its channel, behind those it has already taken from it but not handled. The actor reads them
/// only through `next`, so that none is overtaken by a later one.
///
/// When the actor ends, it answers every command it still owns with `STOPPED` (the `Drop` below): none of them ran, which
/// tells the user a prompt wasn't sent, where a dropped reply (`STOPPED_UNANSWERED`) would say it may have been.
struct Commands {
    taken: std::collections::VecDeque<Command>,
    channel: mpsc::UnboundedReceiver<Command>,
    /// The user's prompts that met a turn Devora sent, unanswered until it ends, or until the whole compaction has (one
    /// read between its steps would be summarised away). The composer's Send is off during such a turn, so only a press
    /// in the instant before it went off lands here, and it goes as it would have a moment later. Handled then as if just
    /// sent, so a pause or a stop meanwhile refuses it, and the sender keeps its draft. A pause asked after it so wins over
    /// it, unlike a prompt still unread at the turn's end, which runs before the pause (`take_pause_at_turn_end`): both
    /// lose nothing.
    held: std::collections::VecDeque<Command>,
}

impl Drop for Commands {
    fn drop(&mut self) {
        // Closed first, so that a later send fails with `STOPPED` too.
        self.channel.close();
        let unread: Vec<Command> = std::iter::from_fn(|| self.channel.try_recv().ok()).collect();
        for command in self
            .held
            .drain(..)
            .chain(self.taken.drain(..))
            .chain(unread)
        {
            let _ = command.reply.send(Err(STOPPED.into()));
        }
    }
}

impl Commands {
    fn new(channel: mpsc::UnboundedReceiver<Command>) -> Self {
        Self {
            taken: Default::default(),
            channel,
            held: Default::default(),
        }
    }

    async fn next(&mut self) -> Option<Command> {
        match self.taken.pop_front() {
            Some(command) => Some(command),
            None => self.channel.recv().await,
        }
    }

    /// At a turn's end: the reply of a pause the user asked for before the actor read the turn's result, which applies
    /// at this boundary, as it would have had the actor read it first (its `select!` takes the session's events before
    /// commands, so a pause asked for in the turn's last instant is still queued). Only when no command that starts a
    /// turn is queued ahead of it: that turn was asked for first, so it runs, and the pause applies after it, as before.
    /// Every other command stays queued, in order.
    fn take_pause_at_turn_end(&mut self) -> Option<oneshot::Sender<Result<Value, String>>> {
        while let Ok(command) = self.channel.try_recv() {
            self.taken.push_back(command);
        }
        let mut index = None;
        for (at, command) in self.taken.iter().enumerate() {
            if command.action.starts_turn() {
                break;
            }
            if matches!(command.action, Action::PauseAfterTurn) {
                index = Some(at);
                break;
            }
        }
        self.taken.remove(index?).map(|command| command.reply)
    }
}
struct Completion {
    sequence: u64,
    /// A turn that failed to send never runs, so it never ends with a result.
    failed_turn: bool,
    result: Result<Value, String>,
    reply: oneshot::Sender<Result<Value, String>>,
}

const STOPPED: &str = "agent space stopped";
const STOPPED_UNANSWERED: &str = "agent space stopped before recording the outcome";

/// Whether `error` is a handle's word that its actor stopped before answering a command, so the command may not
/// have run: one that must not be lost goes to whoever holds the space next.
pub fn actor_stopped(error: &str) -> bool {
    error == STOPPED || error == STOPPED_UNANSWERED
}

/// Whether `error` is the word of an actor that stopped before a command ran: it never reached the actor, or the actor
/// ended before handling it. The rest of `actor_stopped`'s were handed on, and may have run.
pub fn stopped_before_running(error: &str) -> bool {
    error == STOPPED
}

/// Commands remain owned by the space actor after a caller abandons its wait.
/// Intentions commit before transport and outcomes commit before replies.
#[derive(Clone)]
pub struct SpaceHandle {
    runtime: SessionHandle,
    commands: mpsc::UnboundedSender<Command>,
}
impl SpaceHandle {
    async fn call(&self, action: Action) -> Result<Value, String> {
        let (reply, received) = oneshot::channel();
        self.commands
            .send(Command { action, reply })
            .map_err(|_| STOPPED)?;
        received.await.map_err(|_| STOPPED_UNANSWERED)?
    }
    /// Wake the shared boundary and report whether stopping has already begun.
    pub async fn global_pause_changed(&self) -> Result<bool, String> {
        self.call(Action::GlobalPauseChanged)
            .await?
            .as_bool()
            .ok_or_else(|| "invalid pause-boundary response".into())
    }

    pub async fn send_turn(&self, text: String) -> Result<(), String> {
        self.call(Action::Turn {
            id: uuid::Uuid::new_v4().to_string(),
            text,
        })
        .await
        .map(|_| ())
    }
    pub async fn interrupt(&self) -> Result<Value, String> {
        self.call(Action::Interrupt).await
    }
    pub async fn answer_permission(
        &self,
        id: String,
        answer: PermissionAnswer,
    ) -> Result<(), String> {
        self.call(Action::Permission(id, answer)).await.map(|_| ())
    }
    /// Sets the model the agent runs: stored with the agent at once, so its next launch uses it, and told to its CLI
    /// between turns (at once when idle, else when the running turn ends, one Devora sent or one the CLI started itself;
    /// a later change replaces one not yet told), since what the CLI does with one mid-turn hasn't been checked.
    pub async fn set_model(&self, model: String) -> Result<(), String> {
        self.call(Action::SetModel(model)).await.map(|_| ())
    }
    /// Sets the effort the agent runs (none is Claude Code's default), as `set_model` sets its model: stored at once, and
    /// told to its CLI between turns, a later change replacing one not yet told.
    pub async fn set_effort(&self, effort: Option<String>) -> Result<(), String> {
        self.call(Action::SetEffort(effort)).await.map(|_| ())
    }
    /// Queues `event` for the agent, which gets it in its next batch (`crate::notifications`): after the countdown this
    /// starts again, once the agent is idle.
    pub async fn notify(&self, event: Notification) -> Result<(), String> {
        self.call(Action::Notify(event)).await.map(|_| ())
    }
    /// Has the agent's notice of a knowledge base follow what its worktree has of it (`crate::base_notice`).
    pub async fn base_changed(&self, base: crate::base_notice::BaseState) -> Result<(), String> {
        self.call(Action::BaseChanged(base)).await.map(|_| ())
    }
    /// Asks the agent, for its user, to refresh its session at a good stopping point (`crate::session_refresh`): once,
    /// while an ask is still waiting for the agent's next batch.
    pub async fn ask_session_refresh(&self) -> Result<(), String> {
        self.call(Action::AskSessionRefresh).await.map(|_| ())
    }
    /// The agent's subscriptions and the notifications waiting for it, as the user sees them.
    pub async fn inbox(&self) -> Result<crate::inbox::Inbox, String> {
        serde_json::from_value(self.call(Action::Inbox).await?).map_err(|e| e.to_string())
    }
    /// Removes the agent's subscription `id` for the user: its task is stopped and waited for, then it leaves the
    /// table and the agent is told, with `message`, together.
    pub async fn remove_subscription(
        &self,
        id: i64,
        message: Option<String>,
    ) -> Result<(), String> {
        self.call(Action::RemoveSubscription { id, message })
            .await
            .map(|_| ())
    }
    /// Drops the notification `id` queued for the agent, for the user, unless a batch took it already.
    pub async fn drop_queued(&self, id: i64) -> Result<(), String> {
        self.call(Action::DropQueued(id)).await.map(|_| ())
    }
    pub async fn set_permission_mode(&self, mode: String) -> Result<Value, String> {
        self.runtime.set_permission_mode(mode).await
    }
    pub async fn answer_mcp(&self, request_id: String, response: Value) -> Result<(), String> {
        self.runtime.answer_mcp(request_id, response).await
    }
    /// Pauses the session, interrupting a running turn, whose result the transcript then shows as stopped. An actor
    /// that has already stopped can't be told, and has no turn running.
    pub async fn pause(&self) -> Result<StopInfo, String> {
        let _ = self.call(Action::ExpectStop).await;
        self.runtime.pause().await
    }
    /// Sets this agent's compaction threshold, or clears it to follow the
    /// profile's; committed before it applies, and checked when a turn ends.
    pub async fn set_compact_threshold(&self, percent: Option<u8>) -> Result<(), String> {
        if percent.is_some_and(|percent| {
            !devora_config::agent::COMPACT_THRESHOLD_RANGE.contains(&percent)
        }) {
            return Err(devora_config::agent::COMPACT_THRESHOLD_REFUSED.into());
        }
        self.call(Action::SetCompactThreshold(percent))
            .await
            .map(|_| ())
    }
    /// Stores the GitHub identity the agent acts as, which its polls use from the next one on.
    pub async fn set_github_identity(
        &self,
        identity: Option<GitHubIdentity>,
    ) -> Result<(), String> {
        self.call(Action::SetGitHubIdentity(identity))
            .await
            .map(|_| ())
    }
    /// Records what the agent posted through its `gh`.
    pub async fn posted(&self, posted: Posted) -> Result<(), String> {
        self.call(Action::Posted(posted)).await.map(|_| ())
    }
    /// The token the agent's `gh` runs with for `repo` (`owner/name`), or none when it acts as the user.
    pub async fn github_token(&self, repo: String, stale: bool) -> Result<Option<String>, String> {
        let token = self.call(Action::GitHubToken { repo, stale }).await?;
        Ok(token.as_str().map(str::to_owned))
    }
    /// Stores the Claude Code command the agent runs from its next launch on (`Space::set_command`); the running CLI
    /// keeps the one it was launched with.
    pub async fn set_command(&self, command: String) -> Result<(), String> {
        self.call(Action::SetCommand(command)).await.map(|_| ())
    }
    /// Renders the agent's instructions again, after the host wrote what they are rendered from (`crate::refresh`).
    pub async fn refresh_instructions(&self) -> Result<(), String> {
        self.call(Action::RefreshInstructions).await.map(|_| ())
    }
    /// Applies a change to the agent's prompt sections (`Space::change_sections`), and renders its instructions again
    /// when its links changed.
    pub async fn change_sections(&self, change: crate::sections::Change) -> Result<(), String> {
        self.call(Action::ChangeSections(change)).await.map(|_| ())
    }

    /// Compacts as reaching the threshold would: now with no turn running, else
    /// when the running turn ends.
    pub async fn compact_now(&self) -> Result<(), String> {
        self.call(Action::CompactNow).await.map(|_| ())
    }
    /// Lets the running turn finish, then pauses, with no compaction step after
    /// it; with no turn running, pauses at once. Queues immediately, and the
    /// returned future resolves once the agent has paused.
    pub fn pause_after_turn(
        &self,
    ) -> impl std::future::Future<Output = Result<(), String>> + Send + 'static {
        // Queue before returning so a following permission answer cannot overtake
        // this request. The actor owns it even if the completion wait is dropped.
        let (reply, received) = oneshot::channel();
        let queued = self
            .commands
            .send(Command {
                action: Action::PauseAfterTurn,
                reply,
            })
            .map_err(|_| STOPPED.to_owned());
        async move {
            queued?;
            received.await.map_err(|_| STOPPED_UNANSWERED)?.map(|_| ())
        }
    }
}

/// The actor owns the SQLite connection and OS lock through final persistence.
pub struct RunningSpace {
    handle: SpaceHandle,
    events: mpsc::UnboundedReceiver<SpaceEvent>,
    /// Ends with the stop the actor persisted, when it stopped the session itself.
    worker: Option<JoinHandle<Result<Option<StopInfo>, String>>>,
    program: PathBuf,
    settings: Value,
    model: String,
    effort: Option<String>,
}
impl RunningSpace {
    /// The file the CLI was launched from (`SessionOptions::program`): what the agent's Claude Code command ran.
    pub fn launch_program(&self) -> &Path {
        &self.program
    }
    pub fn handle(&self) -> SpaceHandle {
        self.handle.clone()
    }
    /// The settings the CLI was launched with (`SessionOptions::settings`): the host's, with the profile's model tiers.
    pub fn launch_settings(&self) -> &Value {
        &self.settings
    }
    /// The model the CLI was launched with (`SessionOptions::model`): what the agent is set to, an alias or a full ID.
    pub fn launch_model(&self) -> &str {
        &self.model
    }
    /// The effort the CLI was launched with (`SessionOptions::effort`); none leaves it to Claude Code.
    pub fn launch_effort(&self) -> Option<&str> {
        self.effort.as_deref()
    }
    pub async fn next_update(&mut self) -> Option<SpaceEvent> {
        self.events.recv().await
    }
    /// Compatibility for callers interested only in runtime lifecycle events.
    pub async fn next_event(&mut self) -> Option<SessionEvent> {
        while let Some(event) = self.next_update().await {
            if let SpaceEvent::Session(event) = event {
                return Some(event);
            }
        }
        None
    }
    /// A session the actor has already stopped (its own pause after a turn)
    /// can't be asked again, so it answers with the stop the actor recorded,
    /// graceful or forced.
    pub async fn pause(&mut self) -> Result<StopInfo, String> {
        let requested = self.handle.pause().await;
        let recorded = match self.worker.take() {
            Some(worker) => worker
                .await
                .map_err(|e| format!("agent space worker failed: {e}"))??,
            None => None,
        };
        requested.or_else(|error| recorded.ok_or(error))
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn start(
    mut space: Space,
    options: SessionOptions,
    mut compaction: Compaction,
    mut refresher: crate::refresh::Refresher,
    context: &crate::LaunchContext,
    log: Arc<Log>,
    globally_paused: GlobalPauseCheck,
    run: &AppRun,
) -> Result<RunningSpace, LaunchFailure> {
    let run = run.clone();
    let quiet = crate::notifications::quiet(&context.environment);
    let warn_after = crate::inbox::warn_after(&context.environment);
    let keychain = context.keychain.clone();
    let user_messages = context.user_messages.clone();
    let artifacts = context.artifacts.clone();
    let program = options.program.clone();
    let settings = options.settings.clone();
    let model = options.model.clone();
    let effort = options.effort.clone();
    let launch = options.clone();
    let launch_log = log.clone();
    let (mut space, mut transcript, history, notice) = tokio::task::spawn_blocking(move || {
        let mut transcript = space.db.fold(&space.resume.session_id)?;
        // A conversation stored before replies kept their model: Claude's saved session says which one answered last.
        // Failing to read it only leaves the model unknown until the next reply.
        if transcript.latest_model().is_none() && space.resume.has_conversation {
            match saved_model(&launch, &space.resume.session_id) {
                Ok(Some(model)) => transcript.continue_from(model),
                Ok(None) => {}
                Err(error) => launch_log.write(
                    Level::Warn,
                    &format!("could not read the model of the agent's latest reply: {error}"),
                ),
            }
        }
        let mut interrupted = transcript.interrupt(!space.resume.has_conversation);
        space.db.save_changes(None, &mut interrupted)?;
        transcript.release_completed();
        // A prompt still waiting when the last session ended without a word (Devora itself died) never reached the
        // agent: the CLI left behind is stopped below, and the resumed session doesn't get it.
        for sequence in space.db.waiting()? {
            space
                .db
                .set_delivery(sequence, Some(Delivery::NotDelivered))?;
        }
        let history = space.history()?;
        // A CLI an earlier Devora left running (it died without stopping it) would
        // write the same session as the one resumed now, forking it. Meanwhile it can't run tools, since its Judgess
        // callback can't be answered.
        if let Some(cli) = space.db.cli_process()? {
            match stop_tree(&SystemProcessTable, cli, LEFT_RUNNING_WAIT) {
                Ok(true) => launch_log.write(
                    Level::Warn,
                    &format!(
                        "stopped Claude Code (pid {}) that an earlier Devora left running",
                        cli.pid
                    ),
                ),
                Ok(false) => {}
                Err(error) => {
                    return Err(format!(
                        "Claude Code left running by an earlier Devora couldn't be stopped: {error}"
                    ))
                }
            }
            space.db.record_cli(None)?;
        }
        let (launched, stored) = space.db.launch_state()?;
        let attempt_saved = match stored.as_ref().and_then(|notice| notice.attempt.as_deref()) {
            Some(attempt) => {
                saved_turn(&launch, &space.resume.session_id, attempt).unwrap_or_else(|error| {
                    // Unknown counts as undelivered: a resend may repeat, but a notice is never lost.
                    launch_log.write(
                        Level::Warn,
                        &format!("restart notice delivery unknown: {error}"),
                    );
                    false
                })
            }
            None => false,
        };
        // A new session's handoff goes first and alone: the session the agent ended had nothing running in the
        // background, and the new one has had no time to start anything (`crate::session_refresh`).
        let notice = RestartNotice::at_launch(
            stored,
            attempt_saved,
            launched.as_deref() != Some(run.id()),
            space.resume.has_conversation,
        )
        .filter(|_| space.handoff.is_none());
        space.db.record_launch(run.id(), notice.as_ref())?;
        // A batch of notifications sent and never answered: Claude's saved session says whether the agent got it.
        for turn in space.db.sent_batches()? {
            let saved =
                saved_turn(&launch, &space.resume.session_id, &turn).unwrap_or_else(|error| {
                    // Unknown counts as undelivered: a batch may repeat, but an event is never lost.
                    launch_log.write(
                        Level::Warn,
                        &format!("notifications' delivery unknown: {error}"),
                    );
                    false
                });
            if saved {
                space.db.batch_delivered(&turn)?;
            } else {
                space.db.requeue_batch(&turn)?;
            }
        }
        Ok::<_, String>((space, transcript, history, notice))
    })
    .await
    .map_err(|e| e.to_string())??;
    // The agent's subscriptions run where its CLI does, with what it was launched with.
    let github = GitHubAccess {
        identity: Arc::new(std::sync::RwLock::new(space.db.github_identity()?)),
        posted: Arc::new(std::sync::Mutex::new(space.db.posted(WallClock.now())?)),
        keychain,
    };
    let (sources, reports, submissions) = Sources::new(
        space.path.clone(),
        options.environment.clone(),
        &space.identity.name,
        github,
        Arc::new(WallClock),
    );
    let started =
        match crate::check_command_version(&options, space.command(), &space.profile).await {
            Ok(()) => Session::launch(options, log.clone()).await,
            Err(error) => Err(error.into()),
        };
    let mut session = match started {
        Ok(session) => {
            let command = space.command().to_owned();
            space.db.record_launched_command(&command)?;
            session
        }
        Err(error) => {
            let change = transcript.system(SystemKind::Failure, &error.message, json!({}));
            space.db.save_changes(None, &mut [change])?;
            return Err(error);
        }
    };
    let (events, received) = mpsc::unbounded_channel();
    let _ = events.send(SpaceEvent::Restored(history));
    let (commands, received_commands) = mpsc::unbounded_channel();
    // Owed since a restart, the notice is the first turn admitted; a hold
    // refuses it as any turn, and it stays owed for the next launch.
    if let Some(notice) = notice {
        let (reply, _) = oneshot::channel();
        let _ = commands.send(Command {
            action: Action::RestartNotice {
                id: uuid::Uuid::new_v4().to_string(),
                notice,
            },
            reply,
        });
    }
    // A refreshed session starts from its handoff, after the notice.
    if let Some((handoff, prompt)) = space.handoff.take() {
        let (reply, _) = oneshot::channel();
        let _ = commands.send(Command {
            action: Action::Handoff {
                id: uuid::Uuid::new_v4().to_string(),
                handoff,
                prompt,
            },
            reply,
        });
    }
    // A compaction that waited for this launch, so that it applies the agent's current instructions.
    if space.db.take_compact_on_launch()? {
        let (reply, _) = oneshot::channel();
        let _ = commands.send(Command {
            action: Action::CompactNow,
            reply,
        });
    }
    let handle = SpaceHandle {
        runtime: session.handle(),
        commands,
    };
    let launch_model = model.clone();
    let worker = tokio::spawn(async move {
        let (mut reports, mut submissions) = (reports, submissions);
        let result = pump(
            &mut space,
            &mut session,
            &mut transcript,
            &mut compaction,
            &events,
            received_commands,
            globally_paused,
            &launch_model,
            quiet,
            warn_after,
            sources,
            &mut reports,
            &mut submissions,
            &log,
            user_messages.as_ref(),
            &artifacts,
            &mut refresher,
        )
        .await;
        // What a `submit_pr` opened that the pump never read: once the channel is closed, a late one finds no one
        // here and stores itself (`submit::orphaned`), and those already sent are handed over the same way.
        submissions.close();
        while let Ok(submitted) = submissions.try_recv() {
            if let Submitting::Submitted {
                outcome: Ok(opened),
                ..
            }
            | Submitting::Opened(opened) = submitted
            {
                tokio::spawn(crate::submit::orphaned(space.path.clone(), opened));
            }
        }
        if let Err(error) = &result {
            // The failure goes on as `SessionEvent::Failed`, to the space's owner, which shows it in the agent's chat or
            // reports it when there's no tab to: reporting it here too would raise a second banner.
            log.write(Level::Error, error);
            transcript.expect_stop();
            if let Ok(info) = session.pause().await {
                let _ = persist(
                    &mut space,
                    &mut transcript,
                    &SessionEvent::Stopped(info),
                    &events,
                );
            }
            // A transient write failure may have cleared during shutdown. Keep
            // the failure in history when storage can accept it again.
            let _ = persist(
                &mut space,
                &mut transcript,
                &SessionEvent::Failed(error.clone()),
                &events,
            );
            let _ = events.send(SpaceEvent::Session(SessionEvent::Failed(error.clone())));
        }
        result
    });
    Ok(RunningSpace {
        handle,
        events: received,
        worker: Some(worker),
        program,
        settings,
        model,
        effort,
    })
}

fn persist(
    space: &mut Space,
    transcript: &mut Transcript,
    event: &SessionEvent,
    events: &mpsc::UnboundedSender<SpaceEvent>,
) -> Result<(), String> {
    match event {
        SessionEvent::Spawned(cli) => space.db.record_cli(Some(cli))?,
        // A stop that had to end the agent's background work owes it the notice
        // to re-establish what it needs, at its next launch.
        SessionEvent::Stopped(info) => {
            space.db.record_cli(None)?;
            if !info.graceful || info.interrupted_turn {
                space.db.owe_notice(RestartNotice::after_stop())?;
            }
        }
        // It ended under Devora's watch, so there's nothing left to stop at the next launch.
        SessionEvent::Exited { .. } | SessionEvent::Failed(_) => space.db.record_cli(None)?,
        _ => {}
    }
    let resume = match event {
        SessionEvent::Ready {
            session_id,
            resumed,
            ..
        } => Some(Resume {
            session_id: session_id.clone(),
            has_conversation: *resumed,
        }),
        SessionEvent::Message(Message::Known(KnownMessage::Result(result))) => Some(Resume {
            session_id: result.session_id.clone(),
            has_conversation: true,
        }),
        SessionEvent::Stopped(info) => Some(Resume {
            session_id: info.session_id.clone(),
            has_conversation: info.has_conversation,
        }),
        SessionEvent::Failed(_)
        | SessionEvent::Exited {
            restarting: false, ..
        } => Some(space.resume.clone()),
        _ => None,
    };
    let mut changes = if matches!(
        event,
        SessionEvent::Exited { .. } | SessionEvent::Stopped(_) | SessionEvent::Failed(_)
    ) {
        transcript.interrupt(!resume.as_ref().unwrap_or(&space.resume).has_conversation)
    } else {
        vec![]
    };
    let model_before = ActiveModel::of(transcript);
    changes.extend(transcript.event(event));
    space.db.save_changes(resume.as_ref(), &mut changes)?;
    transcript.release_completed();
    if let Some(resume) = resume {
        space.resume = resume;
    }
    for change in changes {
        let _ = events.send(SpaceEvent::Transcript(change));
    }
    if ActiveModel::of(transcript) != model_before {
        let _ = events.send(SpaceEvent::Model(ActiveModel::of(transcript)));
    }
    Ok(())
}

/// Sends `command`'s turn or intention, its row committed first, and returns the row's sequence. A prompt that `joins`
/// a turn the agent's CLI started itself waits for the agent's next step, so its row says so from the start.
///
/// A turn the actor starts itself (the restart notice, a batch, a compaction step) publishes `SpaceEvent::TurnStarted`
/// before this publishes its row, so a chat never shows that row with no turn running, a state a sender takes for idle.
/// That order is safe when the turn fails: a failed send ends it (`Completion::failed_turn`), and an error returned here
/// ends the actor, whose registry then publishes the chat's failure, which ends its turn too.
fn begin(
    space: &mut Space,
    transcript: &mut Transcript,
    command: Command,
    joins: bool,
    runtime: SessionHandle,
    completions: mpsc::UnboundedSender<Completion>,
    events: &mpsc::UnboundedSender<SpaceEvent>,
) -> Result<u64, String> {
    let mut change = match &command.action {
        Action::Turn { text, .. } => {
            let submitted = transcript.submit(text.clone());
            match &submitted {
                TranscriptChange::Upsert { item } if joins => transcript
                    .set_delivery(item.sequence, Some(Delivery::Waiting))
                    .unwrap_or(submitted),
                _ => submitted,
            }
        }
        Action::RestartNotice { id, notice } => transcript.intention(
            SystemKind::RestartNotice,
            notice.row(),
            json!({"turn": id, "recovery": notice.recovery}),
        ),
        Action::Batch { id, batch } => {
            transcript.intention(SystemKind::Notifications, batch.row(), batch.detail(id))
        }
        Action::Step { id, text } => {
            transcript.intention(SystemKind::Compaction, text.clone(), json!({"turn": id}))
        }
        Action::Handoff {
            id,
            handoff,
            prompt,
        } => transcript.intention(
            SystemKind::SessionRefresh,
            crate::session_refresh::row(handoff),
            crate::session_refresh::detail(id, prompt),
        ),
        Action::Interrupt => transcript.intention(
            SystemKind::Interruption,
            "Interrupt requested".into(),
            json!({}),
        ),
        Action::PauseAfterTurn
        | Action::GlobalPauseChanged
        | Action::ExpectStop
        | Action::SetCompactThreshold(_)
        | Action::SetCommand(_)
        | Action::SetGitHubIdentity(_)
        | Action::Posted(_)
        | Action::GitHubToken { .. }
        | Action::CompactNow
        | Action::RefreshInstructions
        | Action::ChangeSections(_)
        | Action::BaseChanged(_)
        | Action::SetModel(_)
        | Action::SetEffort(_)
        | Action::Inbox
        | Action::RemoveSubscription { .. }
        | Action::DropQueued(_)
        | Action::Notify(_)
        | Action::AskSessionRefresh => return Err("the pump handles this action itself".into()),
        Action::Permission(id, answer) => {
            let (text, decision) = match answer {
                PermissionAnswer::Allow => ("Permission allow requested", json!({"kind":"allow"})),
                PermissionAnswer::Deny { message } => (
                    "Permission denial requested",
                    json!({"kind":"deny","message":message}),
                ),
                PermissionAnswer::AllowWithSuggestedRule => (
                    "Permission allow with suggested rule requested",
                    json!({"kind":"allow_with_suggested_rule"}),
                ),
            };
            transcript.intention(
                SystemKind::PermissionAnswer,
                text.into(),
                json!({"request_id":id,"answer":decision}),
            )
        }
    };
    let TranscriptChange::Upsert { item } = &change else {
        return Err("intention must be a whole item".into());
    };
    let sequence = item.sequence;
    let saved = match &command.action {
        Action::RestartNotice { id, notice } => space.db.save_notice_attempt(
            &mut change,
            &RestartNotice {
                attempt: Some(id.clone()),
                ..notice.clone()
            },
        ),
        Action::Batch { id, batch } => space.db.save_batch_attempt(&mut change, id, &batch.ids()),
        _ => space
            .db
            .save_changes(None, std::slice::from_mut(&mut change)),
    };
    if let Err(error) = saved {
        let _ = command.reply.send(Err(error.clone()));
        return Err(error);
    }
    let _ = events.send(SpaceEvent::Transcript(change));
    let turn = matches!(
        command.action,
        Action::Turn { .. }
            | Action::RestartNotice { .. }
            | Action::Handoff { .. }
            | Action::Batch { .. }
            | Action::Step { .. }
    );
    tokio::spawn(async move {
        let result = match command.action {
            Action::Turn { id, text } | Action::Step { id, text } => {
                runtime.send_turn(id, text).await.map(|_| Value::Null)
            }
            Action::RestartNotice { id, notice } => runtime
                .send_turn(id, notice.prompt())
                .await
                .map(|_| Value::Null),
            Action::Handoff { id, prompt, .. } => {
                runtime.send_turn(id, prompt).await.map(|_| Value::Null)
            }
            Action::Batch { id, batch } => runtime
                .send_turn(id, batch.prompt())
                .await
                .map(|_| Value::Null),
            Action::Interrupt => runtime.interrupt().await,
            Action::Permission(id, answer) => runtime
                .answer_permission(id, answer)
                .await
                .map(|_| Value::Null),
            Action::PauseAfterTurn
            | Action::GlobalPauseChanged
            | Action::ExpectStop
            | Action::SetCompactThreshold(_)
            | Action::SetCommand(_)
            | Action::SetGitHubIdentity(_)
            | Action::Posted(_)
            | Action::GitHubToken { .. }
            | Action::CompactNow
            | Action::RefreshInstructions
            | Action::ChangeSections(_)
            | Action::BaseChanged(_)
            | Action::SetModel(_)
            | Action::SetEffort(_)
            | Action::Inbox
            | Action::RemoveSubscription { .. }
            | Action::DropQueued(_)
            | Action::Notify(_)
            | Action::AskSessionRefresh => unreachable!("handled by the pump"),
        };
        let _ = completions.send(Completion {
            sequence,
            failed_turn: turn && result.is_err(),
            result,
            reply: command.reply,
        });
    });
    Ok(sequence)
}

/// Sets a user row's delivery and publishes the row: the fold's copy while the fold still holds it (so the row it
/// upserts when the send settles keeps it), else the stored row.
fn deliver(
    space: &mut Space,
    transcript: &mut Transcript,
    events: &mpsc::UnboundedSender<SpaceEvent>,
    sequence: u64,
    delivery: Option<Delivery>,
) -> Result<(), String> {
    let change = match transcript.set_delivery(sequence, delivery) {
        Some(mut change) => {
            space
                .db
                .save_changes(None, std::slice::from_mut(&mut change))?;
            change
        }
        None => match space.db.set_delivery(sequence, delivery)? {
            Some(item) => TranscriptChange::upsert(item),
            None => return Ok(()),
        },
    };
    let _ = events.send(SpaceEvent::Transcript(change));
    Ok(())
}

/// The turn the CLI is running, as the actor knows it: one Devora sent, or one the CLI started itself (when a background
/// task reports, it runs a notification turn of its own). Every "between turns" check (a pause's boundary, telling the
/// CLI a new model or effort, starting a compaction the user asked for) waits for either kind. The CLI's own is
/// published (`SpaceEvent::AgentTurnStarted`, `AgentTurnEnded`) for the chat to show it running (`Chat.agent_turn`).
///
/// How it moves (`observe`), so that it never sticks:
/// - none, then `init`: the CLI started a turn itself (`Agents`);
/// - `Agents`, then a turn Devora sends: that turn is now the one running (`Ours`), since the CLI folds a turn sent
///   during its own into it and answers it with one result (probed on the pinned CLI);
/// - `Agents` ends on any result (its own, or the interrupt's after Stop), or on the CLI exiting, stopping or failing;
/// - `Ours` ends on the result answering it, or on the CLI exiting (and on a failed send, `Completion::failed_turn`);
///   a result that answers no turn of Devora's passes it by. A failed send clears the turn even when it had joined the
///   CLI's own, which may still run: a failed send most likely means the CLI is gone, and its exit follows;
/// - another `init` while either runs changes nothing: the CLI sends one per turn, and a background task finishing
///   during Devora's turn is folded into it, with no `init` and no result of its own (probed on the pinned CLI).
#[derive(Clone, Debug, PartialEq, Eq)]
enum ActiveTurn {
    /// A turn Devora sent, by the ID the CLI answers it with.
    Ours(String),
    /// A turn the CLI started itself.
    Agents,
}

impl ActiveTurn {
    /// Folds `event` into the turn running, and returns the turn it ended, if any.
    fn observe(running: &mut Option<ActiveTurn>, event: &SessionEvent) -> Option<ActiveTurn> {
        let ends = match (running.as_ref()?, event) {
            (
                ActiveTurn::Ours(id),
                SessionEvent::Message(Message::Known(KnownMessage::Result(result))),
            ) => result.answers(id),
            (ActiveTurn::Ours(_), SessionEvent::Exited { .. }) => true,
            (
                ActiveTurn::Agents,
                SessionEvent::Message(Message::Known(KnownMessage::Result(_))),
            )
            | (
                ActiveTurn::Agents,
                SessionEvent::Exited { .. } | SessionEvent::Stopped(_) | SessionEvent::Failed(_),
            ) => true,
            _ => false,
        };
        if ends {
            running.take()
        } else {
            None
        }
    }

    /// Whether `event` starts a turn the CLI runs by itself, with none running.
    fn starts(running: &Option<ActiveTurn>, event: &SessionEvent) -> bool {
        running.is_none()
            && matches!(
                event,
                SessionEvent::Message(Message::Known(KnownMessage::System(System::Init { .. })))
            )
    }

    fn is_ours(running: &Option<ActiveTurn>) -> bool {
        matches!(running, Some(ActiveTurn::Ours(_)))
    }
}

/// A pause stopping the agent's background tasks before it closes the CLI's
/// input, so the CLI then exits by itself and the pause is only a pause.
/// A stopped subagent makes the CLI run a notification turn of its own, in
/// which the agent could start the work again, so that turn is interrupted, and
/// the input stays open until it has ended: once the input is closed nothing
/// can interrupt a turn. Past `deadline`, or when a task won't stop, the pause
/// goes ahead, and the worker's grace and forced stop are the fallback, so at
/// worst a pause takes `PREPARE_GRACE` plus the stop's own grace, about 10 s.
/// A process the agent daemonized isn't a task the CLI tracks, so it outlives
/// the pause (ADR-013).
struct Preparing {
    deadline: tokio::time::Instant,
    /// `stop_task` requests not answered yet.
    stops: usize,
    /// Stopped subagents whose notification turn hasn't ended yet. The CLI
    /// runs one per subagent, even when several are stopped at once and their
    /// turns are interrupted (probed on the pinned CLI); were it ever to
    /// batch them, the pause would only wait out `deadline`.
    agent_turns: usize,
    reply: oneshot::Sender<Result<Value, String>>,
}

impl Preparing {
    fn done(&self, background: &[BackgroundTask]) -> bool {
        self.stops == 0 && self.agent_turns == 0 && background.is_empty()
    }
}

#[allow(clippy::too_many_arguments)]
async fn pump(
    space: &mut Space,
    session: &mut Session,
    transcript: &mut Transcript,
    compaction: &mut Compaction,
    events: &mpsc::UnboundedSender<SpaceEvent>,
    commands: mpsc::UnboundedReceiver<Command>,
    globally_paused: GlobalPauseCheck,
    launch_model: &str,
    quiet: std::time::Duration,
    warn_after: u64,
    mut sources: Sources,
    reports: &mut mpsc::UnboundedReceiver<Report>,
    submissions: &mut mpsc::UnboundedReceiver<Submitting>,
    log: &Arc<Log>,
    user_messages: &dyn crate::user_messages::UserMessages,
    artifacts: &Arc<dyn crate::artifacts::Artifacts>,
    refresher: &mut crate::refresh::Refresher,
) -> Result<Option<StopInfo>, String> {
    // A stop's steps are logged, so one that never finishes names the step it's in.
    let stop_log = StopLog {
        log: log.clone(),
        name: space.identity.name.clone(),
    };
    let mut commands = Commands::new(commands);
    let (completed, mut completions) = mpsc::unbounded_channel::<Completion>();
    let mut pending = 0usize;
    // The turn running, Devora's or the CLI's own, which a pause waits for.
    let mut turn_running: Option<ActiveTurn> = None;
    // When the CLI's `init` opened the turn it started itself, which a stop's log names.
    let mut agents_turn_opened: Option<std::time::Instant> = None;
    // A model the user set this run, and one waiting for the running turn to end before the CLI is told.
    let mut chosen = ChosenModel::default();
    let mut untold: Option<String> = None;
    let (told, mut tellings) = mpsc::unbounded_channel::<(String, Result<Value, String>)>();
    // Likewise an effort the user set this run (none is Claude Code's default), and one waiting to be told.
    let mut chosen_effort: Option<ChosenEffort> = None;
    let mut untold_effort: Option<Option<String>> = None;
    let (told_effort, mut effort_tellings) =
        mpsc::unbounded_channel::<(Option<String>, Result<Value, String>)>();
    let mut stopping = false;
    let mut pause_after_turn: Option<oneshot::Sender<Result<Value, String>>> = None;
    // The threshold, before any usage arrives.
    let _ = events.send(SpaceEvent::Context(compaction.context()));
    // The model, before any reply: the one the stored conversation continues on, if known.
    let _ = events.send(SpaceEvent::Model(ActiveModel::of(transcript)));
    // The restart notice's turn, until its result delivers it.
    let mut notice_turn: Option<String> = None;
    // A refreshed session's first turn, until its result delivers it (`crate::session_refresh`).
    let mut handoff_turn: Option<String> = None;
    // The agent called `refresh_session`: its session ends with the running turn.
    let mut refresh_after_turn = false;
    // The stop after the running turn is for a relaunch (`SpaceEvent::Relaunching`).
    let mut relaunching = false;
    // The agent's background work, as the CLI last listed it.
    let mut background: Vec<BackgroundTask> = vec![];
    // The agent's artifact publishes, watched as each result comes (`crate::artifacts`), and whether a result that
    // names no artifact was logged: once a run, since the connector's shape may have changed.
    let mut publishing = crate::artifacts::Publishing::default();
    let mut unnamed_publish_logged = false;
    let mut preparing: Option<Preparing> = None;
    // The prompts sent into a turn the agent's CLI started itself that the agent hasn't got yet: their turn's ID, and
    // their row. Only those are marked; one sent otherwise reaches the agent at once (within milliseconds, probed).
    let mut waiting: std::collections::HashMap<String, u64> = Default::default();
    // A prompt sent while no turn was seen running, until the agent has it: the CLI may have started a turn of its own
    // just before (its `init` not read yet), which the prompt then joins and waits in like any other.
    let mut unstarted: Option<(String, u64)> = None;
    let (stop_sent, mut stops) = mpsc::unbounded_channel::<Result<Value, String>>();
    // When the queued notifications go out, once the agent is idle; none while nothing is queued. What a launch finds
    // queued goes out without a countdown, after the restart notice, whose command is already waiting.
    let mut countdown = Countdown::new(quiet);
    refresher.start(space, events)?;
    if !space.db.queued_notifications()?.is_empty() {
        countdown.queued(tokio::time::Instant::now());
    }
    // The batch of notifications out, until its turn ends: the turn's ID, and its row.
    let mut batch_turn: Option<(String, u64)> = None;
    // The agent's subscriptions run while it does: not for one held at its launch, which stops below.
    if !globally_paused() {
        for subscription in space.db.subscriptions()? {
            sources.start(subscription);
        }
    }
    // What the user's view of the agent's subscriptions and queue comes to (`crate::inbox`): looked at again after
    // anything that may have changed it (every command and report, a change in the system's state, and the time the
    // first failing subscription becomes a warning), which is two small reads; the read decides, and the summary is
    // published only when it changed.
    let mut inbox_changed = true;
    let mut inbox_shown: Option<crate::inbox::InboxSummary> = None;
    let mut warning_at: Option<tokio::time::Instant> = None;
    let mut system_changes = crate::inbox::system_changes();
    loop {
        if turn_running.is_none() && !stopping && (pause_after_turn.is_some() || globally_paused())
        {
            stopping = true;
            if relaunching {
                let _ = events.send(SpaceEvent::Relaunching);
            }
            sources.stop_all();
            stop_log.info(&format!(
                "pausing ({}), with {} background tasks to stop first",
                if pause_after_turn.is_some() {
                    "paused after its turn"
                } else {
                    "held"
                },
                background.len()
            ));
            compaction.reset();
            let _ = events.send(SpaceEvent::Context(compaction.context()));
            let reply = pause_after_turn
                .take()
                .unwrap_or_else(|| oneshot::channel().0);
            if background.is_empty() {
                pause(session.handle(), reply, stop_log.clone());
            } else {
                // Shells first: a stopped subagent starts a turn, which is cut short.
                let mut tasks = background.clone();
                tasks.sort_by_key(|task| task.task_type == "local_agent");
                // Owed before anything stops, so a crash mid-pause still tells the agent.
                space.db.owe_notice(RestartNotice::after_pause(
                    tasks
                        .iter()
                        .map(|task| StoppedTask {
                            task_type: task.task_type.clone(),
                            description: task.description.clone(),
                        })
                        .collect(),
                ))?;
                for task in &tasks {
                    let runtime = session.handle();
                    let sent = stop_sent.clone();
                    let id = task.task_id.clone();
                    tokio::spawn(async move {
                        let _ = sent.send(runtime.stop_task(id).await);
                    });
                }
                preparing = Some(Preparing {
                    deadline: tokio::time::Instant::now() + PREPARE_GRACE,
                    stops: tasks.len(),
                    agent_turns: tasks
                        .iter()
                        .filter(|task| task.task_type == "local_agent")
                        .count(),
                    reply,
                });
            }
        }
        if !commands.held.is_empty()
            && !ActiveTurn::is_ours(&turn_running)
            && compaction.context().progress != Progress::Underway
        {
            while let Some(command) = commands.held.pop_back() {
                commands.taken.push_front(command);
            }
        }
        if preparing
            .as_ref()
            .is_some_and(|prepared| prepared.done(&background))
        {
            pause(
                session.handle(),
                preparing.take().expect("checked").reply,
                stop_log.clone(),
            );
        }
        if std::mem::take(&mut inbox_changed) {
            let marks = sources.marks();
            match crate::inbox::read(&space.db, &marks, warn_after) {
                Ok(inbox) => {
                    let summary = inbox.summary();
                    if inbox_shown != Some(summary) {
                        inbox_shown = Some(summary);
                        let _ = events.send(SpaceEvent::Inbox(summary));
                    }
                    let system = crate::inbox::system_state();
                    warning_at = (system.online && system.attended)
                        .then(|| {
                            crate::inbox::next_warning(
                                &inbox,
                                &marks,
                                crate::inbox::attended_now(),
                                warn_after,
                            )
                        })
                        .flatten()
                        .map(|ms| {
                            tokio::time::Instant::now() + std::time::Duration::from_millis(ms)
                        });
                }
                Err(error) => log.write(
                    Level::Warn,
                    &format!(
                        "{}: its inbox couldn't be read: {error}",
                        space.identity.name
                    ),
                ),
            }
        }
        let deadline = preparing.as_ref().map(|prepared| prepared.deadline);
        // A pause or a hold has already turned an idle agent to stopping, above.
        let deliverable = countdown.due().is_some()
            && turn_running.is_none()
            && !stopping
            && compaction.context().progress == Progress::Idle;
        // In this order: the session's events before commands, so that a turn that just ended counts as ended when the
        // next command is handled (a Turn sent as one ends isn't refused as "already running"). A pause queued meanwhile
        // still applies at that turn's end (`Commands::take_pause_at_turn_end`).
        tokio::select! {
            biased;
            _ = events.closed() => {
                stop_log.info("pausing, since the space's owner went away");
                transcript.expect_stop();
                let pause = session.pause().await;
                let mut stopped = None;
                while let Some(event) = session.next_event().await {
                    if let SessionEvent::Stopped(info) = &event { stopped = Some(info.clone()); }
                    persist(space,transcript,&event,events)?;
                }
                while pending > 0 {
                    if let Some(completion) = completions.recv().await {
                        finish(space,transcript,events,completion)?;
                        pending -= 1;
                    }
                }
                return match stopped { Some(info) => Ok(Some(info)), None => pause.map(Some) };
            }
            stopped = stops.recv(), if preparing.is_some() => {
                let prepared = preparing.as_mut().expect("checked");
                prepared.stops -= 1;
                if let Some(Err(error)) = stopped {
                    // A task that won't stop leaves the pause to the worker's grace and forced stop.
                    space.db.owe_notice(RestartNotice::after_stop())?;
                    let _ = events.send(SpaceEvent::Session(SessionEvent::Warning(format!("couldn't stop a background task: {error}"))));
                    pause(session.handle(), preparing.take().expect("checked").reply, stop_log.clone());
                }
            }
            _ = tokio::time::sleep_until(deadline.unwrap_or_else(tokio::time::Instant::now)), if deadline.is_some() => {
                pause(session.handle(), preparing.take().expect("checked").reply, stop_log.clone());
            }
            Some((model, outcome)) = tellings.recv() => {
                // Only the latest choice's telling counts; an older one's outcome is moot.
                if chosen.set_to.as_deref() == Some(model.as_str()) {
                    chosen.not_taken = outcome.err();
                    // A refused model never replies: the agent goes on with the one it had.
                    if chosen.not_taken.is_some() {
                        chosen.awaiting_reply = false;
                    }
                    let _ = events.send(SpaceEvent::ChosenModel(chosen.clone()));
                }
            }
            Some((effort, outcome)) = effort_tellings.recv() => {
                // Only the latest choice's telling counts.
                if let Some(chosen) = chosen_effort.as_mut().filter(|chosen| chosen.set_to == effort) {
                    chosen.pending = false;
                    chosen.not_taken = outcome.err();
                    let _ = events.send(SpaceEvent::ChosenEffort(chosen.clone()));
                }
            }
            completion = completions.recv(), if pending > 0 => {
                if let Some(completion) = completion {
                    // A send the CLI never took leaves no waiting row: its row says why it failed.
                    if completion.failed_turn {
                        unstarted.take_if(|(_, sequence)| *sequence == completion.sequence);
                        if let Some(id) = waiting.iter().find(|(_, sequence)| **sequence == completion.sequence).map(|(id, _)| id.clone()) {
                            waiting.remove(&id);
                            deliver(space,transcript,events,completion.sequence,None)?;
                        }
                    }
                    // A batch the CLI never took goes back in the queue.
                    if completion.failed_turn {
                        if let Some((id, _)) = batch_turn.take_if(|(_, sequence)| *sequence == completion.sequence) {
                            space.db.requeue_batch(&id)?;
                            inbox_changed = true;
                            countdown.again(tokio::time::Instant::now());
                        }
                    }
                    if completion.failed_turn && ActiveTurn::is_ours(&turn_running) {
                        turn_running = None;
                        // No result will end it: the restart notice and a compaction step have no other end, and the
                        // chat ends a turn only on the space's word.
                        let _ = events.send(SpaceEvent::TurnEnded);
                    }
                    finish(space,transcript,events,completion)?;
                    pending -= 1;
                }
            }
            event = session.next_event() => {
                let Some(event) = event else { return Ok(None); };
                // Read before `persist`, whose result row spends it.
                let stopped = transcript.stop_expected();
                persist(space,transcript,&event,events)?;
                // A compaction boundary, Devora's or the CLI's own: the memory core's budget is counted here. A count
                // that can't be stored is logged rather than ending the session: the agent works on without it.
                if matches!(event, SessionEvent::Compacted(_)) {
                    match crate::memory_core::at_boundary(space, user_messages, log) {
                        Ok(budget) => { let _ = events.send(SpaceEvent::MemoryBudget(budget)); }
                        Err(error) => log.write(Level::Warn, &format!("{}: couldn't count its memory core's budget: {error}", space.identity.name)),
                    }
                }
                if chosen.awaiting_reply && untold.is_none() && is_reply(&event) {
                    chosen.awaiting_reply = false;
                    let _ = events.send(SpaceEvent::ChosenModel(chosen.clone()));
                }
                if let SessionEvent::Message(message) = &event {
                    for finished in publishing.seen(message) {
                        match finished {
                            Ok(published) => {
                                if let Err(error) = artifacts.published(&space.profile, &space.identity.name, &published) {
                                    log.write(Level::Warn, &format!("{}: couldn't watch the artifact it published: {error}", space.identity.name));
                                }
                            }
                            Err(tool) if !unnamed_publish_logged => {
                                unnamed_publish_logged = true;
                                log.write(Level::Warn, &format!("{}: {tool}'s result names no artifact, so what it published isn't watched", space.identity.name));
                            }
                            Err(_) => {}
                        }
                    }
                }
                // A call of one of Devora's tools, which this actor answers: they act on the agent's subscriptions.
                if let SessionEvent::McpRequested { request_id, server_name, message } = &event {
                    if let Some(call) = Call::read(server_name, message) {
                        match (call.tool.as_str(), crate::submit::Submission::read(&call.arguments, &space.path)) {
                            // They run apart, since a read or a reply runs Claude Code for a few seconds.
                            ("watch_artifact" | "unwatch_artifact" | "reply_to_comment", _) => {
                                let (artifacts, profile, name) = (artifacts.clone(), space.profile.clone(), space.identity.name.clone());
                                let (runtime, request_id, call) = (session.handle(), request_id.clone(), call.clone());
                                tokio::spawn(async move {
                                    let outcome = crate::artifacts::called(artifacts.as_ref(), &profile, &name, &call.tool, &call.arguments).await;
                                    let _ = runtime.answer_mcp(request_id, call.answer(outcome)).await;
                                });
                            }
                            // It runs apart, and is answered once it has (`Report::Submitted`).
                            ("submit_pr", Ok(submission)) => sources.submit(request_id.clone(), call, submission),
                            ("refresh_session", _) => {
                                let outcome = crate::session_refresh::asked(&call.arguments, &background, stopping)
                                    .and_then(|handoff| {
                                        space.db.set_refresh_handoff(Some(&handoff))?;
                                        refresh_after_turn = true;
                                        Ok(crate::session_refresh::ANSWERED.to_owned())
                                    });
                                let answer = call.answer(outcome);
                                let (runtime, request_id) = (session.handle(), request_id.clone());
                                tokio::spawn(async move { let _ = runtime.answer_mcp(request_id, answer).await; });
                            }
                            (tool, refused) => {
                                let outcome = match (tool, refused) {
                                    ("submit_pr", Err(refused)) => Err(refused),
                                    _ => {
                                        inbox_changed = true;
                                        called(space, &mut sources, &call, stopping, user_messages)
                                    }
                                };
                                let answer = call.answer(outcome);
                                let (runtime, request_id) = (session.handle(), request_id.clone());
                                tokio::spawn(async move { let _ = runtime.answer_mcp(request_id, answer).await; });
                            }
                        }
                    }
                }
                if let SessionEvent::Message(Message::Known(KnownMessage::System(System::BackgroundTasksChanged { tasks, .. }))) = &event {
                    background = tasks.clone();
                }
                if let Some(prepared) = preparing.as_mut().filter(|prepared| prepared.agent_turns > 0) {
                    match &event {
                        // A stopped subagent's notification turn starting: the agent mustn't act on it.
                        SessionEvent::Message(Message::Known(KnownMessage::System(System::Init { .. }))) => {
                            transcript.expect_stop();
                            let runtime = session.handle();
                            tokio::spawn(async move { let _ = runtime.interrupt().await; });
                        }
                        // Its result names no turn of ours.
                        SessionEvent::Message(Message::Known(KnownMessage::Result(_))) if !ActiveTurn::is_ours(&turn_running) => {
                            prepared.agent_turns -= 1;
                        }
                        _ => {}
                    }
                }
                // A waiting prompt the agent got is delivered; one the CLI withdrew, or one whose session ended first (a
                // crash: the resumed session never gets it, probed), never will be.
                match &event {
                    SessionEvent::Message(Message::Known(KnownMessage::CommandLifecycle { command_uuid, state, .. })) => {
                        unstarted.take_if(|(id, _)| id == command_uuid);
                        let delivery = match state {
                            CommandState::Started | CommandState::Completed => Some(None),
                            CommandState::Cancelled => Some(Some(Delivery::NotDelivered)),
                            CommandState::Queued | CommandState::Other => None,
                        };
                        if let Some(delivery) = delivery {
                            if let Some(sequence) = waiting.remove(command_uuid) {
                                deliver(space,transcript,events,sequence,delivery)?;
                            }
                        }
                    }
                    // The agent's own turn started before the prompt sent into it was read: an idle CLI starts the
                    // prompt's turn ("started") before its `init`.
                    SessionEvent::Message(Message::Known(KnownMessage::System(System::Init { .. }))) => {
                        if let Some((id, sequence)) = unstarted.take() {
                            waiting.insert(id, sequence);
                            deliver(space,transcript,events,sequence,Some(Delivery::Waiting))?;
                        }
                    }
                    SessionEvent::Exited { .. } | SessionEvent::Stopped(_) | SessionEvent::Failed(_) => {
                        unstarted = None;
                        for (_, sequence) in std::mem::take(&mut waiting) {
                            deliver(space,transcript,events,sequence,Some(Delivery::NotDelivered))?;
                        }
                    }
                    _ => {}
                }
                let terminal = matches!(event,SessionEvent::Stopped(_) | SessionEvent::Failed(_));
                let stop = match &event { SessionEvent::Stopped(info) => Some(info.clone()), _ => None };
                // A crash ends the turn too; recovery resumes without it.
                let finished = ActiveTurn::observe(&mut turn_running, &event);
                let agent_turn_started = ActiveTurn::starts(&turn_running, &event);
                if agent_turn_started {
                    turn_running = Some(ActiveTurn::Agents);
                    agents_turn_opened = Some(std::time::Instant::now());
                }
                let ended = matches!(finished, Some(ActiveTurn::Ours(_)));
                if let Some(ActiveTurn::Ours(turn)) = &finished {
                    if let Some((id, _)) = batch_turn.take_if(|(id, _)| id == turn) {
                        // Its result means the CLI took the batch. The CLI's exit leaves that unknown, and the agent's
                        // next launch may be far off, so its events go again, marked.
                        let delivered = matches!(event, SessionEvent::Message(Message::Known(KnownMessage::Result(_))));
                        if delivered {
                            space.db.batch_delivered(&id)?;
                            inbox_changed = true;
                        } else {
                            space.db.requeue_batch(&id)?;
                            inbox_changed = true;
                        }
                        // The rest of a long backlog follows at once, and events queued again after the countdown.
                        if !space.db.queued_notifications()?.is_empty() {
                            let now = tokio::time::Instant::now();
                            if delivered { countdown.queued(now) } else { countdown.again(now) }
                        }
                    }
                }
                if matches!(event, SessionEvent::Compacted(_)) {
                    refresher.compacted(space, events)?;
                }
                let next = compact(compaction,&event,finished.as_ref(),stopped,events);
                let failed = matches!(next, Some(Next::CompactionFailed));
                let mut step = match next { Some(Next::Send(step)) => Some(step), _ => None };
                if ended {
                    // Only its own result delivers the notice; a crash leaves the attempt for the next launch to check.
                    if let SessionEvent::Message(Message::Known(KnownMessage::Result(result))) = &event {
                        if let Some(id) = notice_turn.take_if(|id| result.answers(id)) {
                            space.db.notice_delivered(&id)?;
                        }
                        if handoff_turn.take_if(|id| result.answers(id)).is_some() {
                            space.db.set_refresh_handoff(None)?;
                        }
                    }
                }
                // A spawn is the space's own bookkeeping (the CLI it records), not the host's.
                if !matches!(event, SessionEvent::Spawned(_)) { let _ = events.send(SpaceEvent::Session(event)); }
                if ended { let _ = events.send(SpaceEvent::TurnEnded); }
                if matches!(finished, Some(ActiveTurn::Agents)) { let _ = events.send(SpaceEvent::AgentTurnEnded); }
                if agent_turn_started { let _ = events.send(SpaceEvent::AgentTurnStarted); }
                if let Some(model) = untold.take_if(|_| finished.is_some()) {
                    tell_model(session.handle(), model, told.clone());
                }
                if let Some(effort) = untold_effort.take_if(|_| finished.is_some()) {
                    tell_effort(session.handle(), effort, told_effort.clone());
                }
                if finished.is_some() && !stopping && refresher.refresh(space, log, events)? {
                    countdown.event(tokio::time::Instant::now());
                    inbox_changed = true;
                }
                if finished.is_some() {
                    if let Some(reply) = commands.take_pause_at_turn_end() {
                        stop_log.asked("asked to pause after its turn", stopping, &turn_running, agents_turn_opened, &notice_turn);
                        pause_after_turn = Some(reply);
                    }
                }
                if finished.is_some() && refresh_after_turn {
                    // The session the agent ended stops as a pause does; the registry launches the new one.
                    relaunching = true;
                    pause_after_turn.get_or_insert_with(|| oneshot::channel().0);
                }
                if finished.is_some() && (pause_after_turn.is_some() || globally_paused()) {
                    // Every pause reason uses the same boundary before compaction.
                    step = None;
                    compaction.reset();
                    let _ = events.send(SpaceEvent::Context(compaction.context()));
                }
                if failed {
                    announce(space,transcript,SystemKind::Failure,COMPACTION_FAILED.into(),events)?;
                }
                if let Some(step) = step {
                    if matches!(step, Step::Sweep(_)) && refresher.stale(space) {
                        relaunch_to_compact(space,transcript,compaction,events,&mut pause_after_turn,&mut relaunching)?;
                    } else {
                        turn_running = Some(ActiveTurn::Ours(send_step(space,transcript,compaction,&step,session.handle(),completed.clone(),events)?));
                        pending += 1;
                    }
                }
                if terminal {
                    if let Some(reply) = pause_after_turn.take() {
                        let _ = reply.send(Ok(Value::Null));
                    }
                    while pending > 0 {
                        if let Some(completion) = completions.recv().await {
                            finish(space,transcript,events,completion)?;
                            pending -= 1;
                        }
                    }
                    stop_log.info("the space's actor stopped");
                    return Ok(stop);
                }
            }
            command = commands.next() => {
                inbox_changed = true;
                match command {
                    Some(Command { action: Action::PauseAfterTurn, reply }) => {
                        stop_log.asked("asked to pause after its turn", stopping, &turn_running, agents_turn_opened, &notice_turn);
                        pause_after_turn = Some(reply);
                    }
                    Some(Command { action: Action::GlobalPauseChanged, reply }) => {
                        if globally_paused() {
                            stop_log.asked("held", stopping, &turn_running, agents_turn_opened, &notice_turn);
                        }
                        let _ = reply.send(Ok(Value::Bool(stopping)));
                    }
                    Some(Command { action: Action::ExpectStop, reply }) => {
                        transcript.expect_stop();
                        let _ = reply.send(Ok(Value::Null));
                    }
                    Some(Command { action: Action::SetCompactThreshold(percent), reply }) => {
                        let outcome = space.db.set_compact_threshold(percent).map(|()| {
                            compaction.set_threshold(percent);
                            let _ = events.send(SpaceEvent::Context(compaction.context()));
                            Value::Null
                        });
                        let _ = reply.send(outcome);
                    }
                    Some(Command { action: Action::SetCommand(command), reply }) => {
                        let _ = reply.send(space.set_command(&command).map(|()| Value::Null));
                    }
                    Some(Command { action: Action::SetGitHubIdentity(identity), reply }) => {
                        let outcome = space.db.set_github_identity(identity.as_ref()).map(|()| {
                            sources.set_github_identity(identity);
                            Value::Null
                        });
                        let _ = reply.send(outcome);
                    }
                    Some(Command { action: Action::GitHubToken { repo, stale }, reply }) => {
                        let token = sources.github_token(repo, stale);
                        tokio::spawn(async move {
                            let _ = reply.send(token.await.map(|token| token.map_or(Value::Null, Value::String)));
                        });
                    }
                    Some(Command { action: Action::Inbox, reply }) => {
                        let outcome = crate::inbox::read(&space.db, &sources.marks(), warn_after)
                            .and_then(|inbox| serde_json::to_value(inbox).map_err(|e| e.to_string()));
                        let _ = reply.send(outcome);
                    }
                    Some(Command { action: Action::RemoveSubscription { id, message }, reply }) => {
                        if !sources.stop_and_wait(id).await {
                            log.write(Level::Warn, &format!("{}: subscription #{id}'s task didn't end in time; its late reports are dropped", space.identity.name));
                        }
                        let outcome = crate::inbox::remove(&mut space.db, id, message.as_deref());
                        if outcome.is_ok() {
                            countdown.event(tokio::time::Instant::now());
                        }
                        let _ = reply.send(outcome.map(|()| Value::Null));
                    }
                    Some(Command { action: Action::DropQueued(id), reply }) => {
                        let outcome = crate::inbox::drop_queued(&mut space.db, id, &space.identity.name, log);
                        let _ = reply.send(outcome.map(|()| Value::Null));
                    }
                    Some(Command { action: Action::Posted(posted), reply }) => {
                        let outcome = space.db.record_posted(&posted).map(|()| {
                            sources.posted(posted);
                            Value::Null
                        });
                        let _ = reply.send(outcome);
                    }
                    Some(Command { action: Action::SetModel(model), reply }) => {
                        let outcome = space.set_model(&model).map(|()| {
                            chosen = ChosenModel { set_to: Some(model.clone()), awaiting_reply: true, not_taken: None };
                            let _ = events.send(SpaceEvent::ChosenModel(chosen.clone()));
                            if turn_running.is_some() {
                                untold = Some(model);
                            } else {
                                untold = None;
                                tell_model(session.handle(), model, told.clone());
                            }
                            Value::Null
                        });
                        let _ = reply.send(outcome);
                    }
                    Some(Command { action: Action::SetEffort(effort), reply }) => {
                        let running_model = chosen.set_to.as_deref().unwrap_or(launch_model).to_owned();
                        let outcome = space.set_effort(effort.as_deref(), &running_model).map(|()| {
                            let pending = turn_running.is_some();
                            chosen_effort = Some(ChosenEffort { set_to: effort.clone(), pending, not_taken: None });
                            let _ = events.send(SpaceEvent::ChosenEffort(chosen_effort.clone().expect("just set")));
                            if pending {
                                untold_effort = Some(effort);
                            } else {
                                untold_effort = None;
                                tell_effort(session.handle(), effort, told_effort.clone());
                            }
                            Value::Null
                        });
                        let _ = reply.send(outcome);
                    }
                    Some(Command { action: Action::AskSessionRefresh, reply }) => {
                        let asked = crate::session_refresh::users_ask().and_then(|ask| {
                            if !space.db.is_queued(crate::session_refresh::USER_ASKS_SUBJECT, crate::session_refresh::USER_ASKS_LINE)? {
                                space.db.queue_notification(&ask)?;
                                countdown.event(tokio::time::Instant::now());
                            }
                            Ok(Value::Null)
                        });
                        let _ = reply.send(asked);
                    }
                    Some(Command { action: Action::Notify(event), reply }) => {
                        let _ = reply.send(space.db.queue_notification(&event).map(|()| {
                            countdown.event(tokio::time::Instant::now());
                            Value::Null
                        }));
                    }
                    Some(Command { action: Action::CompactNow, reply }) if globally_paused() || stopping || pause_after_turn.is_some() => {
                        let _ = reply.send(Err("This agent is pausing. It compacts once it resumes and you ask again.".into()));
                    }
                    Some(Command { action: Action::CompactNow, reply }) if turn_running.is_some() => {
                        let outcome = if compaction.request() {
                            let _ = events.send(SpaceEvent::Context(compaction.context()));
                            Ok(Value::Null)
                        } else {
                            Err("A compaction is already under way.".into())
                        };
                        let _ = reply.send(outcome);
                    }
                    Some(Command { action: Action::CompactNow, reply }) if refresher.stale(space) => {
                        let _ = reply.send(relaunch_to_compact(space,transcript,compaction,events,&mut pause_after_turn,&mut relaunching).map(|()| Value::Null));
                    }
                    Some(Command { action: Action::ChangeSections(change), reply }) => {
                        let refreshed = space.change_sections(&change, log).and_then(|changed| {
                            if !changed {
                                return Ok(false);
                            }
                            refresher.refresh(space, log, events)
                        });
                        if refreshed == Ok(true) {
                            countdown.event(tokio::time::Instant::now());
                        }
                        let _ = reply.send(refreshed.map(|_| Value::Null));
                    }
                    Some(Command { action: Action::BaseChanged(base), reply }) => {
                        let noticed = space.base_changed(&base);
                        if noticed == Ok(true) {
                            countdown.event(tokio::time::Instant::now());
                        }
                        let _ = reply.send(noticed.map(|_| Value::Null));
                    }
                    Some(Command { action: Action::RefreshInstructions, reply }) => {
                        let refreshed = refresher.refresh(space, log, events);
                        if refreshed == Ok(true) {
                            countdown.event(tokio::time::Instant::now());
                        }
                        let _ = reply.send(refreshed.map(|_| Value::Null));
                    }
                    Some(Command { action: Action::CompactNow, reply }) => {
                        match compaction.begin() {
                            Some(step) => {
                                let sent = send_step(space,transcript,compaction,&step,session.handle(),completed.clone(),events);
                                let _ = reply.send(sent.as_ref().map(|_| Value::Null).map_err(Clone::clone));
                                turn_running = Some(ActiveTurn::Ours(sent?));
                                pending += 1;
                            }
                            None => { let _ = reply.send(Err("A compaction is already under way.".into())); }
                        }
                    }
                    // A `/compact` the user types would bring back the text the process was launched with: Devora's
                    // compaction takes its place, after a relaunch.
                    Some(Command { action: Action::Turn { text, .. }, reply }) if is_compact_command(&text) && refresher.stale(space) && turn_running.is_none() && !(globally_paused() || stopping || pause_after_turn.is_some()) => {
                        let _ = reply.send(relaunch_to_compact(space,transcript,compaction,events,&mut pause_after_turn,&mut relaunching).map(|()| Value::Null));
                    }
                    Some(command) if matches!(command.action, Action::Turn { .. } | Action::RestartNotice { .. } | Action::Handoff { .. }) && (globally_paused() || stopping || pause_after_turn.is_some()) => {
                        let refused = if (relaunching || refresh_after_turn) && !globally_paused() {
                            crate::session_refresh::STARTING
                        } else {
                            "This agent is pausing. It starts no new turn until it resumes."
                        };
                        let _ = command.reply.send(Err(refused.into()));
                    }
                    // One sent during the CLI's own turn joins it, below.
                    Some(command) if matches!(command.action, Action::Turn { .. }) && (ActiveTurn::is_ours(&turn_running) || compaction.context().progress == Progress::Underway) => {
                        commands.held.push_back(command);
                    }
                    // Devora's own are already ordered, and a failed send of one would end the running turn.
                    Some(command) if matches!(command.action, Action::RestartNotice { .. } | Action::Handoff { .. }) && ActiveTurn::is_ours(&turn_running) => {
                        let _ = command.reply.send(Err("a turn is already running".into()));
                    }
                    Some(command) => {
                        let prompt = match &command.action { Action::Turn { id, .. } => Some(id.clone()), _ => None };
                        let joins = prompt.is_some() && matches!(turn_running, Some(ActiveTurn::Agents));
                        match &command.action {
                            Action::Turn { id, .. } => turn_running = Some(ActiveTurn::Ours(id.clone())),
                            Action::RestartNotice { id, .. } => {
                                turn_running = Some(ActiveTurn::Ours(id.clone()));
                                notice_turn = Some(id.clone());
                            }
                            Action::Handoff { id, .. } => {
                                turn_running = Some(ActiveTurn::Ours(id.clone()));
                                handoff_turn = Some(id.clone());
                            }
                            _ => {}
                        }
                        if matches!(command.action, Action::RestartNotice { .. } | Action::Handoff { .. }) { let _ = events.send(SpaceEvent::TurnStarted); }
                        let sequence = begin(space,transcript,command,joins,session.handle(),completed.clone(),events)?;
                        match prompt {
                            Some(id) if joins => { waiting.insert(id, sequence); }
                            Some(id) => unstarted = Some((id, sequence)),
                            None => {}
                        }
                        pending += 1;
                    }
                    None => {}
                }
            }
            // What a subscription's task found, or how its runs go (`crate::sources`).
            Some(report) = reports.recv() => { inbox_changed = true; match report {
                // A subscription the user or the agent removed reports nothing more, whatever its task sent first.
                Report::Event(id, event) | Report::Printed(id, event, _) => if space.db.queue_notification_from(id, &event)? {
                    countdown.event(tokio::time::Instant::now());
                }
                Report::State(id, state) => space.db.set_subscription_state(id, &state)?,
                Report::Ended(id) => {
                    space.db.remove_subscription(id)?;
                    sources.stop(id);
                }
            }},
            // What the agent's `submit_pr` calls opened (`Submitting`), which subscribes it.
            Some(submission) = submissions.recv() => { inbox_changed = true; match submission {
                Submitting::Opened(opened) => {
                    let (said, subscription) = crate::submit::subscribe_to(&mut space.db, &space.identity.name, &opened);
                    if let (Some(subscription), false) = (subscription, stopping) {
                        sources.start(subscription);
                    }
                    let line = format!("Your `submit_pr` call ended after you were paused, so its answer is here: {}", said.unwrap_or_else(|error| error));
                    if let Ok(event) = Notification::new("submit_pr", &line, Some(&opened.url)) {
                        space.db.queue_notification(&event)?;
                        countdown.event(tokio::time::Instant::now());
                    }
                }
                Submitting::Submitted { request_id, call, outcome } => {
                    let opened = outcome.as_ref().ok().map(|opened| opened.url.clone());
                    let was_opened = opened.is_some();
                    let said = submitted(space, &mut sources, outcome, stopping);
                    // A pausing CLI may never read the answer, so the agent hears it again when it runs.
                    if let (Some(url), true) = (opened, stopping) {
                        let line = format!("Your `submit_pr` call ended as you were pausing: {}", said.clone().unwrap_or_else(|error| error));
                        if let Ok(event) = Notification::new("submit_pr", &line, Some(&url)) {
                            space.db.queue_notification(&event)?;
                        }
                    }
                    let said = if was_opened { crate::submit::asking_for_lessons(said) } else { said };
                    let answer = call.answer(said);
                    let runtime = session.handle();
                    tokio::spawn(async move { let _ = runtime.answer_mcp(request_id, answer).await; });
                }
            }},
            _ = system_changes.changed() => inbox_changed = true,
            _ = tokio::time::sleep_until(warning_at.unwrap_or_else(tokio::time::Instant::now)), if warning_at.is_some() => {
                warning_at = None;
                inbox_changed = true;
            }
            _ = tokio::time::sleep_until(countdown.due().unwrap_or_else(tokio::time::Instant::now)), if deliverable => {
                countdown.sent();
                inbox_changed = true;
                if let Some(batch) = Batch::of(space.db.queued_notifications()?) {
                    let id = uuid::Uuid::new_v4().to_string();
                    // Nobody waits for the outcome; it is recorded like any turn's.
                    let (reply, _) = oneshot::channel();
                    let command = Command { action: Action::Batch { id: id.clone(), batch }, reply };
                    let _ = events.send(SpaceEvent::TurnStarted);
                    let sequence = begin(space,transcript,command,false,session.handle(),completed.clone(),events)?;
                    turn_running = Some(ActiveTurn::Ours(id.clone()));
                    batch_turn = Some((id, sequence));
                    pending += 1;
                }
            }
        }
    }
}

/// Subscribes the agent to the pull request its `submit_pr` call opened, and says what it did, or why it failed.
fn submitted(
    space: &mut Space,
    sources: &mut Sources,
    outcome: Result<crate::submit::Submitted, String>,
    stopping: bool,
) -> Result<String, String> {
    let (said, subscription) =
        crate::submit::subscribe_to(&mut space.db, &space.identity.name, &outcome?);
    if let (Some(subscription), false) = (subscription, stopping) {
        sources.start(subscription);
    }
    said
}

/// Does what a call of one of Devora's tools asks (`crate::subscriptions`, `crate::user_messages`), and returns what
/// the agent is told, or why it was refused. A subscription made while the agent is `stopping` is stored, and starts
/// with its next launch.
fn called(
    space: &mut Space,
    sources: &mut Sources,
    call: &Call,
    stopping: bool,
    user_messages: &dyn crate::user_messages::UserMessages,
) -> Result<String, String> {
    use crate::user_messages as messages;
    fn agent(space: &Space) -> messages::Agent<'_> {
        messages::Agent {
            profile: &space.profile,
            name: &space.identity.name,
        }
    }
    match call.tool.as_str() {
        "message_user" => {
            let outgoing = messages::outgoing(&call.arguments)?;
            let thread = user_messages.post(&agent(space), outgoing.clone())?;
            Ok(messages::sent(thread, &outgoing))
        }
        "read_message" => {
            let thread = messages::thread_of(&call.arguments)?;
            Ok(messages::conversation(
                thread,
                &user_messages.read(&agent(space), thread)?,
            ))
        }
        "subscribe" => {
            let asked = Asked::read(&call.arguments, sources.now())?;
            if space.db.subscriptions()?.len() >= subscriptions::LIMIT {
                return Err(format!(
                    "You have {} subscriptions, the most Devora keeps for one agent. End one with `unsubscribe` first.",
                    subscriptions::LIMIT
                ));
            }
            let subscription = space.db.add_subscription(&asked)?;
            let confirmed = asked.confirmed(subscription.id, &space.identity.name);
            if !stopping {
                sources.start(subscription);
            }
            Ok(confirmed)
        }
        "list" => Ok(subscriptions::listed(&space.db.subscriptions()?)),
        "unsubscribe" => {
            let id = call.arguments["id"]
                .as_i64()
                .ok_or("unsubscribe needs the subscription's `id`, its number in `list`")?;
            if !space.db.remove_subscription(id)? {
                return Err(format!(
                    "You have no subscription #{id}; `list` shows the ones you have."
                ));
            }
            sources.stop(id);
            Ok(format!("Subscription #{id} ended."))
        }
        other => Err(format!("Devora has no tool named {other}.")),
    }
}

/// Announces a compaction step in the transcript and sends its turn, publishing
/// the context, whose progress it changed; returns the turn's ID.
fn send_step(
    space: &mut Space,
    transcript: &mut Transcript,
    compaction: &Compaction,
    step: &crate::compaction::Step,
    runtime: SessionHandle,
    completions: mpsc::UnboundedSender<Completion>,
    events: &mpsc::UnboundedSender<SpaceEvent>,
) -> Result<String, String> {
    let _ = events.send(SpaceEvent::TurnStarted);
    announce(
        space,
        transcript,
        step.row_kind(),
        step.announcement(&compaction.context()),
        events,
    )?;
    let _ = events.send(SpaceEvent::Context(compaction.context()));
    // Nobody waits for the outcome; it is recorded like any turn's.
    let (reply, _) = oneshot::channel();
    let id = uuid::Uuid::new_v4().to_string();
    begin(
        space,
        transcript,
        Command {
            action: Action::Step {
                id: id.clone(),
                text: step.prompt(),
            },
            reply,
        },
        false,
        runtime,
        completions,
        events,
    )?;
    Ok(id)
}

/// Says in the transcript what Devora does about the context.
fn announce(
    space: &mut Space,
    transcript: &mut Transcript,
    kind: SystemKind,
    text: String,
    events: &mpsc::UnboundedSender<SpaceEvent>,
) -> Result<(), String> {
    let mut announcement = transcript.system(kind, text, json!({}));
    space
        .db
        .save_changes(None, std::slice::from_mut(&mut announcement))?;
    let _ = events.send(SpaceEvent::Transcript(announcement));
    Ok(())
}

/// Pauses without waiting in the pump, which goes on draining the session's
/// events until it stops; the caller hears once it has.
fn pause(runtime: SessionHandle, reply: oneshot::Sender<Result<Value, String>>, stop_log: StopLog) {
    tokio::spawn(async move {
        let paused = runtime.pause().await;
        stop_log.info(&match &paused {
            Ok(info) if info.graceful => "the session paused".into(),
            Ok(_) => "the session paused, by a forced stop".into(),
            Err(error) => format!("the session's pause failed: {error}"),
        });
        let _ = reply.send(paused.map(|_| Value::Null));
    });
}

/// Writes a stop's steps to the app's log, each line naming the agent.
#[derive(Clone)]
struct StopLog {
    log: Arc<Log>,
    name: String,
}

impl StopLog {
    fn info(&self, step: &str) {
        self.log
            .write(Level::Info, &format!("{}: {step}", self.name));
    }

    /// What a pause asked for now waits for.
    fn asked(
        &self,
        why: &str,
        stopping: bool,
        turn_running: &Option<ActiveTurn>,
        agents_turn_opened: Option<std::time::Instant>,
        notice_turn: &Option<String>,
    ) {
        let waits = match turn_running {
            _ if stopping => "already stopping".into(),
            None => "pausing now".into(),
            Some(ActiveTurn::Ours(id)) if notice_turn.as_ref() == Some(id) => {
                format!("waiting for the restart notice's turn ({id}) to end")
            }
            Some(ActiveTurn::Ours(id)) => format!("waiting for the turn Devora sent ({id}) to end"),
            Some(ActiveTurn::Agents) => format!(
                "waiting for the turn the CLI started itself to end (opened by its init {}s ago)",
                agents_turn_opened.map_or(0, |opened| opened.elapsed().as_secs())
            ),
        };
        self.info(&format!("{why}: {waits}"));
    }
}

/// Whether the user typed Claude Code's `/compact`, with or without instructions of its own.
fn is_compact_command(text: &str) -> bool {
    text.trim_start()
        .strip_prefix("/compact")
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
}

/// What the transcript says when Devora relaunches the agent before compacting it (`crate::refresh`).
pub const RELAUNCH_TO_COMPACT: &str =
    "Restarting the agent before compacting, so that the compaction applies its current instructions.";

/// A compaction is due in a process launched with older instructions than the stored ones, which a compaction there
/// would bring back: the agent stops after the running turn, its next launch runs on the stored text, and the
/// compaction starts there (`crate::refresh`).
fn relaunch_to_compact(
    space: &mut Space,
    transcript: &mut Transcript,
    compaction: &mut Compaction,
    events: &mpsc::UnboundedSender<SpaceEvent>,
    pause_after_turn: &mut Option<oneshot::Sender<Result<Value, String>>>,
    relaunching: &mut bool,
) -> Result<(), String> {
    space.db.set_compact_on_launch(true)?;
    *relaunching = true;
    compaction.reset();
    let _ = events.send(SpaceEvent::Context(compaction.context()));
    announce(
        space,
        transcript,
        SystemKind::Compaction,
        RELAUNCH_TO_COMPACT.into(),
        events,
    )?;
    pause_after_turn.get_or_insert_with(|| oneshot::channel().0);
    Ok(())
}

/// Feeds compaction the session's usage, the results ending turns (`ended`, of either kind; `stopped` when Devora
/// interrupted it) and compaction boundaries, publishing the context as it changes; returns what compaction asks for.
fn compact(
    compaction: &mut Compaction,
    event: &SessionEvent,
    ended: Option<&ActiveTurn>,
    stopped: bool,
    events: &mpsc::UnboundedSender<SpaceEvent>,
) -> Option<Next> {
    let before = compaction.context();
    let step = match event {
        SessionEvent::Usage {
            source: UsageSource::Assistant | UsageSource::MessageStart,
            usage,
        } => {
            compaction.usage(usage);
            None
        }
        SessionEvent::Message(Message::Known(KnownMessage::Result(result))) => match ended {
            Some(ActiveTurn::Ours(_)) => compaction.result(result, stopped),
            Some(ActiveTurn::Agents) => compaction.agents_turn_ended(result).map(Next::Send),
            None => None,
        },
        SessionEvent::Compacted(metadata) => {
            compaction.compacted(metadata);
            None
        }
        SessionEvent::Exited { .. } | SessionEvent::Stopped(_) | SessionEvent::Failed(_) => {
            compaction.reset();
            None
        }
        _ => None,
    };
    if compaction.context() != before {
        let _ = events.send(SpaceEvent::Context(compaction.context()));
    }
    step
}

fn finish(
    space: &mut Space,
    transcript: &mut Transcript,
    events: &mpsc::UnboundedSender<SpaceEvent>,
    completion: Completion,
) -> Result<(), String> {
    if let Some(mut change) = transcript.settle(
        completion.sequence,
        completion.result.as_ref().err().cloned(),
    ) {
        if let Err(error) = space
            .db
            .save_changes(None, std::slice::from_mut(&mut change))
        {
            let _ = completion.reply.send(Err(error.clone()));
            return Err(error);
        }
        let _ = events.send(SpaceEvent::Transcript(change));
        transcript.release_completed();
    }
    let _ = completion.reply.send(completion.result);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_claude_codes_compact_counts_as_one() {
        for typed in [
            "/compact",
            "  /compact",
            "/compact keep the plan",
            "/compact\nkeep it",
        ] {
            assert!(super::is_compact_command(typed), "{typed:?}");
        }
        for typed in ["/compactly", "/compact-notes", "compact", "please /compact"] {
            assert!(!super::is_compact_command(typed), "{typed:?}");
        }
    }

    fn queued(actions: Vec<Action>) -> Commands {
        let (sender, receiver) = mpsc::unbounded_channel();
        for action in actions {
            sender
                .send(Command {
                    action,
                    reply: oneshot::channel().0,
                })
                .unwrap();
        }
        Commands::new(receiver)
    }

    fn turn() -> Action {
        Action::Turn {
            id: "t".into(),
            text: "hello".into(),
        }
    }

    /// The commands left, by kind, in the order the actor will handle them.
    async fn left(mut commands: Commands) -> Vec<&'static str> {
        let mut kinds = Vec::new();
        while let Ok(Some(command)) =
            tokio::time::timeout(std::time::Duration::ZERO, commands.next()).await
        {
            kinds.push(match command.action {
                Action::Turn { .. } => "turn",
                Action::PauseAfterTurn => "pause",
                Action::GlobalPauseChanged => "global pause",
                _ => "other",
            });
        }
        kinds
    }

    /// What the actor still owns when it ends was never handled, so each sender hears it was not sent, not the
    /// "stopped before recording the outcome" a dropped reply would mean; and a send after the end is refused alike.
    #[tokio::test]
    async fn every_command_still_owned_at_the_end_is_answered_stopped() {
        let (sender, receiver) = mpsc::unbounded_channel();
        let mut commands = Commands::new(receiver);
        let mut replies = Vec::new();
        let mut command = || {
            let (reply, received) = oneshot::channel();
            replies.push(received);
            Command {
                action: turn(),
                reply,
            }
        };
        commands.held.push_back(command());
        commands.taken.push_back(command());
        sender.send(command()).unwrap();

        drop(commands);

        for received in replies {
            assert_eq!(received.await, Ok(Err(STOPPED.to_string())));
        }
        assert!(
            sender
                .send(Command {
                    action: turn(),
                    reply: oneshot::channel().0,
                })
                .is_err(),
            "a later send fails, which `call` reports as STOPPED"
        );
    }

    #[tokio::test]
    async fn a_pause_queued_as_the_turn_ended_applies_at_its_end() {
        let mut commands = queued(vec![Action::PauseAfterTurn]);
        assert!(commands.take_pause_at_turn_end().is_some());
        assert!(left(commands).await.is_empty());
    }

    #[tokio::test]
    async fn a_pause_behind_other_commands_applies_and_they_keep_their_order() {
        let mut commands = queued(vec![
            Action::GlobalPauseChanged,
            Action::PauseAfterTurn,
            Action::Interrupt,
        ]);
        assert!(commands.take_pause_at_turn_end().is_some());
        assert_eq!(left(commands).await, ["global pause", "other"]);
    }

    /// A turn the user sent before the pause runs first, and the pause applies after it, as it always did.
    #[tokio::test]
    async fn a_pause_behind_a_turn_waits_for_that_turn() {
        let mut commands = queued(vec![turn(), Action::PauseAfterTurn]);
        assert!(commands.take_pause_at_turn_end().is_none());
        assert_eq!(left(commands).await, ["turn", "pause"]);
    }

    #[tokio::test]
    async fn with_nothing_queued_no_pause_applies() {
        let mut commands = queued(vec![]);
        assert!(commands.take_pause_at_turn_end().is_none());
        assert!(left(commands).await.is_empty());
    }
}
