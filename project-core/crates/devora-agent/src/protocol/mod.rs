//! Claude Code's two stream-json channels (ADR-009).
//!
//! Each line is one [`Message`], in either direction. Known wire shapes are typed;
//! every unrecognized shape remains [`Extensible::Raw`], including nested content,
//! deltas and requests. Invalid JSON is still a transport error. Extra fields stay
//! in each record's `extra` map so decoding and encoding preserve the full JSON.
//! Session identity and other optional envelope metadata remain in those maps.

mod control;
mod conversation;

pub use control::*;
pub use conversation::*;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// A known wire shape or the entire JSON value of an unknown shape.
///
/// A changed required field also falls back to `Raw`, so a CLI upgrade cannot
/// silently discard a message. Consumers must handle that variant explicitly.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Extensible<T> {
    Known(T),
    Raw(Value),
}

/// A required wire field that explicitly permits JSON null. Unlike `Option`,
/// a missing field fails typed decoding and preserves its whole shape as Raw.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Nullable<T> {
    Value(T),
    Null(()),
}

/// A complete conversation or control envelope on stdin or stdout.
pub type Message = Extensible<KnownMessage>;

/// The envelope kinds understood by this protocol version.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum KnownMessage {
    User {
        message: Turn,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    Assistant {
        message: Turn,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    System(System),
    Result(TurnResult),
    StreamEvent {
        event: Extensible<StreamEvent>,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    ControlRequest {
        request_id: String,
        request: Extensible<ControlRequest>,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    ControlResponse {
        response: Extensible<ControlResponse>,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    ControlCancelRequest {
        request_id: String,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    /// Where a prompt Devora sent is, by the ID it was sent with (`command_uuid`): taken in, given to the agent, or
    /// done. Sent while idle, "started" follows within milliseconds. A prompt sent into a turn the agent's CLI started
    /// itself joins it and waits between "queued" and "started" until the agent's next step, once the tool call in
    /// progress has its result; Stop while it waits keeps it (the interrupt's answer lists it in `still_queued`) and
    /// starts it at once as a turn of its own (`pinned_cli_reports_when_the_agent_gets_a_prompt`). The CLI sends none
    /// for a command without an ID (its schema), so
    /// `command_uuid` is always there.
    CommandLifecycle {
        command_uuid: String,
        state: CommandState,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    /// Where the account stands against its plan's limits, sent with each turn.
    RateLimitEvent {
        rate_limit_info: RateLimitInfo,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
}

/// The account's standing in `KnownMessage::RateLimitEvent`. Every field but `status` depends on the plan and the
/// provider: a Claude Max login sends the windows (`unified_windows`); Claude Enterprise sends none, only its overage
/// (`rate_limit_type` "overage"); a provider with no limits of its own sends only `status`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateLimitInfo {
    /// "allowed", "allowed_warning" or "rejected".
    pub status: String,
    /// The limit `status` and `resets_at` are about: a window's name, or "overage".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit_type: Option<String>,
    /// Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<u64>,
    /// By the CLI's internal names: `five_hour`, `seven_day`, `seven_day_overage_included` (the per-model window), ….
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub unified_windows: BTreeMap<String, RateLimitWindow>,
    /// Extra usage beyond the plan's limits: "allowed" or "rejected". Where the organization turned it off, it is
    /// "rejected" with an `overage_disabled_reason`, which says nothing of the account's use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overage_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overage_disabled_reason: Option<String>,
    /// Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overage_resets_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overage_in_use: Option<bool>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One window of `RateLimitInfo`: the share used, from 0 to 1, and when it resets (Unix seconds).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateLimitWindow {
    pub utilization: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A prompt's state in `KnownMessage::CommandLifecycle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandState {
    /// The CLI took it in.
    Queued,
    /// The agent got it: the model request carrying it is about to go.
    Started,
    /// The turn that carried it ended.
    Completed,
    /// It was withdrawn before the agent got it.
    Cancelled,
    /// A state this version doesn't know.
    #[serde(other)]
    Other,
}

/// Whether a reply's `model` names the model that wrote it. Claude Code also reports some things as replies it makes up
/// itself, named `<synthetic>`: a turn it ends after failing (the model overloaded, with no fallback, which is what a
/// Devora agent gets: Devora passes no `--fallback-model`, and the CLI ignores `fallbackModel` in settings here), an
/// interruption.
/// Those name no model, so they change none: not the model widget's, not the transcript's, not the saved session's.
pub fn is_model(model: &str) -> bool {
    model != "<synthetic>"
}

impl Message {
    /// Decode one complete JSONL line. Unknown valid JSON passes through as `Raw`.
    pub fn parse(line: &str) -> serde_json::Result<Self> {
        serde_json::from_str(line)
    }

    /// Whether this belongs to the agent's own conversation rather than a subagent's: a subagent's messages (and
    /// stream events, should the CLI ever stream them) name the tool call that started it, `parent_tool_use_id`.
    pub fn is_main_thread(&self) -> bool {
        match self {
            Self::Known(
                KnownMessage::User { extra, .. }
                | KnownMessage::Assistant { extra, .. }
                | KnownMessage::StreamEvent { extra, .. },
            ) => extra.get("parent_tool_use_id").is_none_or(Value::is_null),
            _ => true,
        }
    }
}

impl Message {
    /// A host control request, correlated by an ID chosen by its caller.
    pub fn request(request_id: String, request: ControlRequest) -> Self {
        Self::Known(KnownMessage::ControlRequest {
            request_id,
            request: Extensible::Known(request),
            extra: Map::new(),
        })
    }

    /// A user text turn sent to a persistent CLI process. The CLI keeps `id`
    /// as the message's UUID, and the result that ends this turn names it.
    pub fn user_text(session_id: String, id: String, text: String) -> Self {
        Self::Known(KnownMessage::User {
            message: Turn {
                role: "user".into(),
                content: Content::Text(text),
                extra: Map::new(),
            },
            extra: Map::from_iter([
                ("session_id".into(), Value::String(session_id)),
                ("parent_tool_use_id".into(), Value::Null),
                ("uuid".into(), Value::String(id)),
            ]),
        })
    }

    /// A successful permission, hook or MCP answer, or a CLI control response.
    pub fn success(request_id: String, response: Value) -> Self {
        Self::Known(KnownMessage::ControlResponse {
            response: Extensible::Known(ControlResponse::Success {
                request_id,
                response,
                extra: Map::new(),
            }),
            extra: Map::new(),
        })
    }
}
