//! The app-state model every Devora UI renders (ADR-008): the window, its tabs and the session behind each tab, plus the active profile.
//!
//! The UIs are projections of this state.
//! They change it only by dispatching a named [`Command`], which one reducer applies, and they learn what changed from the typed [`Event`]s it emits (ADR-007: commands in, events out).
//!
//! - [`State`] is the pure reducer: no I/O, no threads, testable without a UI.
//! - [`Store`] shares one `State` between threads and fans its events out to [`Subscription`]s, which are pulled in batches (ADR-010).
//!   Opened with [`Store::open`], it writes every command through to a SQLite file before its events go out, so the state survives a restart or a crash (ADR-008).
//!
//! Everything that crosses this crate's API is owned data (records, plain enums, `String`, `u32`/`u64`), so the UniFFI facade can expose it as is.
//!
//! A tab keeps its terminal identity while file previews share its row. Preview paths, order, preferred widths and refresh revisions are durable; rendered contents are re-read by the UI.

mod chat;
mod command;
mod feed;
mod model;
mod persist;
mod spend;
mod store;
mod usage;

pub use chat::{
    pause_view, AgentActivity, AgentInbox, AgentPause, Chat, ChatClaudeCommand, ChatCommand,
    ChatContext, ChatEffort, ChatEvent, ChatInstructions, ChatMissingSection, ChatModel, ChatPhase,
    ChatPlan, ChatPlanOverage, ChatPlanWindow, ChatStep, ChatUpdate, CompactionProgress,
    InboxSummary, PauseView, PermissionQuestion, RunningAgent, RunningAgents, StepActivity,
};
pub use command::{Command, Event, StateError};
pub use feed::{feed, Feed, Subscription};
pub use model::{
    AgentViewState, AppState, ChatScrollAnchor, Pane, PaneId, PreviewPane, Session, SessionKind,
    Tab, TabId, Window, DEFAULT_PREVIEW_WIDTH, MAX_PREVIEW_WIDTH, MIN_PREVIEW_WIDTH,
    MIN_TERMINAL_WIDTH,
};
pub use persist::{in_use, set_aside};
pub use spend::{ChatSpend, ChatSpendAmount, SpendBasis, SpendReport};
pub use store::Store;
pub use usage::{day_number, Usage, WINDOWS as USAGE_WINDOWS};

use command::apply;

/// The reducer: the current [`AppState`] and the id allocator, changed only through [`State::apply`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    app: AppState,
    next_id: u64,
}

impl State {
    pub fn new() -> Self {
        Self::default()
    }

    /// The current state, as a UI renders it.
    pub fn snapshot(&self) -> &AppState {
        &self.app
    }

    /// Applies one command and returns the events it caused, in order.
    ///
    /// A command that changes nothing (activating the active tab, a title set to itself) succeeds with no events.
    /// A failed command leaves the state untouched.
    pub fn apply(&mut self, command: Command) -> Result<Vec<Event>, StateError> {
        apply(&mut self.app, &mut self.next_id, command)
    }

    /// Fails every workspace creation still in progress, since nothing creates them once the app restarts; returns whether any was.
    pub(crate) fn interrupt_creations(&mut self) -> bool {
        let mut interrupted = false;
        for tab in &mut self.app.window.tabs {
            if tab.session.kind == SessionKind::CreatingWorkspace {
                tab.session.kind = SessionKind::CreationFailed {
                    reason: "interrupted".into(),
                };
                interrupted = true;
            }
        }
        interrupted
    }
}

pub use devora_agent::transcript::{
    Delivery, ItemState, SystemKind, ToolResult, ToolVerdict, TranscriptChange, TranscriptContent,
    TranscriptItem,
};
