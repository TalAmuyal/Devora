//! The user's view of an agent's subscriptions and queue (`devora_core::inbox`): the facts, read and changed through
//! the agent registry, and the core's wording of them, which is pure, so a view words them again each second.
use crate::{CoreError, DevoraCore};
use devora_core::inbox::{
    self, Inbox, InboxQueued, InboxSubscription, SubscriptionHealth, SubscriptionKind, SystemState,
};
use devora_core::state::{AgentInbox, InboxSummary};
use std::path::Path;

#[uniffi::remote(Enum)]
pub enum SubscriptionKind {
    Command,
    PullRequest,
    Timer,
}
#[uniffi::remote(Enum)]
pub enum SubscriptionHealth {
    Ok,
    Offline,
    Failing,
    Warning,
    Stopped { reason: String },
}
#[uniffi::remote(Record)]
pub struct InboxSubscription {
    pub id: i64,
    pub kind: SubscriptionKind,
    pub subject: String,
    pub watches: String,
    pub every_seconds: Option<u64>,
    pub once: bool,
    pub due_at: Option<u64>,
    pub last_run_at: Option<u64>,
    pub failing_since: Option<u64>,
    pub failed_runs: u32,
    pub last_failure: Option<String>,
    pub health: SubscriptionHealth,
    pub structured: bool,
}
#[uniffi::remote(Record)]
pub struct InboxQueued {
    pub id: i64,
    pub subject: String,
    pub line: String,
    pub arrived_at: u64,
}
#[uniffi::remote(Record)]
pub struct Inbox {
    pub subscriptions: Vec<InboxSubscription>,
    pub queued: Vec<InboxQueued>,
}
#[uniffi::remote(Record)]
pub struct InboxSummary {
    pub subscriptions: u32,
    pub queued: u32,
    pub attention: u32,
}
#[uniffi::remote(Record)]
pub struct AgentInbox {
    pub profile_path: String,
    pub name: String,
    pub summary: InboxSummary,
}
#[uniffi::remote(Record)]
pub struct SystemState {
    pub online: bool,
    pub attended: bool,
    pub awake: bool,
}

/// What the view shows of an inbox at a time: each subscription's status, in the inbox's order, and when each queued
/// notification arrived; with the inbox's own summary's labels.
#[derive(uniffi::Record)]
pub struct InboxWording {
    pub statuses: Vec<String>,
    pub arrivals: Vec<String>,
    pub widget: Option<String>,
    pub attention: Option<String>,
}

fn summary_of(summary: InboxSummary) -> inbox::InboxSummary {
    inbox::InboxSummary {
        subscriptions: summary.subscriptions,
        queued: summary.queued,
        attention: summary.attention,
    }
}

/// Words `inbox` at `now_ms` (Unix ms), as the core words every value it settles on.
#[uniffi::export]
pub fn inbox_wording(inbox: Inbox, now_ms: u64) -> Result<InboxWording, CoreError> {
    let worded = inbox::wording(&inbox, now_ms);
    let summary = inbox.summary();
    Ok(InboxWording {
        statuses: worded.statuses,
        arrivals: worded.arrivals,
        widget: inbox::widget_label(&summary),
        attention: inbox::attention_label(&summary),
    })
}

/// The widget's label for an agent's summary: what is queued, else what it is subscribed to; nil when neither.
#[uniffi::export]
pub fn inbox_widget_label(summary: InboxSummary) -> Result<Option<String>, CoreError> {
    Ok(inbox::widget_label(&summary_of(summary)))
}

/// How many of an agent's subscriptions ask for the user, if any do.
#[uniffi::export]
pub fn inbox_attention_label(summary: InboxSummary) -> Result<Option<String>, CoreError> {
    Ok(inbox::attention_label(&summary_of(summary)))
}

/// The Workspace Hub's line for an agent's summary.
#[uniffi::export]
pub fn inbox_summary_line(summary: InboxSummary) -> Result<String, CoreError> {
    Ok(inbox::summary_line(&summary_of(summary)))
}

/// Tells every agent what the Mac's state is now (online; attended: awake and unlocked; awake: not asleep), which
/// decides whether a failing subscription asks for the user, and whether subscriptions run at all. Until it is told, the core has the Mac online and attended.
#[uniffi::export]
pub fn set_system_state(state: SystemState) -> Result<(), CoreError> {
    inbox::set_system_state(state);
    Ok(())
}

#[uniffi::export]
impl DevoraCore {
    /// The subscriptions of the agent `name` of the profile and the notifications waiting for it, through whoever
    /// holds its space; it also publishes the agent's summary (`ChatEvent::Inbox`).
    pub async fn agent_inbox(
        &self,
        profile_path: String,
        name: String,
    ) -> Result<Inbox, CoreError> {
        Ok(self.agents.inbox(Path::new(&profile_path), &name).await?)
    }

    /// Removes the subscription `id` of the agent `name` of the profile for the user, telling the agent in its queue,
    /// with `message` if the user gave one.
    pub async fn remove_agent_subscription(
        &self,
        profile_path: String,
        name: String,
        id: i64,
        message: Option<String>,
    ) -> Result<(), CoreError> {
        self.agents
            .remove_subscription(Path::new(&profile_path), &name, id, message)
            .await?;
        Ok(())
    }

    /// Drops the notification `id` queued for the agent `name` of the profile, for the user; the agent isn't told. An
    /// error says it isn't queued any more.
    pub async fn drop_agent_queued(
        &self,
        profile_path: String,
        name: String,
        id: i64,
    ) -> Result<(), CoreError> {
        self.agents
            .drop_queued(Path::new(&profile_path), &name, id)
            .await?;
        Ok(())
    }
}
