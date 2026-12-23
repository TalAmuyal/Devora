use super::tree::{stop_tree, CliProcess};
use super::{
    interruption, judging, tools, worktrees, Command, Drift, PermissionAnswer, Reply, SessionEvent,
    SessionOptions, StopInfo, ToolGroup, UsageSource,
};
use crate::plan::PlanUsage;
use crate::protocol::*;
use devora_app::log::{Level, Log};
use devora_platform::processes::SystemProcessTable;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{timeout, Instant};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const STOP_GRACE: Duration = Duration::from_secs(5);
/// How long an exited CLI's stderr is still read for, whatever keeps arriving on it.
const STDERR_DRAIN: Duration = Duration::from_secs(1);
const CALLBACK: &str = "devora-judgess";

#[cfg(panic = "abort")]
compile_error!("agent sessions require panic=unwind so a Judgess panic can abstain");

/// Why a launch didn't get a session ready.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchFailure {
    pub message: String,
    /// Claude Code ran, and exited before it was ever ready: with a session to resume, that is how it fails to find
    /// it. False for a launch that failed any other way, such as one whose program couldn't be run.
    pub exited_before_ready: bool,
}

impl std::fmt::Display for LaunchFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<String> for LaunchFailure {
    fn from(message: String) -> Self {
        Self {
            message,
            exited_before_ready: false,
        }
    }
}

impl From<&str> for LaunchFailure {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

/// Why a program fails the version check.
#[derive(Debug)]
pub enum VersionFailure {
    /// It didn't answer `--version` as Claude Code does, with what happened: not Claude Code, or a wrapper that
    /// doesn't pass the argument through.
    NoAnswer(String),
    /// It's a Claude Code that Devora doesn't support.
    Unsupported(String),
}

impl std::fmt::Display for VersionFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::NoAnswer(message) | Self::Unsupported(message)) = self;
        f.write_str(message)
    }
}

/// Runs `options`' program with `--version`, as a session would run it, and checks that a supported Claude Code
/// answers.
pub async fn check_version(options: &SessionOptions) -> Result<(), VersionFailure> {
    let no_answer = |message: String| VersionFailure::NoAnswer(message);
    let output = timeout(
        REQUEST_TIMEOUT,
        tokio::process::Command::new(&options.program)
            .arg("--version")
            .current_dir(&options.working_directory)
            .env_clear()
            .envs(&options.environment)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| no_answer("Claude version check timed out".into()))?
    .map_err(|error| no_answer(format!("couldn't check Claude version: {error}")))?;
    if !output.status.success() {
        return Err(no_answer(format!(
            "Claude version check exited with {}",
            output.status
        )));
    }
    let answer = String::from_utf8_lossy(&output.stdout);
    if !crate::version::is_cli_version(&answer) {
        return Err(no_answer(format!(
            "unrecognized Claude Code version: {:?}",
            answer.trim()
        )));
    }
    crate::version::check_cli_version(&answer).map_err(VersionFailure::Unsupported)
}

struct Process {
    child: Child,
    /// The CLI's identity, for stopping its whole process tree.
    cli: Option<CliProcess>,
    stdin: Option<ChildStdin>,
    stdout: Lines<BufReader<ChildStdout>>,
    stderr: Lines<BufReader<ChildStderr>>,
    stderr_open: bool,
    /// A write to its input found it closed, which is what a CLI that exited leaves.
    input_broken: bool,
}

/// How a CLI that closed its output or its input ended.
#[derive(Debug, PartialEq)]
enum Exit {
    /// By itself, with what it still said on stderr.
    Exited {
        code: Option<i32>,
        said: Vec<String>,
    },
    /// It didn't exit in time and was killed, with what went wrong killing it.
    Killed(Option<String>),
}

impl Process {
    fn spawn(
        options: &SessionOptions,
        id: &str,
        resume: bool,
        model: &str,
        mode: &str,
    ) -> Result<Self, String> {
        let launch = options.launch(id, resume, model, mode)?;
        let mut child = tokio::process::Command::new(&options.program)
            .args(launch.args)
            .env_clear()
            .envs(launch.env)
            .current_dir(&options.working_directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| format!("couldn't start Claude: {error}"))?;
        let cli = child
            .id()
            .and_then(|pid| CliProcess::of(&SystemProcessTable, pid));
        Ok(Self {
            cli,
            stdin: child.stdin.take(),
            stdout: BufReader::new(child.stdout.take().expect("piped stdout")).lines(),
            stderr: BufReader::new(child.stderr.take().expect("piped stderr")).lines(),
            stderr_open: true,
            input_broken: false,
            child,
        })
    }

    /// Waits for a CLI that closed its output or its input to exit, and reads what it still said.
    async fn exit(&mut self) -> Result<Exit, String> {
        self.stdin.take();
        let status = match timeout(STOP_GRACE, self.child.wait()).await {
            Ok(status) => status.map_err(|error| format!("couldn't reap Claude: {error}"))?,
            Err(_) => return Ok(Exit::Killed(self.kill().await)),
        };
        // What it said on its way out may still be unread. Something it left behind may hold the
        // pipe and keep writing, so the reading as a whole has a deadline.
        let drained = Instant::now() + STDERR_DRAIN;
        let mut said = Vec::new();
        while self.stderr_open {
            match tokio::time::timeout_at(drained, self.stderr.next_line()).await {
                Ok(Ok(Some(line))) => said.push(line),
                _ => self.stderr_open = false,
            }
        }
        Ok(Exit::Exited {
            code: status.code(),
            said,
        })
    }

    async fn send(&mut self, message: Message) -> Result<(), String> {
        let mut line = serde_json::to_vec(&message).map_err(|error| error.to_string())?;
        line.push(b'\n');
        let stdin = self.stdin.as_mut().ok_or("session input is closed")?;
        let result = match timeout(REQUEST_TIMEOUT, stdin.write_all(&line)).await {
            Ok(result) => result.map_err(|error| {
                self.input_broken = error.kind() == std::io::ErrorKind::BrokenPipe;
                format!("couldn't write to Claude: {error}")
            }),
            Err(_) => Err("Claude input write timed out".into()),
        };
        if result.is_err() {
            self.stdin.take();
        }
        result
    }

    /// A forced stop: the CLI and every process under it, since its background
    /// shells would otherwise run on unheard from (`stop_tree`). Returns what
    /// went wrong stopping the tree, for the log.
    async fn kill(&mut self) -> Option<String> {
        self.stdin.take();
        let problem = match self.cli {
            Some(cli) => {
                tokio::task::spawn_blocking(move || stop_tree(&SystemProcessTable, cli, STOP_GRACE))
                    .await
                    .map_err(|error| error.to_string())
                    .and_then(|stopped| stopped)
                    .err()
                    .map(|error| format!("couldn't stop Claude's processes: {error}"))
            }
            None => None,
        };
        // Reaps it, or kills it if its tree couldn't be stopped.
        let _ = self.child.kill().await;
        problem
    }
}

struct Pending {
    request: ControlRequest,
    reply: Option<Reply<Value>>,
    deadline: Instant,
}

struct Stopping {
    reply: Option<Reply<StopInfo>>,
    deadline: Instant,
    interrupt_pending: bool,
    /// A turn was running when the stop began, so it was interrupted.
    interrupted_turn: bool,
}

struct Worker {
    options: SessionOptions,
    id: String,
    identity: watch::Sender<String>,
    log: Arc<Log>,
    events: mpsc::UnboundedSender<SessionEvent>,
    ready: Option<oneshot::Sender<Result<(), LaunchFailure>>>,
    /// The failure under way is the CLI exiting before it was ever ready.
    exited_before_ready: bool,
    initialized: bool,
    ever_ready: bool,
    /// The ID of the turn we sent and the CLI hasn't answered yet.
    active_turn: Option<String>,
    has_conversation: bool,
    model: String,
    mode: String,
    sequence: u64,
    controls: HashMap<String, Pending>,
    /// The `get_usage` requests sent and not answered yet. Not in `controls`: one unanswered must not time out the CLI,
    /// so they have no deadline, and a reply that never comes is never missed.
    usage_requests: HashSet<String>,
    /// The CLI answers `get_usage` (`GET_USAGE_CAPABILITY`), which is asked after each turn.
    asks_usage: bool,
    /// What the CLI last reported of the plan's limits.
    plan: PlanUsage,
    questions: HashMap<String, PermissionRequest>,
    mcp: HashSet<String>,
    /// The protocol drifts this session has shown (`Drift::key`).
    warned: HashSet<(String, Option<String>, String)>,
    /// The kinds and subtypes of the unrecognized messages this session has logged (`unrecognized`), each once.
    unrecognized: HashSet<(String, Option<String>)>,
    stopping: Option<Stopping>,
    crash_restarts: usize,
    /// The last non-blank line the CLI wrote to stderr.
    last_stderr: Option<String>,
}

/// The CLI as a stop's log lines name it: by its pid, which the space's own lines don't know.
fn described(cli: Option<CliProcess>) -> String {
    cli.map_or("Claude".into(), |cli| format!("Claude (pid {})", cli.pid))
}

fn next_deadline(
    controls: &HashMap<String, Pending>,
    stopping: &Option<Stopping>,
) -> Option<Instant> {
    controls
        .values()
        .map(|pending| pending.deadline)
        .chain(stopping.iter().map(|stop| stop.deadline))
        .min()
}

enum End {
    Eof(Option<i32>, bool),
    ForcedStop,
    Unresponsive,
}

pub(super) async fn run(
    options: SessionOptions,
    identity: watch::Sender<String>,
    log: Arc<Log>,
    mut commands: mpsc::UnboundedReceiver<Command>,
    events: mpsc::UnboundedSender<SessionEvent>,
    ready: oneshot::Sender<Result<(), LaunchFailure>>,
) {
    let mut worker = Worker {
        model: options.model.clone(),
        mode: options.permission_mode.clone(),
        has_conversation: options
            .resume
            .as_ref()
            .is_some_and(|resume| resume.has_conversation),
        options,
        id: identity.borrow().clone(),
        identity: identity.clone(),
        log,
        events,
        ready: Some(ready),
        initialized: false,
        ever_ready: false,
        active_turn: None,
        sequence: 0,
        controls: HashMap::new(),
        usage_requests: HashSet::new(),
        asks_usage: false,
        plan: PlanUsage::default(),
        questions: HashMap::new(),
        mcp: HashSet::new(),
        warned: HashSet::new(),
        unrecognized: HashSet::new(),
        stopping: None,
        crash_restarts: 0,
        last_stderr: None,
        exited_before_ready: false,
    };
    loop {
        let resume = worker.has_conversation;
        let mut process = match Process::spawn(
            &worker.options,
            &worker.id,
            resume,
            &worker.model,
            &worker.mode,
        ) {
            Ok(process) => process,
            Err(error) => {
                worker.fail(error);
                return;
            }
        };
        // One that exited at once has nothing to record; its exit is reported as usual.
        if let Some(cli) = process.cli {
            worker.emit(SessionEvent::Spawned(cli));
        }
        let initialize = ControlRequest::Initialize {
            hooks: Nullable::Value(BTreeMap::from_iter(
                [(
                    "PreToolUse".into(),
                    vec![HookMatcher {
                        matcher: "^(?!ExitPlanMode$).*".into(),
                        hook_callback_ids: vec![CALLBACK.into()],
                        extra: Map::new(),
                    }],
                )]
                .into_iter()
                .chain([(
                    "Interrupt".into(),
                    vec![HookMatcher {
                        matcher: String::new(),
                        hook_callback_ids: vec![interruption::INTERRUPT.into()],
                        extra: Map::new(),
                    }],
                )])
                .chain((!worker.options.may_use(ToolGroup::Worktrees)).then(|| {
                    (
                        "WorktreeCreate".into(),
                        vec![HookMatcher {
                            matcher: String::new(),
                            hook_callback_ids: vec![worktrees::WORKTREE_CREATE.into()],
                            extra: Map::new(),
                        }],
                    )
                })),
            )),
            // The server of Devora's own tools, which the CLI then reaches over `mcp_message`.
            extra: if worker.options.tools.is_empty() {
                Map::new()
            } else {
                Map::from_iter([("sdkMcpServers".into(), json!([tools::SERVER]))])
            },
        };
        let result = match worker.control(&mut process, initialize, None).await {
            Ok(()) => worker.serve(&mut process, &mut commands, resume).await,
            Err(error) => Err(error),
        };
        // A CLI that exited leaves its input closed, and a write may find that before its output is read to the
        // end: what happened is the exit, with what it said, and not the write.
        let result = match result {
            Err(error) if process.input_broken => match worker.exited(&mut process).await {
                // It was still running after the limit, so it didn't exit: the write is what failed.
                Ok(End::Eof(_, false)) => Err(error),
                ended => ended,
            },
            result => result,
        };
        let result = if matches!(result, Ok(End::Unresponsive)) {
            worker.warn("Claude control request timed out; terminating it".into());
            if let Some(problem) = process.kill().await {
                worker.warn(problem);
            }
            Ok(End::Eof(None, false))
        } else {
            result
        };
        match result {
            Ok(End::ForcedStop) => {
                if let Some(problem) = process.kill().await {
                    worker.warn(problem);
                }
                worker.finish_stop(false);
                return;
            }
            Ok(End::Eof(code, graceful)) if worker.stopping.is_some() => {
                worker.log.write(
                    Level::Info,
                    &format!(
                        "{} exited {}, with code {code:?}",
                        described(process.cli),
                        if graceful {
                            "by itself"
                        } else {
                            "only once killed"
                        }
                    ),
                );
                worker.emit(SessionEvent::Exited {
                    code,
                    restarting: false,
                });
                worker.finish_stop(graceful);
                return;
            }
            Ok(End::Eof(code, _)) => {
                let restart = worker.ever_ready && worker.crash_restarts == 0;
                worker.emit(SessionEvent::Exited {
                    code,
                    restarting: restart,
                });
                worker.clear_pending("Claude exited");
                if !restart {
                    worker.exited_before_ready = !worker.ever_ready;
                    // One that never got ready says why on stderr, if it says anything (a session it can't resume).
                    let why = match (worker.ever_ready, worker.last_stderr.take()) {
                        (true, _) => "Claude exited and could not be recovered".into(),
                        (false, Some(said)) => {
                            format!("Claude Code exited before it was ready: {said}")
                        }
                        (false, None) => "Claude Code exited before it was ready".into(),
                    };
                    worker.fail(why);
                    return;
                }
                worker.crash_restarts += 1;
                worker.initialized = false;
                worker.active_turn = None;
                if !worker.has_conversation {
                    worker.id = uuid::Uuid::new_v4().to_string();
                    worker.identity.send_replace(worker.id.clone());
                }
            }
            Err(error) => {
                if let Some(problem) = process.kill().await {
                    worker.warn(problem);
                }
                worker.fail(error);
                return;
            }
            Ok(End::Unresponsive) => unreachable!("converted to an exit above"),
        }
    }
}

impl Worker {
    /// The PreToolUse hook's refusal of a call it doesn't leave to Judgess, if it refuses `input`'s.
    fn refusal(&self, input: &Value) -> Option<Value> {
        tools::refusal(input).or_else(|| {
            (!self.options.may_use(ToolGroup::Worktrees)).then(|| worktrees::refusal(input))?
        })
    }

    fn emit(&self, event: SessionEvent) {
        let _ = self.events.send(event);
    }

    /// A line of the CLI's stderr: logged, and kept as the last thing it said.
    fn stderr(&mut self, line: String) {
        if !line.trim().is_empty() {
            self.last_stderr = Some(line.trim().to_owned());
        }
        self.warn(format!("Claude stderr: {line}"));
    }

    fn warn(&self, message: String) {
        self.log.write(Level::Warn, &message);
        self.emit(SessionEvent::Warning(message));
    }

    fn clear_pending(&mut self, reason: &str) {
        for (_, pending) in self.controls.drain() {
            if let Some(reply) = pending.reply {
                let _ = reply.send(Err(reason.into()));
            }
        }
        let questions: Vec<_> = self.questions.drain().map(|(id, _)| id).collect();
        for request_id in questions {
            self.emit(SessionEvent::PermissionCancelled { request_id });
        }
        self.mcp.clear();
        self.usage_requests.clear();
        // A restarted CLI reports anew: what the ended one reported isn't its own.
        self.plan = PlanUsage::default();
    }

    fn fail(&mut self, error: String) {
        self.clear_pending(&error);
        if let Some(ready) = self.ready.take() {
            let _ = ready.send(Err(LaunchFailure {
                message: error.clone(),
                exited_before_ready: self.exited_before_ready,
            }));
        }
        if let Some(stopping) = self.stopping.take() {
            if let Some(reply) = stopping.reply {
                let _ = reply.send(Err(error.clone()));
            }
        }
        // The session's owner decides where the user sees it; here it's only logged.
        self.log.write(Level::Error, &error);
        self.emit(SessionEvent::Failed(error));
    }

    fn finish_stop(&mut self, graceful: bool) {
        self.clear_pending("session paused");
        if let Some(ready) = self.ready.take() {
            let _ = ready.send(Err("session paused before initialize".into()));
        }
        let info = StopInfo {
            session_id: self.id.clone(),
            has_conversation: self.has_conversation,
            graceful,
            interrupted_turn: self
                .stopping
                .as_ref()
                .is_some_and(|stopping| stopping.interrupted_turn),
        };
        if let Some(stopping) = self.stopping.take() {
            if let Some(reply) = stopping.reply {
                let _ = reply.send(Ok(info.clone()));
            }
        }
        self.emit(SessionEvent::Stopped(info));
    }

    async fn control(
        &mut self,
        process: &mut Process,
        request: ControlRequest,
        reply: Option<Reply<Value>>,
    ) -> Result<(), String> {
        self.sequence += 1;
        let request_id = format!("devora-{}", self.sequence);
        process
            .send(Message::request(request_id.clone(), request.clone()))
            .await?;
        self.controls.insert(
            request_id,
            Pending {
                request,
                reply,
                deadline: Instant::now() + REQUEST_TIMEOUT,
            },
        );
        Ok(())
    }

    /// The end of a CLI that closed its output or its input.
    async fn exited(&mut self, process: &mut Process) -> Result<End, String> {
        match process.exit().await? {
            Exit::Exited { code, said } => {
                for line in said {
                    self.stderr(line);
                }
                // It exited by itself, so the stop was graceful whatever its code:
                // the CLI exits 1 after an interrupted turn, which isn't a forced stop.
                Ok(End::Eof(code, true))
            }
            Exit::Killed(problem) => {
                if let Some(problem) = problem {
                    self.warn(problem);
                }
                Ok(End::Eof(None, false))
            }
        }
    }

    fn close_if_stopped(&self, process: &mut Process) {
        if self
            .stopping
            .as_ref()
            .is_some_and(|stop| !stop.interrupt_pending)
            && self.active_turn.is_none()
            && process.stdin.take().is_some()
        {
            self.log.write(
                Level::Info,
                &format!("Closed the input of {}", described(process.cli)),
            );
        }
    }

    async fn serve(
        &mut self,
        process: &mut Process,
        commands: &mut mpsc::UnboundedReceiver<Command>,
        resumed: bool,
    ) -> Result<End, String> {
        let mut commands_open = true;
        loop {
            let deadline = next_deadline(&self.controls, &self.stopping);
            tokio::select! {
                command = commands.recv(), if commands_open => {
                    match command {
                        Some(command) => self.command(process,command).await?,
                        None => {
                            commands_open = false;
                            self.pause(process,None).await?;
                        }
                    }
                }
                line = process.stdout.next_line() => {
                    match line.map_err(|error|format!("Claude stdout failed: {error}"))? {
                        Some(line) => {
                            let message = Message::parse(&line).map_err(|error|format!("invalid Claude protocol JSON: {error}"))?;
                            self.message(process,message,resumed).await?;
                        }
                        None => return self.exited(process).await,
                    }
                }
                line = process.stderr.next_line(), if process.stderr_open => {
                    match line {
                        Ok(Some(line)) => self.stderr(line),
                        Ok(None) => process.stderr_open=false,
                        Err(error) => { process.stderr_open=false; self.warn(format!("Claude stderr failed: {error}")); }
                    }
                }
                _ = tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => {
                    if self.stopping.as_ref().is_some_and(|stop|stop.deadline<=Instant::now()) {
                        self.warn("Claude did not stop within the grace period; terminating it".into());
                        return Ok(End::ForcedStop);
                    }
                    return Ok(End::Unresponsive);
                }
            }
            self.close_if_stopped(process);
        }
    }

    async fn pause(
        &mut self,
        process: &mut Process,
        reply: Option<Reply<StopInfo>>,
    ) -> Result<(), String> {
        if self.stopping.is_some() {
            if let Some(reply) = reply {
                let _ = reply.send(Err("session is already pausing".into()));
            }
            return Ok(());
        }
        self.stopping = Some(Stopping {
            reply,
            deadline: Instant::now() + STOP_GRACE,
            interrupt_pending: self.active_turn.is_some(),
            interrupted_turn: self.active_turn.is_some(),
        });
        self.log.write(
            Level::Info,
            &format!(
                "Stopping {}: {}",
                described(process.cli),
                if self.active_turn.is_some() {
                    "interrupting its turn first"
                } else {
                    "closing its input"
                }
            ),
        );
        if self.active_turn.is_some() {
            self.control(
                process,
                ControlRequest::Interrupt { extra: Map::new() },
                None,
            )
            .await?;
        }
        Ok(())
    }

    async fn command(&mut self, process: &mut Process, command: Command) -> Result<(), String> {
        if let Command::Pause(reply) = command {
            return self.pause(process, reply).await;
        }
        let unavailable = if self.stopping.is_some() {
            Some("session is pausing")
        } else if !self.initialized {
            Some("session is initializing or recovering")
        } else {
            None
        };
        match command {
            Command::Control(request, reply) => {
                if let Some(error) = unavailable {
                    let _ = reply.send(Err(error.into()));
                } else {
                    self.control(process, request, Some(reply)).await?;
                }
            }
            Command::Turn { id, text, reply } => {
                let result = if let Some(error) = unavailable {
                    Err(error.into())
                } else if self.active_turn.is_some() {
                    // A guard: an agent space's actor holds a prompt that meets a turn it sent until that turn ends.
                    Err("a turn is already running".into())
                } else {
                    process
                        .send(Message::user_text(self.id.clone(), id.clone(), text))
                        .await
                        .map(|()| {
                            self.active_turn = Some(id);
                        })
                };
                let failed = result.is_err() && unavailable.is_none() && self.active_turn.is_none();
                let error = result.as_ref().err().cloned();
                let _ = reply.send(result);
                if failed {
                    return Err(error.unwrap_or_else(|| "session write failed".into()));
                }
            }
            Command::Permission(id, answer, reply) => {
                let result = if let Some(error) = unavailable {
                    Err(error.into())
                } else {
                    self.permission(process, &id, answer).await
                };
                let _ = reply.send(result);
            }
            Command::Mcp(id, response, reply) => {
                let result = if let Some(error) = unavailable {
                    Err(error.into())
                } else if !self.mcp.contains(&id) {
                    Err("MCP request is no longer pending".into())
                } else {
                    process
                        .send(Message::success(
                            id.clone(),
                            json!({"mcp_response": response}),
                        ))
                        .await
                        .map(|()| {
                            self.mcp.remove(&id);
                        })
                };
                let _ = reply.send(result);
            }
            Command::Pause(_) => unreachable!("handled before command dispatch"),
        }
        if process.stdin.is_none() && self.stopping.is_none() {
            return Err("Claude input closed while handling a command".into());
        }
        Ok(())
    }

    async fn permission(
        &mut self,
        process: &mut Process,
        id: &str,
        answer: PermissionAnswer,
    ) -> Result<(), String> {
        let question = self
            .questions
            .get(id)
            .ok_or("permission question is no longer pending")?;
        let answer = match answer {
            PermissionAnswer::Allow => PermissionResponse::Allow {
                updated_input: question.input.clone(),
                extra: Map::new(),
            },
            PermissionAnswer::Deny { message } => PermissionResponse::Deny {
                message,
                extra: Map::new(),
            },
            PermissionAnswer::AllowWithSuggestedRule => {
                let rules = question
                    .permission_suggestions()
                    .filter(|rules| !rules.is_empty())
                    .ok_or("question has no suggested permission rule")?;
                PermissionResponse::Allow {
                    updated_input: question.input.clone(),
                    extra: Map::from_iter([("updatedPermissions".into(), json!(rules))]),
                }
            }
        };
        let response = serde_json::to_value(answer).map_err(|error| error.to_string())?;
        process.send(Message::success(id.into(), response)).await?;
        self.questions.remove(id);
        Ok(())
    }

    async fn response(&mut self, response: &ControlResponse, resumed: bool) -> Result<(), String> {
        let (id, result) = match response {
            ControlResponse::Success {
                request_id,
                response,
                ..
            } => (request_id, Ok(response.clone())),
            ControlResponse::Error {
                request_id, error, ..
            } => (request_id, Err(error.clone())),
        };
        if self.usage_requests.remove(id) {
            self.usage_answered(result);
            return Ok(());
        }
        let Some(pending) = self.controls.remove(id) else {
            return Ok(());
        };
        if let Ok(value) = &result {
            match &pending.request {
                ControlRequest::Initialize { .. } => {
                    let capabilities: InitializeResponse = serde_json::from_value(value.clone())
                        .map_err(|error| format!("invalid initialize response: {error}"))?;
                    self.asks_usage = capabilities.has_capability(GET_USAGE_CAPABILITY);
                    self.initialized = true;
                    self.ever_ready = true;
                    self.has_conversation |= resumed;
                    self.emit(SessionEvent::Ready {
                        session_id: self.id.clone(),
                        resumed,
                        capabilities,
                    });
                    if let Some(ready) = self.ready.take() {
                        let _ = ready.send(Ok(()));
                    }
                }
                ControlRequest::SetPermissionMode { mode, .. } => self.mode = mode.clone(),
                ControlRequest::SetModel {
                    model: Nullable::Value(model),
                    ..
                } => self.model = model.clone(),
                // Remembered as the model is, so a CLI restarted after a crash runs the effort the user set.
                ControlRequest::ApplyFlagSettings { settings, .. } => {
                    if let Some(level) = settings.get("effortLevel") {
                        self.options.effort = level.as_str().map(str::to_owned);
                    }
                }
                _ => {}
            }
        } else if matches!(pending.request, ControlRequest::Initialize { .. }) {
            return Err(format!("Claude initialize failed: {}", result.unwrap_err()));
        }
        if pending.reply.is_none() && matches!(pending.request, ControlRequest::Interrupt { .. }) {
            if let Some(stop) = self.stopping.as_mut() {
                stop.interrupt_pending = false;
            }
        }
        if let Some(reply) = pending.reply {
            let _ = reply.send(result);
        }
        Ok(())
    }

    async fn message(
        &mut self,
        process: &mut Process,
        message: Message,
        resumed: bool,
    ) -> Result<(), String> {
        if let Some(drift) = drift(&message) {
            if self.warned.insert(drift.key()) {
                self.log.write(Level::Warn, &drift.text());
                self.emit(SessionEvent::ProtocolDrift(drift));
            }
        } else if let Some(key) = unrecognized(&message) {
            if self.unrecognized.insert(key.clone()) {
                self.log
                    .write(Level::Info, &unrecognized_line(&key, &json!(message)));
            }
        }
        match &message {
            Message::Known(KnownMessage::ControlResponse {
                response: Extensible::Known(response),
                ..
            }) => self.response(response, resumed).await?,
            Message::Known(KnownMessage::ControlRequest {
                request_id,
                request: Extensible::Known(request),
                ..
            }) => match request {
                ControlRequest::HookCallback {
                    callback_id,
                    input,
                    tool_use_id,
                    ..
                } if callback_id == CALLBACK && self.refusal(input).is_some() => {
                    let output = self.refusal(input).expect("checked");
                    process
                        .send(Message::success(request_id.clone(), output))
                        .await?;
                }
                ControlRequest::HookCallback {
                    callback_id,
                    input,
                    tool_use_id,
                    ..
                } if callback_id == CALLBACK => {
                    let (verdict, output) = judging::judge(input);
                    let tool_use_id = match tool_use_id {
                        Nullable::Value(id) => Some(id.clone()),
                        Nullable::Null(()) => None,
                    };
                    self.emit(SessionEvent::ToolJudged {
                        tool_use_id,
                        verdict,
                    });
                    process
                        .send(Message::success(request_id.clone(), output))
                        .await?;
                }
                ControlRequest::HookCallback {
                    callback_id, input, ..
                } if callback_id == interruption::INTERRUPT => {
                    if let Some(interruption) = interruption::Interruption::read(input) {
                        self.emit(SessionEvent::Interrupted(interruption));
                    }
                    process
                        .send(Message::success(request_id.clone(), json!({})))
                        .await?;
                }
                ControlRequest::HookCallback { callback_id, .. }
                    if callback_id == worktrees::WORKTREE_CREATE =>
                {
                    process
                        .send(Message::success(
                            request_id.clone(),
                            worktrees::creation_refused(),
                        ))
                        .await?;
                }
                ControlRequest::CanUseTool(question) => {
                    let question = tools::without_standing_rule(question.clone());
                    self.questions.insert(request_id.clone(), question.clone());
                    self.emit(SessionEvent::PermissionRequested {
                        request_id: request_id.clone(),
                        question: question.clone(),
                    });
                }
                ControlRequest::McpMessage {
                    server_name,
                    message,
                    ..
                } if server_name == tools::SERVER
                    && tools::answer(message, &self.options.tools).is_some() =>
                {
                    let answer = tools::answer(message, &self.options.tools).expect("checked");
                    // The CLI greets the server unasked, right after it starts: a pause may have closed its input
                    // by then, and it is exiting anyway.
                    if process.stdin.is_some() {
                        process
                            .send(Message::success(
                                request_id.clone(),
                                json!({"mcp_response": answer}),
                            ))
                            .await?;
                    }
                }
                ControlRequest::McpMessage {
                    server_name,
                    message,
                    ..
                } => {
                    self.mcp.insert(request_id.clone());
                    self.emit(SessionEvent::McpRequested {
                        request_id: request_id.clone(),
                        server_name: server_name.clone(),
                        message: message.clone(),
                    });
                }
                _ => {
                    process
                        .send(Message::Known(KnownMessage::ControlResponse {
                            response: Extensible::Known(ControlResponse::Error {
                                request_id: request_id.clone(),
                                error: "unsupported CLI control request".into(),
                                extra: Map::new(),
                            }),
                            extra: Map::new(),
                        }))
                        .await?;
                }
            },
            Message::Known(KnownMessage::ControlRequest {
                request_id,
                request: Extensible::Raw(_),
                ..
            }) => {
                process
                    .send(Message::Known(KnownMessage::ControlResponse {
                        response: Extensible::Known(ControlResponse::Error {
                            request_id: request_id.clone(),
                            error: "unsupported CLI control request".into(),
                            extra: Map::new(),
                        }),
                        extra: Map::new(),
                    }))
                    .await?;
            }
            Message::Known(KnownMessage::ControlCancelRequest { request_id, .. }) => {
                if self.questions.remove(request_id).is_some() {
                    self.emit(SessionEvent::PermissionCancelled {
                        request_id: request_id.clone(),
                    });
                }
                self.mcp.remove(request_id);
            }
            // Usage is the agent's own context: a subagent's messages report the subagent's.
            Message::Known(KnownMessage::Assistant { message: turn, .. })
                if message.is_main_thread() =>
            {
                self.usage(UsageSource::Assistant, turn.extra.get("usage"))
            }
            Message::Known(KnownMessage::StreamEvent {
                event: Extensible::Known(event),
                ..
            }) if message.is_main_thread() => match event {
                StreamEvent::MessageStart { message, .. } => {
                    self.usage(UsageSource::MessageStart, message.extra.get("usage"))
                }
                StreamEvent::MessageDelta { usage, .. } => self.usage(
                    UsageSource::MessageDelta,
                    Some(&serde_json::to_value(usage).map_err(|error| error.to_string())?),
                ),
                _ => {}
            },
            Message::Known(KnownMessage::System(System::Init { session_id, .. })) => {
                if session_id != &self.id {
                    return Err("Claude started with a different session identity".into());
                }
            }
            Message::Known(KnownMessage::System(System::CompactBoundary {
                compact_metadata,
                ..
            })) => self.emit(SessionEvent::Compacted(compact_metadata.clone())),
            // A hook that fails leaves the session running and gives the model nothing of its output, so only the log
            // shows it: Devora's own SessionStart hook (the memory core) among them.
            Message::Known(KnownMessage::System(System::HookResponse {
                hook_name,
                hook_event,
                extra,
                ..
            })) if extra.get("outcome").and_then(Value::as_str) == Some("error") => {
                self.log.write(
                    Level::Warn,
                    &format!(
                        "a {hook_event} hook failed ({hook_name}): exit code {}, stderr: {}",
                        extra.get("exit_code").unwrap_or(&Value::Null),
                        extra
                            .get("stderr")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .trim()
                    ),
                );
            }
            Message::Known(KnownMessage::Result(result)) => {
                if self
                    .active_turn
                    .as_deref()
                    .is_some_and(|id| result.answers(id))
                {
                    self.active_turn = None;
                }
                self.has_conversation = true;
                if !result.is_error {
                    self.crash_restarts = 0;
                }
                self.usage(
                    UsageSource::Result,
                    Some(&serde_json::to_value(&result.usage).map_err(|error| error.to_string())?),
                );
                self.ask_usage(process).await;
            }
            Message::Known(KnownMessage::RateLimitEvent {
                rate_limit_info, ..
            }) => {
                // Where the CLI answers get_usage, its windows come from there alone, so they aren't renamed mid-turn.
                let plan = if self.asks_usage {
                    self.plan.with_rate_limit(rate_limit_info)
                } else {
                    PlanUsage::from_rate_limit(rate_limit_info)
                };
                self.plan_reported(plan);
            }
            _ => {}
        }
        self.emit(SessionEvent::Message(message));
        Ok(())
    }

    /// Not while stopping, when the CLI is about to exit.
    async fn ask_usage(&mut self, process: &mut Process) {
        if !self.asks_usage || self.stopping.is_some() || process.stdin.is_none() {
            return;
        }
        self.sequence += 1;
        let request_id = format!("devora-{}", self.sequence);
        match process
            .send(Message::request(
                request_id.clone(),
                ControlRequest::GetUsage {
                    skip_behaviors: true,
                    extra: Map::new(),
                },
            ))
            .await
        {
            // What closed its input shows on its output, which is read next; the turn's result is handled anyway.
            Ok(()) => {
                self.usage_requests.insert(request_id);
            }
            Err(error) => self.log.write(
                Level::Info,
                &format!("Couldn't ask Claude for get_usage: {error}"),
            ),
        }
    }

    /// A `get_usage` reply; one that failed or doesn't decode is only logged, since the next turn asks again.
    fn usage_answered(&mut self, result: Result<Value, String>) {
        match result.and_then(|value| {
            serde_json::from_value::<UsageReply>(value).map_err(|e| e.to_string())
        }) {
            Ok(reply) => self.plan_reported(PlanUsage::from_usage(&reply, &self.plan)),
            Err(error) => self
                .log
                .write(Level::Info, &format!("Claude's get_usage failed: {error}")),
        }
    }

    fn plan_reported(&mut self, plan: PlanUsage) {
        self.plan = plan.clone();
        self.emit(SessionEvent::PlanUsage(plan));
    }

    fn usage(&self, source: UsageSource, usage: Option<&Value>) {
        if let Some(usage) = usage {
            self.emit(SessionEvent::Usage {
                source,
                usage: usage.clone(),
            });
        }
    }
}

/// The message kinds Devora decodes; a message of any other kind is unrecognized, not drift.
const KINDS: [&str; 8] = [
    "user",
    "assistant",
    "system",
    "result",
    "stream_event",
    "control_request",
    "control_response",
    "control_cancel_request",
];

/// The control requests from the CLI that Devora decodes; another one is unrecognized, and answered with an error.
const CONTROL_REQUESTS: [&str; 8] = [
    "initialize",
    "interrupt",
    "set_permission_mode",
    "set_model",
    "stop_task",
    "can_use_tool",
    "hook_callback",
    "mcp_message",
];

fn text(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// For a `Raw` message of a kind Devora knows, why it didn't decode; None when only its subtype is unknown to Devora,
/// as serde's "unknown variant" for that subtype says.
fn decode_error(value: &Value) -> Option<String> {
    let subtype = text(value, "subtype");
    serde_json::from_value::<KnownMessage>(value.clone())
        .err()
        .map(|error| error.to_string())
        .filter(|error| {
            subtype
                .as_ref()
                .is_none_or(|subtype| !error.starts_with(&format!("unknown variant `{subtype}`")))
        })
}

/// A message Devora doesn't know at all, as its kind and subtype: a kind outside `KINDS`, a subtype of a known kind
/// that Devora has no variant for, or a control request outside `CONTROL_REQUESTS`. The CLI adds these often, and
/// nothing breaks: they are logged, never reported to the user (`drift` is for what does break).
fn unrecognized(message: &Message) -> Option<(String, Option<String>)> {
    match message {
        Message::Raw(value) => {
            let kind = text(value, "type").unwrap_or_else(|| "(no type)".into());
            let subtype = text(value, "subtype");
            if !KINDS.contains(&kind.as_str()) || decode_error(value).is_none() {
                Some((kind, subtype))
            } else {
                None
            }
        }
        Message::Known(KnownMessage::ControlRequest {
            request: Extensible::Raw(value),
            ..
        }) => {
            let subtype = text(value, "subtype");
            (!subtype
                .as_deref()
                .is_some_and(|subtype| CONTROL_REQUESTS.contains(&subtype)))
            .then(|| ("control_request".into(), subtype))
        }
        _ => None,
    }
}

/// The most characters of a message's shape in `unrecognized_line`: replacing text by its length keeps every key and
/// array item, so a message with a long list would otherwise write a line of its size.
const LOGGED_SHAPE_LIMIT: usize = 1200;

/// The log line for an unrecognized message: its kind and subtype, and its shape (`shape`), cut visibly at
/// `LOGGED_SHAPE_LIMIT` characters.
fn unrecognized_line((kind, subtype): &(String, Option<String>), message: &Value) -> String {
    let subtype = subtype
        .as_ref()
        .map(|subtype| format!(", subtype {subtype}"))
        .unwrap_or_default();
    let shape = super::shape(message).to_string();
    let total = shape.chars().count();
    let shape = if total > LOGGED_SHAPE_LIMIT {
        let kept: String = shape.chars().take(LOGGED_SHAPE_LIMIT).collect();
        format!("{kept}… {} more characters", total - LOGGED_SHAPE_LIMIT)
    } else {
        shape
    };
    format!("Claude sent a message Devora doesn't know (kind {kind}{subtype}), left aside: {shape}")
}

/// The drift a message is: of a kind (and subtype) Devora knows, it didn't decode, or part of it went `Raw`.
fn drift(message: &Message) -> Option<Drift> {
    let (kind, subtype, error) = match message {
        Message::Raw(value) => {
            let kind = text(value, "type")?;
            if !KINDS.contains(&kind.as_str()) {
                return None;
            }
            (kind, text(value, "subtype"), decode_error(value)?)
        }
        Message::Known(KnownMessage::ControlRequest {
            request: Extensible::Raw(value),
            ..
        }) => {
            let subtype = text(value, "subtype")?;
            if !CONTROL_REQUESTS.contains(&subtype.as_str()) {
                return None;
            }
            (
                "control_request".into(),
                Some(subtype),
                "its request didn't decode".into(),
            )
        }
        Message::Known(KnownMessage::ControlResponse {
            response: Extensible::Raw(_),
            ..
        }) => (
            "control_response".into(),
            None,
            "its response didn't decode".into(),
        ),
        Message::Known(KnownMessage::StreamEvent {
            event: Extensible::Raw(_),
            ..
        }) => (
            "stream_event".into(),
            None,
            "its event didn't decode".into(),
        ),
        Message::Known(KnownMessage::StreamEvent {
            event:
                Extensible::Known(StreamEvent::ContentBlockDelta {
                    delta: Extensible::Raw(_),
                    ..
                }),
            ..
        }) => (
            "stream_event".into(),
            Some("content_block_delta".into()),
            "its delta didn't decode".into(),
        ),
        _ => return None,
    };
    Some(Drift {
        kind,
        subtype,
        error,
        message: json!(message),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // A large unknown message is logged with its shape cut, visibly, so one message can't write a line of its size.
    #[test]
    fn an_unrecognized_messages_log_line_is_cut() {
        let key = ("system".to_owned(), Some("future_subtype".to_owned()));
        let large = json!({"type": "system", "subtype": "future_subtype", "items": vec![1; 5000]});
        let line = unrecognized_line(&key, &large);
        assert!(
            line.chars().count() < LOGGED_SHAPE_LIMIT + 200,
            "{}",
            line.chars().count()
        );
        assert!(line.ends_with(" more characters"), "{line}");
        let small = json!({"type": "system", "subtype": "future_subtype", "note": "private"});
        assert_eq!(
            unrecognized_line(&key, &small),
            r#"Claude sent a message Devora doesn't know (kind system, subtype future_subtype), left aside: {"note":"<7 chars>","subtype":"future_subtype","type":"system"}"#
        );
    }

    // Subtypes the CLI sends that Devora reads and ignores, each in the CLI's shape with made-up values, decode as known
    // messages. A kind, subtype or control request Devora doesn't know is only logged (`unrecognized`), and only a known
    // one that doesn't decode is reported as drift.
    #[test]
    fn only_a_known_message_that_doesnt_decode_is_drift() {
        let ignored = [
            json!({"type": "system", "subtype": "task_started", "task_id": "t1", "description": "Build",
                "task_type": "local_bash", "is_backgrounded": false, "session_id": "s", "uuid": "u"}),
            json!({"type": "system", "subtype": "task_progress", "task_id": "t1", "description": "Build",
                "usage": {"total_tokens": 10, "tool_uses": 1, "duration_ms": 5}, "session_id": "s", "uuid": "u"}),
            json!({"type": "system", "subtype": "task_updated", "task_id": "t1",
                "patch": {"status": "completed", "end_time": 1}, "session_id": "s", "uuid": "u"}),
            json!({"type": "system", "subtype": "task_notification", "task_id": "t1", "status": "completed",
                "output_file": "", "summary": "Build", "session_id": "s", "uuid": "u"}),
            json!({"type": "system", "subtype": "permission_check_status", "tool_use_id": "tu", "status": "checking",
                "session_id": "s", "uuid": "u"}),
            json!({"type": "system", "subtype": "code_change_published", "provider": "github",
                "url": "https://github.com/owner/repo/pull/1", "repo": "owner/repo", "identifier": "1",
                "action": "created", "session_id": "s", "uuid": "u"}),
        ];
        for value in ignored {
            let message: Message = serde_json::from_value(value.clone()).unwrap();
            assert!(
                matches!(message, Message::Known(_)),
                "{value} must decode as a known message"
            );
            assert_eq!(
                drift(&message),
                None,
                "{value} must not be reported as drift"
            );
        }
        for (value, key) in [
            (
                json!({"type": "system", "subtype": "future_subtype", "session_id": "s"}),
                ("system", Some("future_subtype")),
            ),
            (
                json!({"type": "future_kind", "session_id": "s"}),
                ("future_kind", None),
            ),
            (
                json!({"type": "control_request", "request_id": "r",
                    "request": {"subtype": "future_request"}}),
                ("control_request", Some("future_request")),
            ),
        ] {
            let message: Message = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(drift(&message), None, "{value} is unknown, not drift");
            assert_eq!(
                unrecognized(&message),
                Some((key.0.to_owned(), key.1.map(str::to_owned))),
                "{value} is logged as unrecognized"
            );
        }
        // A message of a kind and subtype Devora knows that doesn't decode is still drift, and isn't "unrecognized".
        let broken: Message =
            serde_json::from_value(json!({"type": "system", "subtype": "init", "session_id": "s"}))
                .unwrap();
        let reported = drift(&broken).expect("a known subtype missing its fields is drift");
        assert!(
            reported.error.starts_with("missing field"),
            "{}",
            reported.error
        );
        assert_eq!(unrecognized(&broken), None);
    }

    #[test]
    fn idle_sessions_have_no_timer_and_stopping_uses_the_earliest_deadline() {
        let mut pending = HashMap::new();
        assert_eq!(next_deadline(&pending, &None), None);
        let now = Instant::now();
        pending.insert(
            "control".into(),
            Pending {
                request: ControlRequest::Interrupt { extra: Map::new() },
                reply: None,
                deadline: now + REQUEST_TIMEOUT,
            },
        );
        assert_eq!(next_deadline(&pending, &None), Some(now + REQUEST_TIMEOUT));
        let stopping = Some(Stopping {
            reply: None,
            deadline: now + STOP_GRACE,
            interrupt_pending: true,
            interrupted_turn: true,
        });
        assert_eq!(next_deadline(&pending, &stopping), Some(now + STOP_GRACE));
    }

    // A CLI that exits at once may be gone before the first request is written to it. The write fails then, and the
    // exit with what it said is still there to read, which is what the launch reports.
    #[tokio::test]
    async fn a_write_to_a_cli_that_already_exited_leaves_its_exit_and_what_it_said_to_read() {
        let mut child = tokio::process::Command::new("/bin/sh")
            .args(["-c", "echo 'No conversation found' >&2; exit 3"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut process = Process {
            cli: None,
            stdin: child.stdin.take(),
            stdout: BufReader::new(child.stdout.take().unwrap()).lines(),
            stderr: BufReader::new(child.stderr.take().unwrap()).lines(),
            stderr_open: true,
            input_broken: false,
            child,
        };
        process.child.wait().await.unwrap();

        // A child another test thread forked while this pipe was being set up holds a copy of its read end until its
        // own exec, and a write finds that reader meanwhile; on a loaded runner the wait can be long, so it's bounded
        // by a deadline rather than a number of tries.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let written = loop {
            let written = process
                .send(Message::request(
                    "devora-1".into(),
                    ControlRequest::Interrupt { extra: Map::new() },
                ))
                .await;
            if written.is_err() || tokio::time::Instant::now() >= deadline {
                break written;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };

        assert!(written.is_err(), "{written:?}");
        assert!(process.input_broken);
        assert_eq!(
            process.exit().await,
            Ok(Exit::Exited {
                code: Some(3),
                said: vec!["No conversation found".into()],
            })
        );
    }
}
