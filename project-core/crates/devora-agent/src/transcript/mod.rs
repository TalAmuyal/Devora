//! UI-neutral conversation items folded from the typed Claude protocol. Partial
//! deltas update an existing item. Whole items are the persistence boundary.
mod fold;
pub use fold::Transcript;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ItemState {
    Pending,
    Streaming,
    Complete,
    Interrupted,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SystemKind {
    Resume,
    Compaction,
    Interruption,
    Exit,
    Failure,
    Warning,
    PermissionRequested,
    PermissionAnswer,
    PermissionCancelled,
    Judgement,
    Result,
    UnfinishedFirstPrompt,
    /// Devora restarted the agent's session and asked it to re-check its waits.
    RestartNotice,
    /// The agent's replies now come from another model: `detail_json` is `{"from", "to", "fallback"}`, the two full
    /// IDs and whether the CLI fell back to it, in which case `text` is the CLI's own sentence for it (its
    /// `model_fallback` in the same turn; the fixtures' `claude-2.1.326/model-fallback.jsonl`), else "Model changed:
    /// A → B". Once per switch of the main thread's replies; `api_retry` and `model_fallback` add no row by themselves.
    ModelChanged,
    /// A batch of notifications Devora delivered to the agent as one prompt: `detail_json` is `{"turn", "events",
    /// "resent", "waiting"}`, the events each `{"subject", "line", "pointer"}` in the order they came, whether some
    /// may repeat an earlier batch, and how many more the batch left in the queue, having reached its limit.
    Notifications,
    /// Text Claude Code wrote into the conversation as a `user` message of its own (a compaction's summary, a local
    /// command's output such as "Compacted", "[Request interrupted by user]"): never the user's, since Devora launches
    /// it without `--replay-user-messages`, so the CLI echoes none of the prompts it was sent. Untrusted, and shown as
    /// it came, with a `<local-command-stdout>` wrapping the whole text taken off.
    CliText,
    /// The first turn of a session the agent started with `refresh_session`; its detail keeps the turn's whole prompt.
    SessionRefresh,
    /// Where the agent's session ended for a new one it started with `refresh_session`: what's above is no longer in
    /// its context. Its text says so, for the row's details.
    SessionRestarted,
    /// Where the account stands against its usage limits (`text`: each window's share used); `detail_json` is `{"info",
    /// "windows"}`, the CLI's `rate_limit_info` and each window's label, percent and reset time (`resets_at`, Unix
    /// seconds). Added only when its text or limit type changes.
    RateLimit,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolVerdict {
    pub kind: String,
    pub rule: Option<String>,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolResult {
    pub text: String,
    pub content_json: String,
    pub is_error: bool,
}

/// A user message the agent doesn't have (yet): `TranscriptContent::User::delivery`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Delivery {
    /// Sent into a turn the agent is running; the agent gets it at its next step.
    Waiting,
    /// The agent never got it: its session ended first (a crash, or Devora itself ending), or the CLI withdrew it.
    NotDelivered,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TranscriptContent {
    User {
        text: String,
        error: Option<String>,
        /// Whether the agent has it yet, for a prompt sent into a turn the agent's CLI started itself (where it waits
        /// for the agent's next step); none for one it has, or that never waited. Stored, so a relaunch still says a
        /// message the agent never got wasn't delivered.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delivery: Option<Delivery>,
    },
    Assistant {
        text: String,
        /// The model that wrote it, as the API names it (a full ID); none for items stored before it was kept.
        #[serde(default)]
        model: Option<String>,
    },
    Thinking {
        text: String,
        signature: String,
    },
    Tool {
        tool_use_id: String,
        name: String,
        input_json: String,
        verdict: Option<ToolVerdict>,
        result: Option<ToolResult>,
    },
    System {
        kind: SystemKind,
        text: String,
        detail_json: String,
    },
    Unknown {
        json: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptItem {
    pub sequence: u64,
    pub cli_session: String,
    pub parent_tool_use_id: Option<String>,
    pub state: ItemState,
    pub content: TranscriptContent,
    /// When the item was first stored, in Unix milliseconds. The agent space's database stamps it and owns it, so it
    /// isn't part of the stored payload; an item stored before it was kept has none.
    #[serde(skip)]
    pub created_at_ms: Option<u64>,
}

impl TranscriptItem {
    /// Whether the item is the agent's own, not a subagent's: the message it came from named no parent tool call, by
    /// the same rule as `Message::is_main_thread`, whose `parent_tool_use_id` the item keeps.
    pub fn is_main_thread(&self) -> bool {
        self.parent_tool_use_id.is_none()
    }
}

/// Whole items commit before publication. Append changes are transient, bounded
/// by the text arriving in this frame, and fold into the same stable sequence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TranscriptChange {
    Upsert { item: Box<TranscriptItem> },
    AppendText { sequence: u64, text: String },
    AppendThinking { sequence: u64, text: String },
    AppendSignature { sequence: u64, signature: String },
    AppendToolInput { sequence: u64, json: String },
}

impl TranscriptChange {
    pub fn upsert(item: TranscriptItem) -> Self {
        Self::Upsert {
            item: Box::new(item),
        }
    }
}

impl TranscriptItem {
    pub fn apply(&mut self, change: &TranscriptChange) -> bool {
        match (change, &mut self.content) {
            (TranscriptChange::Upsert { item }, _) if self.sequence == item.sequence => {
                *self = item.as_ref().clone();
            }
            (
                TranscriptChange::AppendText { sequence, text },
                TranscriptContent::Assistant { text: current, .. },
            ) if self.sequence == *sequence => current.push_str(text),
            (
                TranscriptChange::AppendThinking { sequence, text },
                TranscriptContent::Thinking { text: current, .. },
            ) if self.sequence == *sequence => current.push_str(text),
            (
                TranscriptChange::AppendSignature {
                    sequence,
                    signature,
                },
                TranscriptContent::Thinking {
                    signature: current, ..
                },
            ) if self.sequence == *sequence => current.push_str(signature),
            (
                TranscriptChange::AppendToolInput { sequence, json },
                TranscriptContent::Tool { input_json, .. },
            ) if self.sequence == *sequence => {
                if input_json == "{}" {
                    input_json.clear();
                }
                input_json.push_str(json);
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests;
