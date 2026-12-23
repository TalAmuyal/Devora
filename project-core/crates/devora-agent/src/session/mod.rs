//! A persistent Claude session over the typed protocol (ADR-009, ADR-012).
//!
//! The owner supplies all launch inputs and drains events independently of
//! command replies. Dropping the owner initiates shutdown. Explicit pause waits
//! for shutdown and returns the ID a later start can resume.
//!
//! One turn runs at a time. Concurrent submissions receive an error. Control
//! replies and stdin writes are bounded to 30 seconds. Pause gives an interrupted
//! turn five seconds to finish before terminating and reaping the process.
//!
//! Unexpected exit or control timeout gets one automatic restart. A successful turn re-arms
//! that recovery budget. Failed initialization and repeated crashes surface a
//! Failed event. Idle sessions have no timer. Before a conversation exists, a
//! restart selects a fresh UUID with --session-id. After a result or successful
//! resume, it uses the saved ID with --resume. An unfinished first turn is lost
//! when its process must be replaced.
//!
//! The caller's event loop owns history and context policy. Usage and compaction
//! boundaries are delivered directly from the CLI. Space-specific state stays
//! with the caller.

mod builtin_tools;
mod interruption;
mod judging;
mod launch;
mod saved;
pub mod tools;
mod tree;
mod worker;
mod worktrees;

use crate::protocol::{
    CompactMetadata, ControlRequest, InitializeResponse, Message, PermissionRequest,
};
pub use builtin_tools::ToolGroup;
use devora_app::log::Log;
pub use interruption::Interruption;
pub use launch::{Instructions, Plugin, Resume, SessionOptions};
pub use saved::{saved_model, saved_turn};
use serde_json::{Map, Value};
use std::future::Future;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
pub use tree::{stop_tree, CliProcess};
pub use worker::{check_version, LaunchFailure, VersionFailure};

/// Which CLI message supplied a token-usage update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageSource {
    Assistant,
    MessageStart,
    MessageDelta,
    Result,
}

/// Events for a session's owner. Wire messages remain available for the caller's
/// transcript/history policy, alongside lifecycle and interactive-control events.
#[derive(Debug, Clone)]
pub enum SessionEvent {
    /// A CLI process started (the first, or after a crash), before it is ready.
    Spawned(CliProcess),
    Ready {
        session_id: String,
        resumed: bool,
        capabilities: InitializeResponse,
    },
    Message(Message),
    PermissionRequested {
        request_id: String,
        question: PermissionRequest,
    },
    PermissionCancelled {
        request_id: String,
    },
    McpRequested {
        request_id: String,
        server_name: String,
        message: Value,
    },
    ToolJudged {
        tool_use_id: Option<String>,
        verdict: judgess::Verdict,
    },
    /// Something ended the running turn (Claude Code's `Interrupt` hook), before the result that ends it.
    Interrupted(Interruption),
    Usage {
        source: UsageSource,
        usage: Value,
    },
    Compacted(CompactMetadata),
    Warning(String),
    /// Where the account stands against its plan's limits, as the CLI reported it in a `rate_limit_event` or answered
    /// the `get_usage` Devora asks after each turn.
    PlanUsage(crate::plan::PlanUsage),
    /// A message of a kind Devora knows that didn't decode; once per problem (`Drift::key`) in a session.
    ProtocolDrift(Drift),
    Exited {
        code: Option<i32>,
        restarting: bool,
    },
    Stopped(StopInfo),
    Failed(String),
}

/// A message of a kind (and subtype) Devora knows that didn't decode (`SessionEvent::ProtocolDrift`), with the message
/// as it came. A message of a kind or subtype Devora doesn't know is no drift: it is only logged, since the CLI adds
/// them often and nothing breaks.
#[derive(Debug, Clone, PartialEq)]
pub struct Drift {
    pub kind: String,
    pub subtype: Option<String>,
    /// Why it didn't decode, as the decoder said it.
    pub error: String,
    pub message: Value,
}

impl Drift {
    /// What the chat's warning and the log say: its kind, subtype, and the decoder's error.
    pub fn text(&self) -> String {
        let mut text = format!("Claude protocol drift: known kind {}", self.kind);
        if let Some(subtype) = &self.subtype {
            text += &format!(", subtype {subtype}");
        }
        text + &format!(", decoded as Raw: {}", self.error)
    }

    /// What makes two drifts the same problem: their kind, subtype and class of error.
    pub fn key(&self) -> (String, Option<String>, String) {
        (self.kind.clone(), self.subtype.clone(), self.error_class())
    }

    /// The decoder's error without what it quotes from the message, which can be private, and without where in the
    /// message it was: "unknown variant `x`", "missing field `x`", "invalid type: string, expected u64". Drifts of one
    /// kind and subtype with the same class are the same problem.
    pub fn error_class(&self) -> String {
        let error = &self.error;
        let error = error.split(" at line ").next().unwrap_or(error);
        if error.starts_with("unknown variant ") {
            return error.split(", expected").next().unwrap_or(error).to_owned();
        }
        for prefix in ["invalid type: ", "invalid value: "] {
            if let Some(rest) = error.strip_prefix(prefix) {
                // serde_json writes "invalid type: string \"secret\", expected u64": keep the found type's name.
                let (found, expected) = rest.split_once(", expected ").unwrap_or((rest, "?"));
                let found = found.split_whitespace().next().unwrap_or(found);
                return format!("{prefix}{found}, expected {expected}");
            }
        }
        // Anything else passes through whole: serde_json's other errors name a field or a count, not a value; a decoder
        // with messages of its own needs its own branch here.
        error.to_owned()
    }
}

/// The keys whose text values name a message's shape rather than carry its content, kept by `shape`.
const SHAPE_KEYS: [&str; 3] = ["type", "subtype", "role"];

/// `message` with every text value replaced by its length, except those that name its shape: the `SHAPE_KEYS` of the
/// message, its `message` and the items of their `content`. Anywhere else (a tool's input, a tool result) such a key is
/// data like any other. What can be logged or reported of a message, which can hold conversation text.
pub fn shape(message: &Value) -> Value {
    shaped(message, true)
}

fn shaped(value: &Value, protocol: bool) -> Value {
    match value {
        Value::String(text) => Value::String(format!("<{} chars>", text.chars().count())),
        Value::Array(items) => {
            Value::Array(items.iter().map(|item| shaped(item, protocol)).collect())
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| {
                    let key = key.as_str();
                    let kept = match value {
                        Value::String(_) if protocol && SHAPE_KEYS.contains(&key) => value.clone(),
                        _ => shaped(value, protocol && matches!(key, "message" | "content")),
                    };
                    (key.to_owned(), kept)
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Whether the CLI completed clean shutdown or required forced termination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopInfo {
    pub session_id: String,
    /// True after a result or successful resume. Persist alongside the ID so
    /// an unfinished first session can reopen with a fresh UUID.
    pub has_conversation: bool,
    /// The CLI exited by itself within the stop's grace, whatever its exit code (it exits 1 after an interrupted turn),
    /// which it does once its background work has ended. Otherwise its whole process tree was stopped (`stop_tree`).
    pub graceful: bool,
    /// The stop interrupted a running turn.
    pub interrupted_turn: bool,
}

/// The answers supported by an inline permission question. Suggested rules are
/// taken from that question's CLI payload, preserving the intended scope.
#[derive(Debug, Clone)]
pub enum PermissionAnswer {
    Allow,
    Deny { message: String },
    AllowWithSuggestedRule,
}

type Reply<T> = oneshot::Sender<Result<T, String>>;

pub(super) enum Command {
    Control(ControlRequest, Reply<Value>),
    Turn {
        id: String,
        text: String,
        reply: Reply<()>,
    },
    Permission(String, PermissionAnswer, Reply<()>),
    Mcp(String, Value, Reply<()>),
    Pause(Option<Reply<StopInfo>>),
}

/// A cloneable command handle, independent of the task draining session events.
#[derive(Clone)]
pub struct SessionHandle {
    commands: mpsc::UnboundedSender<Command>,
}

impl SessionHandle {
    async fn call<T: Send + 'static>(
        &self,
        command: impl FnOnce(Reply<T>) -> Command,
    ) -> Result<T, String> {
        self.request(command).await
    }

    /// Queues `command` now, ahead of anything asked later, and answers once the session has.
    fn request<T>(
        &self,
        command: impl FnOnce(Reply<T>) -> Command,
    ) -> impl Future<Output = Result<T, String>> + Send + 'static
    where
        T: Send + 'static,
    {
        let (reply, received) = oneshot::channel();
        let sent = self
            .commands
            .send(command(reply))
            .map_err(|_| "session has stopped".to_owned());
        async move {
            sent?;
            received
                .await
                .map_err(|_| "session stopped before answering")?
        }
    }

    /// Pause while another task drains events, retaining the resumable ID.
    pub async fn pause(&self) -> Result<StopInfo, String> {
        self.call(|reply| Command::Pause(Some(reply))).await
    }

    /// Submit one turn, identified to the CLI by `id`. A session accepts the
    /// next turn after the result that answers this one.
    pub async fn send_turn(&self, id: String, text: String) -> Result<(), String> {
        self.call(|reply| Command::Turn { id, text, reply }).await
    }

    /// Interrupt a running turn while keeping the process available.
    pub async fn interrupt(&self) -> Result<Value, String> {
        self.call(|reply| Command::Control(ControlRequest::Interrupt { extra: Map::new() }, reply))
            .await
    }

    /// End one of the CLI's background tasks (`BackgroundTasksChanged`: a background shell, `local_bash`, or a
    /// subagent, `local_agent`) through the CLI: its processes stop, with no model turn for a shell, while a stopped
    /// subagent makes the CLI run a notification turn of its own. The pinned-CLI suite asserts both, and that the
    /// interrupted turn runs no tool.
    pub async fn stop_task(&self, task_id: String) -> Result<Value, String> {
        self.call(|reply| {
            Command::Control(
                ControlRequest::StopTask {
                    task_id,
                    extra: Map::new(),
                },
                reply,
            )
        })
        .await
    }

    /// Change permission mode through the CLI's control channel.
    pub async fn set_permission_mode(&self, mode: String) -> Result<Value, String> {
        self.call(|reply| {
            Command::Control(
                ControlRequest::SetPermissionMode {
                    mode,
                    extra: Map::new(),
                },
                reply,
            )
        })
        .await
    }

    /// Change the effort of subsequent turns, or with none go back to the model's default. Queued at once, as `set_model`
    /// is. A level the model doesn't take runs at the nearest one below it, and a model that takes none gets none: the CLI
    /// answers success either way (the pinned-CLI suite, from each request's `output_config.effort`), so a caller
    /// offers only the model's own levels (`ModelList::effort_levels`).
    pub fn set_effort(
        &self,
        effort: Option<String>,
    ) -> impl Future<Output = Result<Value, String>> + Send + 'static {
        self.request(move |reply| {
            Command::Control(
                ControlRequest::ApplyFlagSettings {
                    settings: serde_json::json!({ "effortLevel": effort }),
                    extra: Map::new(),
                },
                reply,
            )
        })
    }

    /// Change the model for subsequent turns.
    /// Queued at once, so a turn sent after this call runs on `model`.
    pub fn set_model(
        &self,
        model: String,
    ) -> impl Future<Output = Result<Value, String>> + Send + 'static {
        self.request(|reply| {
            Command::Control(
                ControlRequest::SetModel {
                    model: crate::protocol::Nullable::Value(model),
                    extra: Map::new(),
                },
                reply,
            )
        })
    }

    /// Answer a currently pending question. A late answer to a withdrawn question
    /// fails locally instead of sending a stale permission decision.
    pub async fn answer_permission(
        &self,
        request_id: String,
        answer: PermissionAnswer,
    ) -> Result<(), String> {
        self.call(|reply| Command::Permission(request_id, answer, reply))
            .await
    }

    /// Answer a pending in-process MCP request with a JSON-RPC response.
    /// The worker supplies the CLI control protocol's mcp_response wrapper.
    pub async fn answer_mcp(&self, request_id: String, response: Value) -> Result<(), String> {
        self.call(|reply| Command::Mcp(request_id, response, reply))
            .await
    }
}

/// Owns one session's worker and event stream. Commands are serialized by the
/// worker, with stdout/stderr drained while requests await their control replies.
pub struct Session {
    handle: SessionHandle,
    events: mpsc::UnboundedReceiver<SessionEvent>,
    worker: Option<JoinHandle<()>>,
    identity: watch::Receiver<String>,
}

impl Session {
    /// Validate the CLI version, launch it and wait for initialize to succeed.
    pub async fn start(options: SessionOptions, log: Arc<Log>) -> Result<Self, String> {
        check_version(&options)
            .await
            .map_err(|failure| failure.to_string())?;
        Self::launch(options, log)
            .await
            .map_err(|failure| failure.message)
    }

    /// [`Session::start`] for a caller that ran [`check_version`] itself, to say more about its failure, and that
    /// tells a Claude Code that exited before it was ready from a launch that failed otherwise.
    pub async fn launch(options: SessionOptions, log: Arc<Log>) -> Result<Self, LaunchFailure> {
        let session_id = options
            .resume
            .as_ref()
            .filter(|resume| resume.has_conversation)
            .map(|resume| resume.session_id.clone())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let (commands, received) = mpsc::unbounded_channel();
        let (events, event_stream) = mpsc::unbounded_channel();
        let (ready, initialized) = oneshot::channel();
        let (identity_sender, identity) = watch::channel(session_id);
        let worker = tokio::spawn(worker::run(
            options,
            identity_sender,
            log,
            received,
            events,
            ready,
        ));
        let session = Self {
            handle: SessionHandle { commands },
            events: event_stream,
            worker: Some(worker),
            identity,
        };
        initialized
            .await
            .map_err(|_| LaunchFailure::from("session stopped during initialize"))??;
        Ok(session)
    }

    pub fn handle(&self) -> SessionHandle {
        self.handle.clone()
    }

    /// The current CLI identity, including a fresh ID selected during recovery.
    pub fn session_id(&self) -> String {
        self.identity.borrow().clone()
    }

    pub async fn next_event(&mut self) -> Option<SessionEvent> {
        self.events.recv().await
    }

    /// Interrupt an active turn, stop the process, and retain its resumable ID.
    /// Final events remain readable until next_event returns None.
    pub async fn pause(&mut self) -> Result<StopInfo, String> {
        let result = self.handle.pause().await;
        if let Some(worker) = self.worker.take() {
            worker
                .await
                .map_err(|error| format!("session worker stopped unexpectedly: {error}"))?;
        }
        result
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.worker.is_some() {
            let _ = self.handle.commands.send(Command::Pause(None));
        }
    }
}
