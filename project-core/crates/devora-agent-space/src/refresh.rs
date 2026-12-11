//! How a change to what an agent's instructions are rendered from reaches the agent (ADR-012).
//!
//! - **Rendered again:** at each launch, when a turn of either kind ends, and when the host says it wrote the profile's
//!   agent settings or knowledge bases (`SpaceHandle::refresh_instructions`), the instructions are rendered from the
//!   profile as it is now, under the agent's own values (`Space::current_instructions`). A different text replaces
//!   the stored one (`space.instructions`, with the role), so every later launch runs on it.
//! - **Pending:** Claude Code resends the prompt a conversation started with until it is compacted, so a running agent
//!   keeps the old text. The text its conversation runs on is `space.session_instructions`; while it differs from the
//!   stored one, a change is pending. A conversation runs on the stored text from its start (a launch with no
//!   conversation to resume) and from a compaction in a process launched with it.
//! - **Told once:** when a change makes the instructions pending, the agent is queued one notification asking it to
//!   refresh its session at a good stopping point; more changes while it is pending queue nothing more, and one that
//!   ends it (a change taken back, a new session, a compaction) withdraws the notice if it hasn't gone out. A compaction
//!   the CLI makes by itself in a process launched with the old text leaves it pending.
//! - **A render that fails** (a template being saved, a config that doesn't parse, a placeholder nobody fills)
//!   changes nothing: the stored text stays in use, and the log says why. The host tells the user.

use crate::notifications::Notification;
use crate::{Space, SpaceEvent};
use devora_app::log::{Level, Log};
use std::path::{Path, PathBuf};
use tokio::sync::mpsc;

/// The notification that asks the agent to refresh its session.
pub const NOTICE_SUBJECT: &str = "Devora";
pub const NOTICE_LINE: &str = "Your instructions changed. Use refresh_session soon, at a good stopping point, so your next session runs on them.";

/// What rendering the instructions again came to.
#[derive(Debug, PartialEq, Eq)]
pub enum Refreshed {
    Unchanged,
    /// The stored instructions changed; `noticed` when that queued the agent's notification.
    Changed {
        noticed: bool,
    },
    /// They couldn't be rendered, so the stored ones stay; why, for the user.
    Failed(String),
}

impl Space {
    /// Renders the instructions again and stores them when they changed, queuing the agent's notification when that
    /// makes a change pending (the module's rules).
    pub fn refresh_instructions(&mut self, global_config: &Path, log: &Log) -> Refreshed {
        self.refresh_for(global_config, log, false)
    }

    /// As `refresh_instructions`, for a launch: one with no conversation to resume starts its new one on them.
    pub(crate) fn refresh_for_launch(&mut self, global_config: &Path, log: &Log) -> Refreshed {
        self.refresh_for(global_config, log, !self.resume.has_conversation)
    }

    fn refresh_for(&mut self, global_config: &Path, log: &Log, new_session: bool) -> Refreshed {
        match self.refreshed(global_config, log, new_session) {
            Ok(refreshed) => refreshed,
            Err(error) => {
                log.write(
                    Level::Warn,
                    &format!(
                        "{}: its instructions couldn't be rendered again, so it keeps the ones it has: {error}",
                        self.identity.name
                    ),
                );
                Refreshed::Failed(error)
            }
        }
    }

    fn refreshed(
        &mut self,
        global_config: &Path,
        log: &Log,
        new_session: bool,
    ) -> Result<Refreshed, String> {
        let (role, text) = match self.current_instructions(global_config, log) {
            Ok(rendered) => rendered,
            Err(error) => {
                if new_session {
                    // The new conversation runs on what it launches with: the text the agent has.
                    let instructions = self.instructions.clone();
                    self.session_runs_on(&instructions)?;
                }
                return Err(error);
            }
        };
        if role == self.identity.role && text == self.instructions {
            if new_session {
                self.session_runs_on(&text)?;
            }
            return Ok(Refreshed::Unchanged);
        }
        let was_pending = !new_session && self.instructions_pending()?;
        self.db
            .set_instructions(&role, &text, new_session.then_some(text.as_str()))?;
        self.identity.role = role;
        self.instructions = text;
        let pending = self.instructions_pending()?;
        if !pending {
            self.withdraw_notice()?;
        }
        let noticed = !was_pending && pending;
        if noticed {
            self.db
                .queue_notification(&Notification::new(NOTICE_SUBJECT, NOTICE_LINE, None)?)?;
        }
        Ok(Refreshed::Changed { noticed })
    }

    /// Whether a change waits for the agent's next session.
    pub fn instructions_pending(&self) -> Result<bool, String> {
        Ok(self.db.session_instructions()? != self.instructions)
    }

    /// The agent's conversation runs on `launched` from now on: a new one started with it, or one launched with it was
    /// compacted.
    pub(crate) fn session_runs_on(&mut self, launched: &str) -> Result<(), String> {
        self.db.set_session_instructions(launched)?;
        if !self.instructions_pending()? {
            self.withdraw_notice()?;
        }
        Ok(())
    }

    /// Nothing is pending any more: a notice that hasn't gone out would ask the agent to refresh for nothing.
    fn withdraw_notice(&mut self) -> Result<(), String> {
        self.db
            .withdraw_queued(NOTICE_SUBJECT, NOTICE_LINE)
            .map(|_| ())
    }
}

/// What the agent's chat shows of its instructions: whether a change waits for its next session, and why the last
/// render failed, if it did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InstructionsState {
    pub pending: bool,
    pub failure: Option<String>,
    /// The linked prompt sections the last render couldn't read (`crate::sections`).
    pub missing: Vec<crate::sections::Problem>,
}

/// The running agent's side of the rules: the text its process was launched with, and what its chat was last told.
pub(crate) struct Refresher {
    global_config: PathBuf,
    launched: String,
    /// What the launch's render came to, until the actor publishes it.
    at_launch: Option<Refreshed>,
    shown: Option<InstructionsState>,
}

impl Refresher {
    /// For a launch of `space`, whose render came to `refreshed`.
    pub(crate) fn launched(space: &Space, global_config: PathBuf, refreshed: Refreshed) -> Self {
        Self {
            global_config,
            launched: space.instructions.clone(),
            at_launch: Some(refreshed),
            shown: None,
        }
    }

    /// Publishes what the launch's render came to.
    pub(crate) fn start(
        &mut self,
        space: &Space,
        events: &mpsc::UnboundedSender<SpaceEvent>,
    ) -> Result<(), String> {
        let refreshed = self.at_launch.take().unwrap_or(Refreshed::Unchanged);
        self.apply(space, refreshed, events).map(|_| ())
    }

    /// Renders the instructions again (when a turn ends, or the host asks); true when that queued the agent's
    /// notification.
    pub(crate) fn refresh(
        &mut self,
        space: &mut Space,
        log: &Log,
        events: &mpsc::UnboundedSender<SpaceEvent>,
    ) -> Result<bool, String> {
        let refreshed = space.refresh_instructions(&self.global_config, log);
        self.apply(space, refreshed, events)
    }

    /// Publishes what `refreshed` came to; true when it queued the agent's notification.
    pub(crate) fn apply(
        &mut self,
        space: &Space,
        refreshed: Refreshed,
        events: &mpsc::UnboundedSender<SpaceEvent>,
    ) -> Result<bool, String> {
        let (noticed, failure) = match refreshed {
            Refreshed::Unchanged => (false, None),
            Refreshed::Changed { noticed } => (noticed, None),
            Refreshed::Failed(error) => (false, Some(error)),
        };
        self.publish(space, failure, events)?;
        Ok(noticed)
    }

    /// The CLI compacted the conversation: from now on it runs on the text its process was launched with, which ends
    /// a pending change only when that is the stored text.
    pub(crate) fn compacted(
        &mut self,
        space: &mut Space,
        events: &mpsc::UnboundedSender<SpaceEvent>,
    ) -> Result<(), String> {
        if !self.stale(space) {
            space.session_runs_on(&self.launched)?;
        }
        let failure = self.shown.as_ref().and_then(|shown| shown.failure.clone());
        self.publish(space, failure, events)
    }

    /// Whether the process runs on another text than the stored one, so that a compaction in it wouldn't apply it.
    pub(crate) fn stale(&self, space: &Space) -> bool {
        self.launched != space.instructions
    }

    fn publish(
        &mut self,
        space: &Space,
        failure: Option<String>,
        events: &mpsc::UnboundedSender<SpaceEvent>,
    ) -> Result<(), String> {
        let state = InstructionsState {
            pending: space.instructions_pending()?,
            failure,
            missing: space.section_problems().to_vec(),
        };
        if self.shown.as_ref() != Some(&state) {
            let _ = events.send(SpaceEvent::Instructions(state.clone()));
            self.shown = Some(state);
        }
        Ok(())
    }
}
