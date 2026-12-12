use super::Nullable;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// Both directions of the CLI's control channel. Correlation belongs to the
/// envelope's request_id, independently of a tool_use_id inside the request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "subtype", rename_all = "snake_case")]
pub enum ControlRequest {
    Initialize {
        hooks: Nullable<BTreeMap<String, Vec<HookMatcher>>>,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    Interrupt {
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    SetPermissionMode {
        mode: String,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    SetModel {
        model: Nullable<String>,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    /// Merges `settings` into the session's flag settings, as its launch flags set them: `{"effortLevel": …}` changes the
    /// effort of the turns that follow (null goes back to the model's default). The CLI answers with a success that has
    /// no `response`.
    ApplyFlagSettings {
        settings: Value,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    /// Ends one background task: its processes stop, with no model turn for a
    /// shell, while a stopped subagent makes the CLI run a notification turn.
    StopTask {
        task_id: String,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    /// The session's cost and the account's plan limits ([`UsageReply`]). Only to a CLI whose initialize lists
    /// [`GET_USAGE_CAPABILITY`]. `skip_behaviors` leaves out what the CLI reads of the account's other sessions.
    GetUsage {
        skip_behaviors: bool,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    CanUseTool(PermissionRequest),
    HookCallback {
        callback_id: String,
        input: Value,
        tool_use_id: Nullable<String>,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    McpMessage {
        server_name: String,
        message: Value,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
}

/// A CLI permission question. Optional fields remain in `extra` so absent and
/// explicitly null values survive a roundtrip unchanged.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PermissionRequest {
    pub tool_name: String,
    pub input: Value,
    pub tool_use_id: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl PermissionRequest {
    /// The CLI's reason for asking, including a PreToolUse hook's reason.
    pub fn decision_reason(&self) -> Option<&str> {
        self.extra.get("decision_reason")?.as_str()
    }

    /// CLI-provided updates for an "always allow" answer, preserved as wire JSON.
    pub fn permission_suggestions(&self) -> Option<&[Value]> {
        self.extra
            .get("permission_suggestions")?
            .as_array()
            .map(Vec::as_slice)
    }
}

/// Success or error, in either direction. Success payloads depend on the request
/// being answered and are decoded separately after correlating its request_id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "subtype", rename_all = "snake_case")]
pub enum ControlResponse {
    Success {
        request_id: String,
        /// Null when the CLI sends none, as it does for `apply_flag_settings`.
        #[serde(default)]
        response: Value,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    Error {
        request_id: String,
        error: String,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
}

/// Hook registration inside an initialize request. CLI spelling is camelCase.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HookMatcher {
    pub matcher: String,
    #[serde(rename = "hookCallbackIds")]
    pub hook_callback_ids: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A successful initialize response, decoded after request correlation. Additional
/// capability metadata (effort levels, styles and permission mode) stays in extra.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InitializeResponse {
    pub commands: Vec<Value>,
    pub models: Vec<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// What an initialize response's `capabilities` lists when the CLI answers `get_usage` while a turn runs.
pub const GET_USAGE_CAPABILITY: &str = "get_usage_detached_v1";

impl InitializeResponse {
    /// Whether its `capabilities` list `capability`.
    pub fn has_capability(&self, capability: &str) -> bool {
        self.extra
            .get("capabilities")
            .and_then(Value::as_array)
            .is_some_and(|listed| listed.iter().any(|item| item == capability))
    }
}

/// A successful `get_usage` response. `rate_limits` is null on a plan without limit windows (Claude Enterprise, an API
/// key, another provider), and on any plan until the session's first request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageReply {
    #[serde(default)]
    pub rate_limits: Option<UsageLimits>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The windows of a `UsageReply`: `five_hour`, `seven_day` and any other named one ([`UsageLimits::windows`]), and
/// the per-model ones, with the model's display name, in `model_scoped`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageLimits {
    #[serde(default)]
    pub model_scoped: Vec<ModelUsageWindow>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl UsageLimits {
    /// Its named windows, in its order, leaving out what isn't one (a null window, a field of another kind).
    pub fn windows(&self) -> impl Iterator<Item = (&str, UsageWindow)> {
        self.extra.iter().filter_map(|(name, value)| {
            Some((name.as_str(), serde_json::from_value(value.clone()).ok()?))
        })
    }
}

/// A window of `UsageLimits`: the share used, in percent, and when it resets (an RFC 3339 time).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageWindow {
    pub utilization: f64,
    #[serde(default)]
    pub resets_at: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A per-model window of `UsageLimits`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelUsageWindow {
    pub display_name: String,
    #[serde(flatten)]
    pub window: UsageWindow,
}

/// An answer to can_use_tool. Hook callbacks use their own hookSpecificOutput
/// JSON rather than this permission response shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "behavior", rename_all = "snake_case")]
pub enum PermissionResponse {
    Allow {
        #[serde(rename = "updatedInput")]
        updated_input: Value,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    Deny {
        message: String,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
}
