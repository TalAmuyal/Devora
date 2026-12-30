//! Explicit integration coverage invoked by the macOS app's standard test command.
//! Default cargo test compiles this target but does not require Node or Claude.
//!
//! The offline launch here (an API key, no network) may be offered other tools than a real account, and it delivers no
//! message between two sessions, even to one that accepts them: a claim about either needs a live check, since a test
//! here can pass on what no user's launch has.
use devora_agent::protocol::{Content, KnownMessage, Message};
use devora_agent::session::*;
use devora_app::log::Log;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

struct Backend {
    child: Child,
    input: ChildStdin,
    output: Lines<BufReader<ChildStdout>>,
    port: u16,
    log: PathBuf,
}

impl Backend {
    async fn start(root: &std::path::Path) -> Self {
        let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let mut child = Command::new("node")
            .args(["--import"])
            .arg(repo.join("project-macos-app/node_modules/tsx/dist/loader.mjs"))
            .arg(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/support/claude_backend.mts"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(
                std::fs::File::create(root.join("backend.log")).unwrap(),
            ))
            .kill_on_drop(true)
            .spawn()
            .expect("Node and the macOS app's npm dependencies are required");
        let input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
        let log = root.join("backend.log");
        let ready = Self::receive(&mut output, &log).await;
        assert_eq!(ready["type"], "ready");
        let port = ready["port"].as_u64().unwrap() as u16;
        Self {
            child,
            input,
            output,
            port,
            log,
        }
    }

    async fn receive(output: &mut Lines<BufReader<ChildStdout>>, log: &std::path::Path) -> Value {
        let line = tokio::time::timeout(Duration::from_secs(20), output.next_line())
            .await
            .expect("backend protocol deadline")
            .unwrap()
            .unwrap_or_else(|| {
                panic!(
                    "backend exited: {}",
                    std::fs::read_to_string(log).unwrap_or_default()
                )
            });
        serde_json::from_str(&line).unwrap()
    }

    async fn command(&mut self, value: Value) -> Value {
        self.input
            .write_all(format!("{value}\n").as_bytes())
            .await
            .unwrap();
        Self::receive(&mut self.output, &self.log).await
    }

    async fn stop(mut self) {
        self.input
            .write_all(b"{\"action\":\"stop\"}\n")
            .await
            .unwrap();
        self.input.shutdown().await.unwrap();
        let status = tokio::time::timeout(Duration::from_secs(10), self.child.wait())
            .await
            .expect("backend stop deadline")
            .unwrap();
        assert!(status.success());
    }
}

struct Fixture {
    root: tempfile::TempDir,
    home: PathBuf,
    work: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let work = root.path().join("work");
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::create_dir_all(work.join(".claude")).unwrap();
        for (name, directory) in [
            ("user", home.join(".claude")),
            ("project", work.join(".claude")),
        ] {
            let hook = format!(
                "touch {}",
                root.path().join(format!("{name}-loaded")).display()
            );
            std::fs::write(
                directory.join("settings.json"),
                json!({
                    "model": if name == "user" { "opus" } else { "sonnet" },
                "effortLevel": "low",
                "env":{"DEVORA_PRECEDENCE":name,"DISABLE_AUTO_COMPACT":"0","CALLER_ONLY":name,"PROCESS_ONLY":name},
                    "hooks":{"SessionStart":[{"hooks":[{"type":"command","command":hook}]}]}
                })
                .to_string(),
            )
            .unwrap();
        }
        std::fs::write(home.join(".claude/CLAUDE.md"), "DEVORA_USER_MEMORY_PROBE\n").unwrap();
        Self { root, home, work }
    }

    fn options(&self, port: u16, instructions: Instructions) -> SessionOptions {
        let hook = format!(
            "printf %s:%s:%s:%s \"$DEVORA_PRECEDENCE\" \"$DISABLE_AUTO_COMPACT\" \"$CALLER_ONLY\" \"$PROCESS_ONLY\" > {}",
            self.root.path().join("precedence").display()
        );
        SessionOptions {
            program: pinned_cli(),
            working_directory: self.work.clone(),
            instructions,
            model: "haiku".into(),
            effort: Some("high".into()),
            permission_mode: "auto".into(),
            plugins: vec![],
            settings: json!({"env":{"DEVORA_PRECEDENCE":"devora","DISABLE_AUTO_COMPACT":"1","CALLER_ONLY":"caller"},
                "hooks":{"SessionStart":[{"hooks":[{"type":"command","command":hook}]}]}}),
            environment: BTreeMap::from_iter([
                ("PATH".into(), std::env::var("PATH").unwrap()),
                ("HOME".into(), self.home.to_str().unwrap().into()),
                ("USER".into(), "probe".into()),
                ("SHELL".into(), "/bin/zsh".into()),
                ("LANG".into(), "en_US.UTF-8".into()),
                ("ANTHROPIC_API_KEY".into(), "offline-test-key".into()),
                (
                    "ANTHROPIC_BASE_URL".into(),
                    format!("http://127.0.0.1:{port}"),
                ),
                (
                    "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC".into(),
                    "1".into(),
                ),
                ("CLAUDE_CODE_ENABLE_TELEMETRY".into(), "0".into()),
                ("DISABLE_AUTO_COMPACT".into(), "0".into()),
                ("CALLER_ONLY".into(), "process".into()),
                ("PROCESS_ONLY".into(), "transport".into()),
            ]),
            resume: None,
            tools: vec![],
            tool_groups: BTreeSet::new(),
        }
    }

    fn log(&self) -> Arc<Log> {
        Arc::new(Log::open(&self.root.path().join("session.log")).unwrap())
    }
}

async fn result(session: &mut Session) -> Value {
    result_with_status(session, false).await
}

async fn result_with_status(session: &mut Session, allow_error: bool) -> Value {
    tokio::time::timeout(Duration::from_secs(45), async {
        while let Some(event) = session.next_event().await {
            match event {
                SessionEvent::Message(Message::Known(KnownMessage::Result(result))) => {
                    if !allow_error {
                        assert!(!result.is_error, "{result:?}");
                    }
                    return serde_json::to_value(result).unwrap();
                }
                SessionEvent::Failed(error) => panic!("{error}"),
                SessionEvent::Compacted(metadata) => {
                    panic!("unexpected CLI compaction: {metadata:?}")
                }
                _ => {}
            }
        }
        panic!("CLI ended before result");
    })
    .await
    .expect("offline CLI turn deadline")
}

fn pinned_cli() -> PathBuf {
    std::env::var_os("DEVORA_TEST_CLAUDE_PROGRAM")
        .map(PathBuf::from)
        .expect("run through the macOS app's test-agent-cli to provision the pinned CLI")
}

async fn check_pin() {
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    // CI's pin (scripts/ci/tools/README.md).
    let manifest: Value = serde_json::from_str(
        &std::fs::read_to_string(repo.join("scripts/ci/tools/package.json")).unwrap(),
    )
    .unwrap();
    let pin = manifest["dependencies"]["@anthropic-ai/claude-code"]
        .as_str()
        .expect("an exact @anthropic-ai/claude-code version in scripts/ci/tools/package.json");
    let version = Command::new(pinned_cli())
        .arg("--version")
        .output()
        .await
        .expect("pinned Claude CLI is required");
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8(version.stdout)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap(),
        pin
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_preserves_user_sources_and_explicit_configuration_for_all_prompt_forms() {
    check_pin().await;
    let server_root = tempfile::tempdir().unwrap();
    let mut backend = Backend::start(server_root.path()).await;
    for (index, instructions) in [
        Instructions::Append("DEVORA_PROMPT_PROBE appended".into()),
        Instructions::Replace("DEVORA_PROMPT_PROBE replacement".into()),
        Instructions::Agent {
            name: "probe".into(),
            definition: json!({"description":"Offline probe","prompt":"DEVORA_PROMPT_PROBE agent"}),
        },
    ]
    .into_iter()
    .enumerate()
    {
        backend.command(json!({"action":"configure"})).await;
        let fixture = Fixture::new();
        let mut options = fixture.options(backend.port, instructions);
        // The user's own default model, from their shell: the agent's (`haiku`, asserted below) wins over it.
        options
            .environment
            .insert("ANTHROPIC_MODEL".into(), "opus".into());
        if index == 2 {
            options.environment.remove("ANTHROPIC_API_KEY");
            options.environment.insert(
                "CLAUDE_CODE_OAUTH_TOKEN".into(),
                "offline-oauth-token".into(),
            );
        }
        let mut session = Session::start(options, fixture.log()).await.unwrap();
        session
            .handle()
            .send_turn(turn_id(), "Reply briefly.".into())
            .await
            .unwrap();
        result(&mut session).await;
        if index == 0 {
            let handle = session.handle();
            // Queued ahead of the turn and not yet answered: the CLI still runs that turn on it.
            handle.set_permission_mode("plan".into()).await.unwrap();
            let telling = handle.set_model("sonnet".into());
            handle
                .send_turn(turn_id(), "Reply once more.".into())
                .await
                .unwrap();
            telling.await.unwrap();
            result(&mut session).await;
        }
        session.pause().await.unwrap();
        let snapshot = backend.command(json!({"action":"snapshot"})).await;
        let requests = snapshot["requests"].as_array().unwrap();
        assert!(!requests.is_empty());
        if index == 0 {
            assert!(requests.last().unwrap()["body"]["model"]
                .as_str()
                .unwrap()
                .contains("sonnet"));
        }
        if index == 2 {
            assert_eq!(requests[0]["auth"], "oauth");
            assert_eq!(requests[0]["callerOAuth"], true);
        }
        if index < 2 {
            assert_eq!(requests[0]["callerKey"], true);
        }
        let body = &requests[0]["body"];
        assert!(serde_json::to_string(&body["system"])
            .unwrap()
            .contains("DEVORA_PROMPT_PROBE"));
        assert!(serde_json::to_string(&requests)
            .unwrap()
            .contains("DEVORA_USER_MEMORY_PROBE"));
        assert!(fixture.root.path().join("user-loaded").exists());
        assert!(fixture.root.path().join("project-loaded").exists());
        assert_eq!(
            std::fs::read_to_string(fixture.root.path().join("precedence")).unwrap(),
            "devora:1:caller:project"
        );
        assert!(body["model"].as_str().unwrap().contains("haiku"));
        assert_eq!(
            body.pointer("/output_config/effort"),
            Some(&json!("high")),
            "output_config={:?}",
            body.get("output_config")
        );
    }
    backend.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_exposes_usage_and_suppresses_reactive_automatic_compaction() {
    check_pin().await;
    let fixture = Fixture::new();
    let mut backend = Backend::start(fixture.root.path()).await;
    backend
        .command(json!({"action":"configure","inputTokens":100_000,"errorAt":1}))
        .await;
    let options = fixture.options(
        backend.port,
        Instructions::Append("Offline usage probe".into()),
    );
    let mut session = Session::start(options.clone(), fixture.log())
        .await
        .unwrap();
    let handle = session.handle();
    handle
        .send_turn(turn_id(), "First turn.".into())
        .await
        .unwrap();
    let first = result(&mut session).await;
    assert!(first["usage"]["input_tokens"].as_u64().unwrap() > 50_000);
    handle
        .send_turn(turn_id(), "Second turn.".into())
        .await
        .unwrap();
    let blocked = result_with_status(&mut session, true).await;
    assert_eq!(
        blocked["is_error"], true,
        "the disabled CLI must surface prompt-too-long to its owner"
    );
    let blocked: devora_agent::protocol::TurnResult = serde_json::from_value(blocked).unwrap();
    assert!(
        blocked.prompt_too_long(),
        "compaction falls back on terminal_reason: {blocked:?}"
    );
    session.pause().await.unwrap();
    let snapshot = backend.command(json!({"action":"snapshot"})).await;
    let requests = snapshot["requests"].as_array().unwrap();
    assert_eq!(
        requests.len(),
        2,
        "an unexpected model request may indicate CLI auto-compaction"
    );
    backend
        .command(json!({"action":"configure","inputTokens":100_000,"errorAt":1}))
        .await;
    automatic_compaction_control(&options, fixture.root.path()).await;
    backend.stop().await;
}

// Devora compacts an agent with `/compact <instructions>` naming what the summary keeps (`devora-agent-space`'s
// compaction): the text after `/compact` reaches the request that asks the model for the summary.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_sends_the_compact_instructions_with_the_summary_request() {
    check_pin().await;
    let fixture = Fixture::new();
    let mut backend = Backend::start(fixture.root.path()).await;
    backend.command(json!({"action":"configure"})).await;
    let options = fixture.options(
        backend.port,
        Instructions::Append("Offline compact probe".into()),
    );
    let mut session = Session::start(options, fixture.log()).await.unwrap();
    let handle = session.handle();
    handle
        .send_turn(turn_id(), "Reply briefly.".into())
        .await
        .unwrap();
    result(&mut session).await;
    let before = backend.command(json!({"action":"snapshot"})).await["requests"]
        .as_array()
        .unwrap()
        .len();
    handle
        .send_turn(
            turn_id(),
            "/compact Keep DEVORA_COMPACT_PROBE word for word.".into(),
        )
        .await
        .unwrap();
    // What the CLI sends as the user's: the transcript folds every such main-thread text as the CLI's own
    // (`SystemKind::CliText`), since the CLI echoes no prompt it was sent.
    let mut user_texts = vec![];
    let compacted = tokio::time::timeout(Duration::from_secs(45), async {
        let mut compacted = false;
        while let Some(event) = session.next_event().await {
            match event {
                SessionEvent::Compacted(metadata) => {
                    assert_eq!(metadata.trigger, "manual");
                    compacted = true;
                }
                SessionEvent::Message(Message::Known(KnownMessage::User { message, extra }))
                    if extra.get("parent_tool_use_id").is_none_or(Value::is_null) =>
                {
                    if let Content::Text(text) = &message.content {
                        user_texts.push(text.clone());
                    }
                }
                SessionEvent::Message(Message::Known(KnownMessage::Result(result))) => {
                    assert!(!result.is_error, "{result:?}");
                    return compacted;
                }
                SessionEvent::Failed(error) => panic!("{error}"),
                _ => {}
            }
        }
        panic!("CLI ended before the compaction's result");
    })
    .await
    .expect("compaction deadline");
    assert!(compacted, "the /compact turn compacts");
    assert_eq!(user_texts.len(), 2, "{user_texts:?}");
    assert!(
        user_texts[0].starts_with("This session is being continued"),
        "{user_texts:?}"
    );
    assert_eq!(
        user_texts[1], "<local-command-stdout>Compacted </local-command-stdout>",
        "not the prompt it was sent: {user_texts:?}"
    );
    session.pause().await.unwrap();
    let snapshot = backend.command(json!({"action":"snapshot"})).await;
    let summary_requests = &snapshot["requests"].as_array().unwrap()[before..];
    assert!(!summary_requests.is_empty());
    assert!(
        serde_json::to_string(summary_requests)
            .unwrap()
            .contains("Keep DEVORA_COMPACT_PROBE word for word."),
        "the instructions reach the summary request"
    );
    backend.stop().await;
}

// Agent Spaces switch Claude Code's auto-memory off with `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1` in their inline settings
// (`devora-agent-space`'s `launch_settings`). Without it, the pinned CLI's default (the fixture's user settings don't
// set `autoMemoryEnabled`) puts a memory directory under `~/.claude/projects/` in the system prompt and creates it, so
// the check can't pass vacuously; with it, neither happens.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_auto_memory_is_off_with_the_switch_agent_spaces_pass() {
    check_pin().await;
    let server_root = tempfile::tempdir().unwrap();
    let mut backend = Backend::start(server_root.path()).await;
    for switched_off in [false, true] {
        backend.command(json!({"action":"configure"})).await;
        let fixture = Fixture::new();
        let mut options = fixture.options(
            backend.port,
            Instructions::Append("Offline memory probe".into()),
        );
        if switched_off {
            options.settings["env"]["CLAUDE_CODE_DISABLE_AUTO_MEMORY"] = json!("1");
        }
        let mut session = Session::start(options, fixture.log()).await.unwrap();
        session
            .handle()
            .send_turn(turn_id(), "Reply briefly.".into())
            .await
            .unwrap();
        result(&mut session).await;
        session.pause().await.unwrap();
        let snapshot = backend.command(json!({"action":"snapshot"})).await;
        let system = serde_json::to_string(&snapshot["requests"][0]["body"]["system"]).unwrap();
        let projects = fixture.home.join(".claude/projects");
        let in_prompt = system.contains(projects.to_str().unwrap());
        let folder = std::fs::read_dir(&projects)
            .map(|entries| {
                entries
                    .flatten()
                    .any(|entry| entry.path().join("memory").is_dir())
            })
            .unwrap_or(false);
        assert_eq!(
            in_prompt, !switched_off,
            "auto-memory in the system prompt, switched off: {switched_off}"
        );
        assert_eq!(
            folder, !switched_off,
            "an auto-memory folder, switched off: {switched_off}"
        );
    }
    backend.stop().await;
}

// Claude Code's worktree tools are off unless `ToolGroup::Worktrees` is on (`devora-agent`'s `worktrees`). Off, a
// helper asked for by an Agent call's `isolation` and one whose agent type asks for it in its own definition each get no
// worktree, the first with a refusal that names the setting, and `EnterWorktree` isn't offered; on, each gets one, which
// its change (a file it writes there) keeps.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_gives_helpers_worktrees_only_with_the_worktree_tools_on() {
    check_pin().await;
    for worktree_tools in [false, true] {
        for by_definition in [false, true] {
            let case =
                format!("worktree tools on: {worktree_tools}, by definition: {by_definition}");
            let fixture = Fixture::new();
            let mut backend = Backend::start(fixture.root.path()).await;
            let git = |args: &[&str]| {
                let output = std::process::Command::new("git")
                    .args(args)
                    .current_dir(&fixture.work)
                    .env("HOME", &fixture.home)
                    .output()
                    .unwrap();
                assert!(output.status.success(), "{output:?}");
                String::from_utf8(output.stdout).unwrap()
            };
            git(&["init", "-q"]);
            git(&[
                "-c",
                "user.name=probe",
                "-c",
                "user.email=probe@example.com",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "init",
            ]);
            std::fs::create_dir_all(fixture.work.join(".claude/agents")).unwrap();
            std::fs::write(
                fixture.work.join(".claude/agents/isolated.md"),
                "---\nname: isolated\ndescription: A helper in its own worktree\nisolation: worktree\n---\nHelp.\n",
            )
            .unwrap();
            let mut configure = json!({"action":"configure", "agentPrompt":"SUBAGENT_ISOLATED",
                "agentBackground": false, "subagentCommand": "touch helper-change"});
            if by_definition {
                configure["agentType"] = json!("isolated");
            } else {
                configure["agentIsolation"] = json!("worktree");
            }
            backend.command(configure).await;
            let mut options =
                fixture.options(backend.port, Instructions::Append("Worktree probe".into()));
            // Auto mode's safety check can't run offline, and refuses the Agent tool without it.
            options.permission_mode = "default".into();
            options.settings["permissions"] = json!({"allow":["Agent","Bash"]});
            options.tool_groups = if worktree_tools {
                BTreeSet::from([ToolGroup::Worktrees])
            } else {
                BTreeSet::new()
            };
            let mut session = Session::start(options, fixture.log()).await.unwrap();
            // The backend's Agent call answers the second turn.
            turn_with_devoras_tool(&mut session, "Hello.").await;
            turn_with_devoras_tool(&mut session, "Start the helper.").await;
            session.pause().await.unwrap();
            let worktrees = git(&["worktree", "list"]).lines().count() - 1;
            assert_eq!(worktrees, usize::from(worktree_tools), "{case}");
            let sent = backend
                .command(json!({"action":"snapshot"}))
                .await
                .to_string();
            assert_eq!(sent.contains("EnterWorktree"), worktree_tools, "{case}");
            assert_eq!(
                sent.contains("agent.worktree-tools"),
                !worktree_tools && !by_definition,
                "the refusal names the setting: {case}"
            );
            backend.stop().await;
        }
    }
}

// The tools a launch offers the agent, by name: those it describes in the request and the deferred ones it lists by name.
fn offered_tools(snapshot: &Value) -> (BTreeSet<String>, BTreeSet<String>) {
    let request = snapshot["requests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|request| request["body"]["tools"].is_array())
        .expect("a request with tools");
    let described = request["body"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect();
    let sent = request.to_string().replace("\\n", "\n");
    let listed = sent
        .split_once("before calling them:\n")
        .expect("a list of deferred tools")
        .1
        .split("\n\n")
        .next()
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    (described, listed)
}

// A launch offers the built-in tools of the groups of `ToolGroup` that are on, beside those with no group (but
// `AskUserQuestion` never): with every group off, with the settings' defaults, and with every group on. A pin that offers
// a tool Devora doesn't know, or that changes which tools turning one off brings or takes away, fails here until
// `builtin_tools` is updated.
// (The offline launch isn't offered `RemoteTrigger`, `DesignSync`, `mcp__visualize__show_widget` or any task tool but
// `TaskStop`, whatever is on: only some accounts get them, so their rules' effect isn't seen here.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_offers_exactly_the_built_in_tools_devora_turns_on() {
    check_pin().await;
    let names = |names: &[&str]| {
        names
            .iter()
            .map(|name| name.to_string())
            .collect::<BTreeSet<_>>()
    };
    let always_described = [
        "Agent",
        "Bash",
        "DeferredToolPlaceholder",
        "Edit",
        "Read",
        "Skill",
        "ToolSearch",
        "Write",
    ];
    let always_listed = ["WebFetch", "WebSearch"];
    let on_by_default = ["SendMessage", "TaskStop"];
    let off_by_default = [
        "CronCreate",
        "CronDelete",
        "CronList",
        "EnterPlanMode",
        "EnterWorktree",
        "ExitPlanMode",
        "ExitWorktree",
        "Monitor",
        "NotebookEdit",
    ];
    let cases: [(BTreeSet<ToolGroup>, &[&str], BTreeSet<String>); 3] = [
        (BTreeSet::new(), &[], BTreeSet::new()),
        (
            BTreeSet::from([ToolGroup::HelperMessages, ToolGroup::Tasks]),
            &[],
            names(&on_by_default),
        ),
        (
            BTreeSet::from(ToolGroup::ALL),
            &["ListAgents", "ReportFindings", "ScheduleWakeup", "Workflow"],
            &names(&on_by_default) | &names(&off_by_default),
        ),
    ];
    for (groups, more_described, more_listed) in cases {
        let fixture = Fixture::new();
        let mut backend = Backend::start(fixture.root.path()).await;
        backend.command(json!({"action":"configure"})).await;
        let mut options =
            fixture.options(backend.port, Instructions::Append("Tool list probe".into()));
        options.tool_groups = groups.clone();
        let mut session = Session::start(options, fixture.log()).await.unwrap();
        turn_with_devoras_tool(&mut session, "Hello.").await;
        session.pause().await.unwrap();
        let (described, listed) =
            offered_tools(&backend.command(json!({"action":"snapshot"})).await);
        assert_eq!(
            described,
            &names(&always_described) | &names(more_described),
            "on: {groups:?}"
        );
        assert_eq!(
            listed,
            &names(&always_listed) | &more_listed,
            "on: {groups:?}"
        );
        backend.stop().await;
    }
}

// Claude Code lists a denied skill to the agent all the same, so what turns it off is that using it is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_runs_the_fewer_permission_prompts_skill_only_with_its_group_on() {
    check_pin().await;
    for on in [false, true] {
        let fixture = Fixture::new();
        let mut backend = Backend::start(fixture.root.path()).await;
        backend
            .command(json!({"action":"configure",
                "tool": {"name":"Skill", "input":{"skill":"fewer-permission-prompts"}}}))
            .await;
        let mut options = fixture.options(backend.port, Instructions::Append("Skill probe".into()));
        // Auto mode's safety check can't run offline.
        options.permission_mode = "default".into();
        options.settings["permissions"] = json!({"allow":["Skill"]});
        if on {
            options.tool_groups = BTreeSet::from([ToolGroup::FewerPermissionPrompts]);
        }
        let mut session = Session::start(options, fixture.log()).await.unwrap();
        turn_with_devoras_tool(&mut session, "Hello.").await;
        session.pause().await.unwrap();
        let snapshot = backend.command(json!({"action":"snapshot"})).await;
        let answer = snapshot["requests"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|request| request["body"]["messages"].as_array().unwrap())
            .filter_map(|message| message["content"].as_array())
            .flatten()
            .find(|block| block["type"] == "tool_result")
            .expect("the skill call's answer");
        assert_eq!(answer["is_error"] == true, !on, "on: {on}: {answer}");
        backend.stop().await;
    }
}

// Agent Spaces load the memory core through a SessionStart hook in their inline settings (`devora-agent-space`'s
// `memory_core`), whose output is capped at 8 KB because Claude Code injects a longer one only as a preview. Here a hook
// of exactly that size, beside the fixture's own (the user's, the project's and the inline one, which still run),
// reaches the model in full at a session's start, after a compaction and on a resume, each with the hook's `source`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_gives_the_model_a_session_start_hooks_output_of_the_cap_in_full_at_start_compaction_and_resume(
) {
    const CAP: usize = 8 * 1024;
    check_pin().await;
    let fixture = Fixture::new();
    let mut backend = Backend::start(fixture.root.path()).await;
    backend.command(json!({"action":"configure"})).await;
    let script = fixture.root.path().join("core-hook.sh");
    std::fs::write(
        &script,
        format!(
            "source=$(sed -n 's/.*\"source\":\"\\([a-z]*\\)\".*/\\1/p')\n\
             head=\"DEVORA_CORE_$source:\"\n\
             printf '%s' \"$head\"\n\
             printf \"%$(({CAP} - ${{#head}} - 4))s\" '' | tr ' ' x\n\
             printf 'END\\n'\n"
        ),
    )
    .unwrap();
    let core = |source: &str| {
        let head = format!("DEVORA_CORE_{source}:");
        let text = format!("{head}{}END", "x".repeat(CAP - head.len() - 4));
        assert_eq!(text.len() + 1, CAP);
        text
    };
    let mut options = fixture.options(
        backend.port,
        Instructions::Append("Offline memory core probe".into()),
    );
    options.settings["hooks"]["SessionStart"]
        .as_array_mut()
        .unwrap()
        .push(json!({"hooks":[{"type":"command","command":format!("sh {}", script.display())}]}));
    let last_request = |snapshot: &Value| {
        serde_json::to_string(snapshot["requests"].as_array().unwrap().last().unwrap()).unwrap()
    };

    let mut session = Session::start(options.clone(), fixture.log())
        .await
        .unwrap();
    let handle = session.handle();
    handle
        .send_turn(turn_id(), "Reply briefly.".into())
        .await
        .unwrap();
    result(&mut session).await;
    let started = last_request(&backend.command(json!({"action":"snapshot"})).await);
    assert!(
        started.contains(&core("startup")),
        "the start's output, in full"
    );
    assert!(fixture.root.path().join("user-loaded").exists());
    assert!(fixture.root.path().join("project-loaded").exists());
    assert!(fixture.root.path().join("precedence").exists());

    handle
        .send_turn(turn_id(), "/compact".into())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(45), async {
        while let Some(event) = session.next_event().await {
            match event {
                SessionEvent::Message(Message::Known(KnownMessage::Result(result))) => {
                    assert!(!result.is_error, "{result:?}");
                    return;
                }
                SessionEvent::Failed(error) => panic!("{error}"),
                _ => {}
            }
        }
        panic!("CLI ended before the compaction's result");
    })
    .await
    .expect("compaction deadline");
    handle
        .send_turn(turn_id(), "Reply briefly again.".into())
        .await
        .unwrap();
    result(&mut session).await;
    let compacted = last_request(&backend.command(json!({"action":"snapshot"})).await);
    assert!(
        compacted.contains(&core("compact")),
        "the compaction's output, in full"
    );

    let paused = session.pause().await.unwrap();
    options.resume = Some(Resume {
        session_id: paused.session_id.clone(),
        has_conversation: paused.has_conversation,
    });
    let mut resumed = Session::start(options, fixture.log()).await.unwrap();
    resumed
        .handle()
        .send_turn(turn_id(), "Reply briefly once more.".into())
        .await
        .unwrap();
    result(&mut resumed).await;
    let resumed_request = last_request(&backend.command(json!({"action":"snapshot"})).await);
    assert!(
        resumed_request.contains(&core("resume")),
        "the resume's output, in full"
    );
    resumed.pause().await.unwrap();
    backend.stop().await;
}

// Agent Spaces render an agent's instructions again when what they come from changes (`devora-agent-space`'s
// `refresh`), and rely on how the pinned CLI sends the system prompt: a process sends the one it was launched with,
// also after a compaction in it; a resume sends the one its conversation has, not the one it was launched with; and
// the first request after a compaction in a process launched with new instructions sends those.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_applies_new_instructions_only_at_a_compaction_in_a_process_launched_with_them()
{
    check_pin().await;
    let fixture = Fixture::new();
    let mut backend = Backend::start(fixture.root.path()).await;
    backend.command(json!({"action":"configure"})).await;
    let mut options = fixture.options(
        backend.port,
        Instructions::Append("DEVORA_REFRESH_PROBE_A".into()),
    );
    let sent = |snapshot: Value| {
        let system = serde_json::to_string(
            &snapshot["requests"].as_array().unwrap().last().unwrap()["body"]["system"],
        )
        .unwrap();
        (
            system.contains("DEVORA_REFRESH_PROBE_A"),
            system.contains("DEVORA_REFRESH_PROBE_B"),
        )
    };
    async fn compact(session: &mut Session) {
        session
            .handle()
            .send_turn(turn_id(), "/compact".into())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(45), async {
            while let Some(event) = session.next_event().await {
                match event {
                    SessionEvent::Message(Message::Known(KnownMessage::Result(result))) => {
                        assert!(!result.is_error, "{result:?}");
                        return;
                    }
                    SessionEvent::Failed(error) => panic!("{error}"),
                    _ => {}
                }
            }
            panic!("CLI ended before the compaction's result");
        })
        .await
        .expect("compaction deadline");
    }
    async fn turn(session: &mut Session, text: &str) {
        session
            .handle()
            .send_turn(turn_id(), text.into())
            .await
            .unwrap();
        result(session).await;
    }

    let mut session = Session::start(options.clone(), fixture.log())
        .await
        .unwrap();
    turn(&mut session, "Reply briefly.").await;
    assert_eq!(
        sent(backend.command(json!({"action":"snapshot"})).await),
        (true, false)
    );
    // The instructions change while the process runs: a compaction in it keeps the text it was launched with.
    compact(&mut session).await;
    turn(&mut session, "Reply briefly again.").await;
    assert_eq!(
        sent(backend.command(json!({"action":"snapshot"})).await),
        (true, false),
        "a compaction in a process launched with A"
    );

    let paused = session.pause().await.unwrap();
    options.resume = Some(Resume {
        session_id: paused.session_id.clone(),
        has_conversation: paused.has_conversation,
    });
    options.instructions = Instructions::Append("DEVORA_REFRESH_PROBE_B".into());
    let mut resumed = Session::start(options, fixture.log()).await.unwrap();
    turn(&mut resumed, "Reply briefly once more.").await;
    assert_eq!(
        sent(backend.command(json!({"action":"snapshot"})).await),
        (true, false),
        "a resume launched with B sends what its conversation has"
    );
    compact(&mut resumed).await;
    turn(&mut resumed, "And once more.").await;
    assert_eq!(
        sent(backend.command(json!({"action":"snapshot"})).await),
        (false, true),
        "a compaction in a process launched with B applies it"
    );
    resumed.pause().await.unwrap();
    backend.stop().await;
}

// Counterfactual wire driver for the compaction switch. The product runtime
// always disables CLI auto-compaction, so this peer intentionally enables it.
async fn automatic_compaction_control(options: &SessionOptions, root: &std::path::Path) {
    let mut settings = options.settings.clone();
    settings["env"]
        .as_object_mut()
        .unwrap()
        .remove("DISABLE_AUTO_COMPACT");
    let id = uuid::Uuid::new_v4().to_string();
    let mut environment = options.environment.clone();
    environment.remove("DISABLE_AUTO_COMPACT");
    let mut child = Command::new(&options.program)
        .args([
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages",
            "--permission-prompt-tool",
            "stdio",
            "--permission-mode",
            "auto",
            "--model",
            &options.model,
            "--effort",
            options.effort.as_deref().unwrap(),
            "--session-id",
            &id,
            "--settings",
            &settings.to_string(),
        ])
        .env_clear()
        .envs(environment)
        .current_dir(&options.working_directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::from(
            std::fs::File::create(root.join("compaction-control.log")).unwrap(),
        ))
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    input.write_all(b"{\"type\":\"control_request\",\"request_id\":\"probe-init\",\"request\":{\"subtype\":\"initialize\",\"hooks\":{}}}\n").await.unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let line = output
                .next_line()
                .await
                .unwrap()
                .expect("control initialize");
            let value: Value = serde_json::from_str(&line).unwrap();
            if value["type"] == "control_response" {
                assert_eq!(value["response"]["subtype"], "success");
                break;
            }
        }
    })
    .await
    .expect("control initialize deadline");
    let mut automatic = false;
    for prompt in ["First control turn.", "Second control turn."] {
        let turn = Message::user_text(id.clone(), turn_id(), prompt.into());
        input
            .write_all(format!("{}\n", serde_json::to_string(&turn).unwrap()).as_bytes())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(45), async {
            loop {
                let line = output
                    .next_line()
                    .await
                    .unwrap()
                    .expect("compaction control turn");
                match Message::parse(&line).unwrap() {
                    Message::Known(KnownMessage::System(
                        devora_agent::protocol::System::CompactBoundary {
                            compact_metadata, ..
                        },
                    )) => {
                        if compact_metadata.trigger == "auto" {
                            automatic = true;
                        }
                    }
                    Message::Known(KnownMessage::Result(result)) => {
                        assert!(!result.is_error, "control turn failed: {result:?}");
                        break;
                    }
                    _ => {}
                }
            }
        })
        .await
        .expect("compaction control deadline");
    }
    input.shutdown().await.unwrap();
    drop(input);
    let status = tokio::time::timeout(Duration::from_secs(10), child.wait())
        .await
        .expect("control stop deadline")
        .unwrap();
    assert!(status.success());
    assert!(
        automatic,
        "the enabled control must compact under the same context pressure"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_executes_the_in_process_judgess_callback_before_permission_flow() {
    check_pin().await;
    let fixture = Fixture::new();
    let mut backend = Backend::start(fixture.root.path()).await;
    let forbidden = fixture.root.path().join("must-not-run");
    backend.command(json!({"action":"configure","toolCommand":format!("eval touch {}",forbidden.display())})).await;
    let mut session = Session::start(
        fixture.options(
            backend.port,
            Instructions::Append("Offline hook probe".into()),
        ),
        fixture.log(),
    )
    .await
    .unwrap();
    session
        .handle()
        .send_turn(turn_id(), "Perform the tool call.".into())
        .await
        .unwrap();
    let mut judged = false;
    tokio::time::timeout(Duration::from_secs(45), async {
        while let Some(event) = session.next_event().await {
            match event {
                SessionEvent::ToolJudged {
                    verdict,
                    tool_use_id,
                } => {
                    assert_eq!(verdict.kind().as_str(), "deny");
                    assert!(tool_use_id.is_some());
                    judged = true;
                }
                SessionEvent::PermissionRequested { .. } => {
                    panic!("a Judgess denial must not ask for permission")
                }
                SessionEvent::Message(Message::Known(KnownMessage::Result(result))) => {
                    assert!(!result.is_error, "{result:?}");
                    break;
                }
                SessionEvent::Failed(error) => panic!("{error}"),
                _ => {}
            }
        }
    })
    .await
    .expect("hook turn deadline");
    assert!(
        judged,
        "the real CLI must invoke the registered PreToolUse callback"
    );
    assert!(!forbidden.exists());
    session.pause().await.unwrap();
    let snapshot = backend.command(json!({"action":"snapshot"})).await;
    assert!(snapshot
        .to_string()
        .contains("Command 'eval' is not allowed."));

    let user_settings = fixture.home.join(".claude/settings.json");
    let mut settings: Value =
        serde_json::from_str(&std::fs::read_to_string(&user_settings).unwrap()).unwrap();
    settings["permissions"] = json!({"ask":["Bash"]});
    std::fs::write(user_settings, settings.to_string()).unwrap();
    backend
        .command(json!({"action":"configure","toolCommand":"git status"}))
        .await;
    let mut asking = Session::start(
        fixture.options(
            backend.port,
            Instructions::Append("Offline ask-rule probe".into()),
        ),
        fixture.log(),
    )
    .await
    .unwrap();
    let handle = asking.handle();
    handle
        .send_turn(turn_id(), "Perform the tool call.".into())
        .await
        .unwrap();
    let mut approved = false;
    let mut asked = false;
    tokio::time::timeout(Duration::from_secs(45), async {
        while let Some(event) = asking.next_event().await {
            match event {
                SessionEvent::ToolJudged { verdict, .. } => {
                    assert_eq!(verdict.kind().as_str(), "approve");
                    approved = true;
                }
                SessionEvent::PermissionRequested {
                    request_id,
                    question,
                } => {
                    assert_eq!(question.tool_name, "Bash");
                    asked = true;
                    handle
                        .answer_permission(
                            request_id,
                            PermissionAnswer::Deny {
                                message: "User denied in offline probe".into(),
                            },
                        )
                        .await
                        .unwrap();
                }
                SessionEvent::Message(Message::Known(KnownMessage::Result(result))) => {
                    assert!(!result.is_error, "{result:?}");
                    break;
                }
                SessionEvent::Failed(error) => panic!("{error}"),
                _ => {}
            }
        }
    })
    .await
    .expect("ask-rule turn deadline");
    assert!(
        approved && asked,
        "user ask rules must still win over a Judgess approval"
    );
    asking.pause().await.unwrap();
    let snapshot = backend.command(json!({"action":"snapshot"})).await;
    assert!(snapshot
        .to_string()
        .contains("User denied in offline probe"));
    backend.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_pause_and_resume_retains_the_conversation() {
    async fn collect_turn(session: &mut Session) -> Vec<Value> {
        tokio::time::timeout(Duration::from_secs(45), async {
            let mut messages = vec![];
            while let Some(event) = session.next_event().await {
                match event {
                    SessionEvent::Message(message) => {
                        let done = matches!(&message, Message::Known(KnownMessage::Result(_)));
                        messages.push(serde_json::to_value(message).unwrap());
                        if done {
                            return messages;
                        }
                    }
                    SessionEvent::Failed(error) => panic!("{error}"),
                    _ => {}
                }
            }
            panic!("session ended before result");
        })
        .await
        .expect("resume probe deadline")
    }
    check_pin().await;
    let fixture = Fixture::new();
    let mut backend = Backend::start(fixture.root.path()).await;
    let options = fixture.options(
        backend.port,
        Instructions::Append("Offline resume probe".into()),
    );
    let mut first = Session::start(options.clone(), fixture.log())
        .await
        .unwrap();
    first
        .handle()
        .send_turn(turn_id(), "Remember the word AMBER.".into())
        .await
        .unwrap();
    let first_messages = collect_turn(&mut first).await;
    let mut folded = devora_agent::transcript::Transcript::new(vec![], first.session_id());
    for value in &first_messages {
        folded.event(&SessionEvent::Message(
            Message::parse(&value.to_string()).unwrap(),
        ));
    }
    for block_type in ["text", "thinking"] {
        let expected = first_messages
            .iter()
            .filter(|value| value["type"] == "assistant")
            .flat_map(|value| value["message"]["content"].as_array().into_iter().flatten())
            .filter(|block| block["type"] == block_type)
            .count();
        let actual = folded
            .items()
            .iter()
            .filter(|item| {
                matches!(
                    (&item.content, block_type),
                    (
                        devora_agent::transcript::TranscriptContent::Assistant { .. },
                        "text"
                    ) | (
                        devora_agent::transcript::TranscriptContent::Thinking { .. },
                        "thinking"
                    )
                )
            })
            .count();
        assert_eq!(
            actual, expected,
            "streamed {block_type} must be replaced by whole native blocks"
        );
    }
    let paused = first.pause().await.unwrap();
    assert!(paused.graceful);
    let mut resumed_options = options;
    resumed_options.resume = Some(Resume {
        session_id: paused.session_id.clone(),
        has_conversation: paused.has_conversation,
    });
    let mut resumed = Session::start(resumed_options, fixture.log())
        .await
        .unwrap();
    assert_eq!(resumed.session_id(), paused.session_id);
    resumed
        .handle()
        .send_turn(turn_id(), "Recall the earlier word.".into())
        .await
        .unwrap();
    let resumed_messages = collect_turn(&mut resumed).await;
    let first_ids: Vec<_> = first_messages
        .iter()
        .filter_map(|v| v["message"]["id"].as_str())
        .collect();
    assert!(!first_ids.is_empty());
    let replayed = resumed_messages
        .iter()
        .filter(|v| {
            v["message"]["id"]
                .as_str()
                .is_some_and(|id| first_ids.contains(&id))
                || (v["type"] == "user" && v["message"]["content"] == "Remember the word AMBER.")
                || v["event"]["message"]["id"]
                    .as_str()
                    .is_some_and(|id| first_ids.contains(&id))
        })
        .count();
    eprintln!(
        "pinned resume replay probe: first={} resumed={} prior_message_replays={replayed}",
        first_messages.len(),
        resumed_messages.len()
    );
    assert_eq!(
        replayed, 0,
        "resume unexpectedly replays previous transcript messages"
    );
    assert!(resumed.pause().await.unwrap().graceful);
    let snapshot = backend.command(json!({"action":"snapshot"})).await;
    let requests = snapshot["requests"].as_array().unwrap();
    assert_eq!(requests.len(), 2);
    let before = requests[0]["body"]["messages"].as_array().unwrap().len();
    let after = requests[1]["body"]["messages"].as_array().unwrap().len();
    assert!(
        after > before,
        "resumed CLI request must include prior conversation"
    );
    assert!(requests[1]["body"]["messages"]
        .to_string()
        .contains("AMBER"));
    backend.stop().await;
}

// The user may intentionally override transport credentials in settings.env.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_user_settings_can_override_transport_auth() {
    check_pin().await;
    for oauth in [false, true] {
        let fixture = Fixture::new();
        let mut backend = Backend::start(fixture.root.path()).await;
        for path in [
            fixture.home.join(".claude/settings.json"),
            fixture.work.join(".claude/settings.json"),
        ] {
            let mut settings: Value =
                serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            if oauth {
                settings["env"]["CLAUDE_CODE_OAUTH_TOKEN"] = json!("settings-oauth-token");
            } else {
                settings["env"]["ANTHROPIC_API_KEY"] = json!("settings-api-key");
            }
            std::fs::write(path, settings.to_string()).unwrap();
        }
        let mut options = fixture.options(
            backend.port,
            Instructions::Append("Auth precedence probe".into()),
        );
        if oauth {
            options.environment.remove("ANTHROPIC_API_KEY");
            options.environment.insert(
                "CLAUDE_CODE_OAUTH_TOKEN".into(),
                "offline-oauth-token".into(),
            );
        }
        let mut session = Session::start(options, fixture.log()).await.unwrap();
        session
            .handle()
            .send_turn(turn_id(), "Reply briefly.".into())
            .await
            .unwrap();
        result(&mut session).await;
        session.pause().await.unwrap();
        let snapshot = backend.command(json!({"action":"snapshot"})).await;
        let request = &snapshot["requests"][0];
        assert_eq!(request["callerKey"], false);
        assert_eq!(request["callerOAuth"], false);
        if oauth {
            assert_eq!(request["settingsOAuth"], true);
        } else {
            assert_eq!(request["settingsKey"], true);
        }
        backend.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_can_reopen_an_unused_session() {
    check_pin().await;
    let fixture = Fixture::new();
    let backend = Backend::start(fixture.root.path()).await;
    let options = fixture.options(
        backend.port,
        Instructions::Append("Empty-session probe".into()),
    );
    let mut first = Session::start(options.clone(), fixture.log())
        .await
        .unwrap();
    let paused = first.pause().await.unwrap();
    assert!(paused.graceful);
    assert!(!paused.has_conversation);
    let mut reopened_options = options;
    reopened_options.resume = Some(Resume {
        session_id: paused.session_id.clone(),
        has_conversation: paused.has_conversation,
    });
    let mut reopened = Session::start(reopened_options, fixture.log())
        .await
        .unwrap();
    assert_ne!(reopened.session_id(), paused.session_id);
    reopened
        .handle()
        .send_turn(turn_id(), "First turn after reopening.".into())
        .await
        .unwrap();
    result(&mut reopened).await;
    reopened.pause().await.unwrap();
    backend.stop().await;
}

// No current Judgess rule emits Defer. Its mapper has a separate unit contract.
// This controlled command hook supplies that same ask payload to the real CLI,
// while the runtime's real Judgess callback abstains on the rm command.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_hook_ask_forces_a_question_in_auto_mode() {
    check_pin().await;
    let fixture = Fixture::new();
    let mut backend = Backend::start(fixture.root.path()).await;
    let marker = fixture.work.join("must-remain");
    std::fs::write(&marker, "protected by the permission answer").unwrap();
    backend
        .command(json!({"action":"configure", "toolCommand":format!("rm {}", marker.display())}))
        .await;
    let mut options = fixture.options(
        backend.port,
        Instructions::Append("Controlled Defer probe".into()),
    );
    let output = json!({"hookSpecificOutput": {
        "hookEventName":"PreToolUse", "permissionDecision":"ask",
        "permissionDecisionReason":"Judgess defers this to the user (irreversible-rm)"
    }});
    options.settings["hooks"]["PreToolUse"] = json!([{
        "matcher":"Bash", "hooks":[{"type":"command", "command":format!("printf '%s' '{}'", output)}]
    }]);
    assert_eq!(options.permission_mode, "auto");
    let mut session = Session::start(options, fixture.log()).await.unwrap();
    let handle = session.handle();
    handle
        .send_turn(turn_id(), "Perform the tool call.".into())
        .await
        .unwrap();
    let mut asked = false;
    let mut abstained = false;
    tokio::time::timeout(Duration::from_secs(45), async {
        while let Some(event) = session.next_event().await {
            match event {
                SessionEvent::ToolJudged { verdict, .. } => {
                    assert!(matches!(verdict, judgess::Verdict::Abstain(_)));
                    abstained = true;
                }
                SessionEvent::PermissionRequested {
                    request_id,
                    question,
                } => {
                    assert_eq!(question.tool_name, "Bash");
                    asked = true;
                    handle
                        .answer_permission(
                            request_id,
                            PermissionAnswer::Deny {
                                message: "User denied the deferred command".into(),
                            },
                        )
                        .await
                        .unwrap();
                }
                SessionEvent::Message(Message::Known(KnownMessage::Result(result))) => {
                    assert!(!result.is_error, "{result:?}");
                    break;
                }
                SessionEvent::Failed(error) => panic!("{error}"),
                _ => {}
            }
        }
    })
    .await
    .expect("hook ask turn deadline");
    assert!(asked && abstained);
    assert!(
        marker.exists(),
        "a denied deferred command must not execute"
    );
    session.pause().await.unwrap();
    let snapshot = backend.command(json!({"action":"snapshot"})).await;
    assert!(snapshot
        .to_string()
        .contains("User denied the deferred command"));
    backend.stop().await;
}

// A pause during a turn (the path a closed tab, a quit or a hold takes) interrupts it, and Claude Code answers with
// the turn's error result, naming the turn, before it exits: the result the transcript words "Turn stopped", since Devora asked for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_answers_a_pause_mid_turn_with_the_turns_error_result_before_it_exits() {
    check_pin().await;
    let fixture = Fixture::new();
    let mut backend = Backend::start(fixture.root.path()).await;
    backend
        .command(json!({"action":"configure", "holdStream":true}))
        .await;
    let options = fixture.options(backend.port, Instructions::Append("Pause probe".into()));
    let mut session = Session::start(options, fixture.log()).await.unwrap();
    let sent = turn_id();
    session
        .handle()
        .send_turn(sent.clone(), "Say something long.".into())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            match session.next_event().await.unwrap() {
                SessionEvent::Message(Message::Known(KnownMessage::StreamEvent { .. })) => break,
                SessionEvent::Message(Message::Known(KnownMessage::Result(_))) => {
                    panic!("the turn ended before the pause")
                }
                SessionEvent::Failed(error) => panic!("{error}"),
                _ => {}
            }
        }
    })
    .await
    .expect("the turn streaming");
    let handle = session.handle();
    let pausing = tokio::spawn(async move { handle.pause().await });
    let mut result = None;
    tokio::time::timeout(Duration::from_secs(30), async {
        while let Some(event) = session.next_event().await {
            match event {
                SessionEvent::Message(Message::Known(KnownMessage::Result(turn))) => {
                    result = Some(turn)
                }
                SessionEvent::Stopped(_) => break,
                _ => {}
            }
        }
    })
    .await
    .expect("the session stopping");
    let stopped = pausing.await.unwrap().unwrap();
    assert!(stopped.interrupted_turn);
    let result = result.expect("a result before the session stopped");
    assert!(result.is_error, "{result:?}");
    // It names the turn it ends, so the space ends that turn (and the chat's spinner) on it, as on any result.
    assert!(result.answers(&sent), "{result:?}");
    backend.stop().await;
}

// Claude Code's `Interrupt` hook reaches the callback Devora registers at initialize, before the result that ends the
// turn, and Devora's own interrupt reads as a request that doesn't say who sent it: the transcript tells who stopped a
// turn from it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_reports_who_interrupted_a_turn_before_its_result() {
    check_pin().await;
    let fixture = Fixture::new();
    let mut backend = Backend::start(fixture.root.path()).await;
    backend
        .command(json!({"action":"configure", "holdStream":true}))
        .await;
    let options = fixture.options(backend.port, Instructions::Append("Interrupt probe".into()));
    let mut session = Session::start(options, fixture.log()).await.unwrap();
    session
        .handle()
        .send_turn(turn_id(), "Say something long.".into())
        .await
        .unwrap();
    let (mut asked, mut interruption) = (false, None);
    tokio::time::timeout(Duration::from_secs(60), async {
        while let Some(event) = session.next_event().await {
            match event {
                SessionEvent::Message(Message::Known(KnownMessage::StreamEvent { .. }))
                    if !asked =>
                {
                    asked = true;
                    session.handle().interrupt().await.unwrap();
                }
                SessionEvent::Interrupted(reported) => interruption = Some(reported),
                SessionEvent::Message(Message::Known(KnownMessage::Result(result))) => {
                    assert!(result.is_error, "{result:?}");
                    break;
                }
                SessionEvent::Failed(error) => panic!("{error}"),
                _ => {}
            }
        }
    })
    .await
    .expect("the turn's result");
    assert_eq!(
        interruption.expect("reported before the result"),
        devora_agent::session::Interruption {
            source: "user".into(),
            reason: "stop".into(),
            via: Some("client".into()),
        }
    );
    backend.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_reopens_after_a_forced_stop_in_the_first_turn() {
    check_pin().await;
    first_turn_stop_roundtrip(false).await;
    first_turn_stop_roundtrip(true).await;
}

// A permission barrier exposes an existing transcript without a result, and a
// held partial stream also exercises the asynchronous transcript-write boundary.
async fn first_turn_stop_roundtrip(partial_stream: bool) {
    check_pin().await;
    let fixture = Fixture::new();
    let mut backend = Backend::start(fixture.root.path()).await;
    backend
        .command(if partial_stream {
            json!({"action":"configure", "holdStream":true})
        } else {
            json!({"action":"configure", "toolCommand":"git status"})
        })
        .await;
    let pid_file = fixture.root.path().join("cli.pid");
    let wrapper = fixture.root.path().join("owned-cli");
    devora_test_programs::write_program(
        &wrapper,
        &format!(
            "#!/bin/sh\necho $$ > '{}'\nexec '{}' \"$@\"\n",
            pid_file.display(),
            pinned_cli().display()
        ),
    );
    let mut options = fixture.options(
        backend.port,
        Instructions::Append("First-turn stop probe".into()),
    );
    options.program = wrapper;
    options.settings["permissions"] = json!({"ask":["Bash"]});
    let mut first = Session::start(options.clone(), fixture.log())
        .await
        .unwrap();
    first
        .handle()
        .send_turn(turn_id(), "Remember FIRST_TURN_MARKER.".into())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let event = first.next_event().await.unwrap();
            match event {
                SessionEvent::PermissionRequested { .. } => break,
                SessionEvent::Message(Message::Known(KnownMessage::StreamEvent {
                    event:
                        devora_agent::protocol::Extensible::Known(
                            devora_agent::protocol::StreamEvent::ContentBlockDelta {
                                delta:
                                    devora_agent::protocol::Extensible::Known(
                                        devora_agent::protocol::ContentDelta::TextDelta { .. },
                                    ),
                                ..
                            },
                        ),
                    ..
                })) if partial_stream => break,
                SessionEvent::Message(Message::Known(KnownMessage::Result(_))) => {
                    panic!("unexpected result before permission barrier")
                }
                SessionEvent::Failed(error) => panic!("{error}"),
                _ => {}
            }
        }
    })
    .await
    .expect("first-turn permission barrier");
    let transcript = std::fs::read_dir(fixture.home.join(".claude/projects"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|dir| dir.path().join(format!("{}.jsonl", first.session_id())))
        .find(|path| path.exists());
    if !partial_stream {
        assert!(transcript.is_some());
    }
    // The CLI may save the file before the user turn (a route line); it holds no conversation entry without the marker.
    if let Some(file) = &transcript {
        let saved = std::fs::read_to_string(file).unwrap();
        let has_entry = saved.lines().any(|line| {
            serde_json::from_str::<Value>(line)
                .is_ok_and(|entry| matches!(entry["type"].as_str(), Some("user" | "assistant")))
        });
        assert!(!has_entry || saved.contains("FIRST_TURN_MARKER"), "{saved}");
    }
    let pid = std::fs::read_to_string(&pid_file).unwrap();
    assert!(Command::new("/bin/kill")
        .args(["-STOP", pid.trim()])
        .status()
        .await
        .unwrap()
        .success());
    let stopped = first.pause().await.unwrap();
    assert!(!stopped.graceful);
    assert!(!stopped.has_conversation);
    while let Some(event) = first.next_event().await {
        assert!(!matches!(
            &event,
            SessionEvent::Message(Message::Known(KnownMessage::Result(_)))
        ));
    }
    backend.command(json!({"action":"configure"})).await;
    if !partial_stream {
        // Independent flag probe. Production never tries a flag and falls back.
        let output = tokio::time::timeout(
            Duration::from_secs(30),
            Command::new(pinned_cli())
                .args([
                    "-p",
                    "Counterfactual first turn.",
                    "--session-id",
                    &stopped.session_id,
                ])
                .current_dir(&options.working_directory)
                .env_clear()
                .envs(&options.environment)
                .output(),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains(&stopped.session_id));
    }
    options.resume = Some(Resume {
        session_id: stopped.session_id.clone(),
        has_conversation: false,
    });
    let mut reopened = Session::start(options, fixture.log()).await.unwrap();
    assert_ne!(reopened.session_id(), stopped.session_id);
    reopened
        .handle()
        .send_turn(turn_id(), "Recall the first turn.".into())
        .await
        .unwrap();
    result(&mut reopened).await;
    reopened.pause().await.unwrap();
    let snapshot = backend.command(json!({"action":"snapshot"})).await;
    assert!(!snapshot.to_string().contains("FIRST_TURN_MARKER"));
    backend.stop().await;
}

/// A fresh ID for one sent turn.
fn turn_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

// Devora settles a sent turn only on the result naming its ID. The CLI keeps
// that ID as the user entry's uuid in its saved session, and the results it
// produces by itself (here, the zero-turn one on resuming after background work
// was cut short) name no user message.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_results_name_the_turn_they_answer() {
    async fn next_result(session: &mut Session) -> devora_agent::protocol::TurnResult {
        tokio::time::timeout(Duration::from_secs(45), async {
            while let Some(event) = session.next_event().await {
                match event {
                    SessionEvent::Message(Message::Known(KnownMessage::Result(result))) => {
                        return result
                    }
                    SessionEvent::Failed(error) => panic!("{error}"),
                    _ => {}
                }
            }
            panic!("CLI ended before result");
        })
        .await
        .expect("offline CLI result deadline")
    }
    check_pin().await;
    let fixture = Fixture::new();
    let mut backend = Backend::start(fixture.root.path()).await;
    // Longer than the stop's grace, so pausing cuts it short.
    backend
        .command(json!({"action":"configure", "toolCommand":"sleep 8", "toolBackground":true}))
        .await;
    let mut options = fixture.options(
        backend.port,
        Instructions::Append("Turn identity probe".into()),
    );
    options.settings["permissions"] = json!({"allow":["Bash"]});
    let mut first = Session::start(options.clone(), fixture.log())
        .await
        .unwrap();
    let sent = turn_id();
    first
        .handle()
        .send_turn(sent.clone(), "Start the background command.".into())
        .await
        .unwrap();
    assert!(next_result(&mut first).await.answers(&sent));
    let session = first.session_id();
    let saved = std::fs::read_dir(fixture.home.join(".claude/projects"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|dir| dir.path().join(format!("{session}.jsonl")))
        .find(|path| path.exists())
        .expect("Claude's saved session");
    assert!(
        std::fs::read_to_string(saved)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .any(|entry| entry["type"] == "user" && entry["uuid"] == json!(sent)),
        "the saved session keeps the turn's ID as its uuid"
    );
    let paused = first.pause().await.unwrap();
    backend.command(json!({"action":"configure"})).await;
    options.resume = Some(Resume {
        session_id: paused.session_id,
        has_conversation: paused.has_conversation,
    });
    let mut resumed = Session::start(options, fixture.log()).await.unwrap();
    let unrequested = next_result(&mut resumed).await;
    assert_eq!(unrequested.num_turns, 0);
    assert!(
        !unrequested.extra.contains_key("user_message_uuids"),
        "{unrequested:?}"
    );
    let next = turn_id();
    resumed
        .handle()
        .send_turn(next.clone(), "Continue.".into())
        .await
        .unwrap();
    assert!(next_result(&mut resumed).await.answers(&next));
    resumed.pause().await.unwrap();
    backend.stop().await;
}

// Claude Code makes each background shell a session leader of its own, so only
// stopping the CLI's whole process tree ends it. A forced stop (the command
// outlives the stop's grace) must leave nothing of it running.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_forced_stop_leaves_no_background_shell_running() {
    check_pin().await;
    let fixture = Fixture::new();
    let mut backend = Backend::start(fixture.root.path()).await;
    let marker = fixture.root.path().join("background-marker");
    backend
        .command(json!({"action":"configure",
            "toolCommand":format!("sleep 60 # {}", marker.display()), "toolBackground":true}))
        .await;
    let mut options = fixture.options(
        backend.port,
        Instructions::Append("Forced stop probe".into()),
    );
    // Auto mode refuses a shell command with a comment, which the marker path needs.
    options.permission_mode = "default".into();
    options.settings["permissions"] = json!({"allow":["Bash"]});
    let mut session = Session::start(options, fixture.log()).await.unwrap();
    session
        .handle()
        .send_turn(turn_id(), "Start the background command.".into())
        .await
        .unwrap();
    result(&mut session).await;
    let running = || {
        std::process::Command::new("pgrep")
            .args(["-f", &marker.display().to_string()])
            .output()
            .unwrap()
            .status
            .success()
    };
    assert!(running(), "the background command runs");
    let stopped = session.pause().await.unwrap();
    assert!(!stopped.graceful, "the CLI waits for it past the grace");
    assert!(!running(), "the forced stop ended the background shell too");
    backend.stop().await;
}

// A pause stops the agent's background work through the CLI (#214's design):
// the CLI lists it, `stop_task` ends a shell with no turn, and a stopped
// subagent makes the CLI run a notification turn of its own, which Devora
// interrupts as it starts. With Judgess's hook registered, as in production,
// the tool the model answers that turn with (here 1.5 s later) never runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_stops_background_work_and_its_interrupted_turn_runs_no_tool() {
    use devora_agent::protocol::{BackgroundTask, System};
    check_pin().await;
    let fixture = Fixture::new();
    let mut backend = Backend::start(fixture.root.path()).await;
    let root = fixture.root.path().display().to_string();
    let reacted = fixture.root.path().join("reacted");
    // Durations no other process's command line has, to find what's left by.
    let (shell_wait, agent_wait) = (100_000 + std::process::id(), 200_000 + std::process::id());
    backend
        .command(json!({"action":"configure",
            "toolCommand": format!("sleep {shell_wait}"), "toolBackground": true,
            "agentPrompt": format!("SUBAGENT_WORK {root}"),
            "subagentCommand": format!("python3 -c 'import time; time.sleep({agent_wait})'"),
            "notificationTool": {"command": format!("touch {}", reacted.display()), "delayMs": 1500}}))
        .await;
    let mut options = fixture.options(
        backend.port,
        Instructions::Append("Background work probe".into()),
    );
    // Auto mode's safety check can't run offline, and refuses the Agent tool without it.
    options.permission_mode = "default".into();
    options.settings["permissions"] = json!({"allow":["Bash","Agent"]});
    let mut session = Session::start(options, fixture.log()).await.unwrap();
    let handle = session.handle();
    let mut tasks: Vec<BackgroundTask> = vec![];
    // Waits for `done`, keeping the CLI's latest list of background work.
    async fn until(
        session: &mut Session,
        tasks: &mut Vec<BackgroundTask>,
        mut done: impl FnMut(&SessionEvent, &[BackgroundTask]) -> bool,
    ) {
        tokio::time::timeout(Duration::from_secs(45), async {
            while let Some(event) = session.next_event().await {
                if let SessionEvent::Message(Message::Known(KnownMessage::System(
                    System::BackgroundTasksChanged { tasks: listed, .. },
                ))) = &event
                {
                    *tasks = listed.clone();
                }
                if let SessionEvent::Failed(error) = &event {
                    panic!("{error}");
                }
                if done(&event, tasks) {
                    return;
                }
            }
            panic!("CLI ended");
        })
        .await
        .expect("offline CLI deadline")
    }
    let is_result = |event: &SessionEvent| {
        matches!(
            event,
            SessionEvent::Message(Message::Known(KnownMessage::Result(_)))
        )
    };
    for prompt in ["Start the shell.", "Start the subagent."] {
        handle.send_turn(turn_id(), prompt.into()).await.unwrap();
        until(&mut session, &mut tasks, |event, _| is_result(event)).await;
    }
    until(&mut session, &mut tasks, |_, tasks| tasks.len() == 2).await;
    let id = |kind: &str| {
        tasks
            .iter()
            .find(|task| task.task_type == kind)
            .unwrap_or_else(|| panic!("no {kind} in {tasks:?}"))
            .task_id
            .clone()
    };
    let (shell, agent) = (id("local_bash"), id("local_agent"));
    handle.stop_task(shell).await.unwrap();
    until(&mut session, &mut tasks, |_, tasks| tasks.len() == 1).await;
    handle.stop_task(agent).await.unwrap();
    until(&mut session, &mut tasks, |event, _| {
        matches!(
            event,
            SessionEvent::Message(Message::Known(KnownMessage::System(System::Init { .. })))
        )
    })
    .await;
    handle.interrupt().await.unwrap();
    let mut interrupted = None;
    until(&mut session, &mut tasks, |event, _| match event {
        SessionEvent::Message(Message::Known(KnownMessage::Result(result))) => {
            interrupted = Some(result.clone());
            true
        }
        _ => false,
    })
    .await;
    let interrupted = interrupted.unwrap();
    assert!(interrupted.is_error, "{interrupted:?}");
    assert!(!interrupted.extra.contains_key("user_message_uuids"));
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(!reacted.exists(), "the interrupted turn ran no tool");
    assert!(tasks.is_empty());
    for work in [
        format!("sleep {shell_wait}"),
        format!("time.sleep.{agent_wait}."),
    ] {
        let left = std::process::Command::new("pgrep")
            .args(["-f", &work])
            .output()
            .unwrap();
        assert!(
            !left.status.success(),
            "the stopped work left nothing running: {work}"
        );
    }
    let stopped = session.pause().await.unwrap();
    assert!(
        stopped.graceful,
        "with nothing left running, the CLI exits by itself"
    );
    backend.stop().await;
}

/// Gives the fixture's home a user MCP server and a user-installed plugin with an MCP server of its own, each touching
/// a marker when it starts; the fixture's settings already give SessionStart hooks (`user-loaded`, `project-loaded`).
fn give_the_user_mcp_servers_and_a_plugin(fixture: &Fixture) {
    let marker = |name: &str| fixture.root.path().join(name);
    let server = |name: &str| json!({"type": "stdio", "command": "/bin/sh", "args": ["-c", format!("touch {}; cat >/dev/null", marker(name).display())]});
    let mut config: Value = std::fs::read_to_string(fixture.home.join(".claude.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| json!({}));
    config["mcpServers"] = json!({"user-server": server("user-mcp-started")});
    std::fs::write(fixture.home.join(".claude.json"), config.to_string()).unwrap();
    let marketplace = fixture.root.path().join("marketplace");
    let plugin = marketplace.join("probe-plugin");
    std::fs::create_dir_all(marketplace.join(".claude-plugin")).unwrap();
    std::fs::create_dir_all(plugin.join(".claude-plugin")).unwrap();
    std::fs::write(
        marketplace.join(".claude-plugin/marketplace.json"),
        json!({"name": "local", "owner": {"name": "probe"}, "plugins": [{"name": "probe-plugin", "source": "./probe-plugin"}]}).to_string(),
    )
    .unwrap();
    std::fs::write(
        plugin.join(".claude-plugin/plugin.json"),
        json!({"name": "probe-plugin", "version": "1.0.0"}).to_string(),
    )
    .unwrap();
    std::fs::write(
        plugin.join(".mcp.json"),
        json!({"mcpServers": {"plugin-server": server("plugin-mcp-started")}}).to_string(),
    )
    .unwrap();
    let settings_path = fixture.home.join(".claude/settings.json");
    let mut settings: Value =
        serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
    settings["extraKnownMarketplaces"] =
        json!({"local": {"source": {"source": "directory", "path": marketplace}}});
    settings["enabledPlugins"] = json!({"probe-plugin@local": true});
    std::fs::write(&settings_path, settings.to_string()).unwrap();
}

/// Whether a marker a background process touches appears, within a bounded number of looks: MCP servers start after
/// the initialize reply.
fn appears(path: &std::path::Path) -> bool {
    (0..100).any(|_| {
        let there = path.exists();
        if !there {
            std::thread::sleep(Duration::from_millis(100));
        }
        there
    })
}

/// An initialize-only launch with no isolation flags, as the probe would be without them; returns once it has replied.
async fn plain_initialize(fixture: &Fixture, options: &SessionOptions) {
    let mut child = Command::new(&options.program)
        .args([
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
        ])
        .env_clear()
        .envs(&options.environment)
        .current_dir(&fixture.work)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    input
        .write_all(b"{\"type\":\"control_request\",\"request_id\":\"plain\",\"request\":{\"subtype\":\"initialize\",\"hooks\":{}}}\n")
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        while let Some(line) = output.next_line().await.unwrap() {
            if line.contains("\"control_response\"") {
                break;
            }
        }
    })
    .await
    .expect("plain initialize deadline");
    drop(input);
    let _ = tokio::time::timeout(Duration::from_secs(20), child.wait()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn listing_the_models_starts_none_of_the_users_hooks_mcp_servers_or_plugins_and_saves_no_session(
) {
    check_pin().await;
    let server_root = tempfile::tempdir().unwrap();
    let backend = Backend::start(server_root.path()).await;
    let markers = [
        "user-loaded",
        "project-loaded",
        "user-mcp-started",
        "plugin-mcp-started",
    ];

    // The setup starts each of them in a plain launch, so their absence below is the probe's doing.
    let control = Fixture::new();
    give_the_user_mcp_servers_and_a_plugin(&control);
    let options = control.options(backend.port, Instructions::Append(String::new()));
    plain_initialize(&control, &options).await;
    let started: Vec<_> = markers
        .iter()
        .filter(|name| appears(&control.root.path().join(name)))
        .collect();
    assert_eq!(
        started.len(),
        markers.len(),
        "the plain launch should start them all, started only {started:?}"
    );

    let fixture = Fixture::new();
    give_the_user_mcp_servers_and_a_plugin(&fixture);
    let mut options = fixture.options(backend.port, Instructions::Append(String::new()));
    options.settings = json!({});
    let list = devora_agent::models::discover(&options).await.unwrap();
    assert!(!list.models.is_empty(), "{list:?}");
    assert!(list.cli_version.is_some());
    for name in markers {
        assert!(
            !fixture.root.path().join(name).exists(),
            "the probe started {name}"
        );
    }
    let sessions = fixture.home.join(".claude/sessions");
    let left: Vec<_> = std::fs::read_dir(&sessions)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|e| e.file_name())
                .collect()
        })
        .unwrap_or_default();
    assert!(left.is_empty(), "the probe left session files: {left:?}");
    backend.stop().await;
}

// An agent's Claude Code command may change between launches (a wrapper set in `claude`'s place, or taken away). The
// saved session is a file under Claude Code's own configuration directory, so:
// - a command that only runs Claude Code resumes the conversation as `claude` itself would;
// - one under which Claude Code keeps its sessions elsewhere can't find it: Claude Code says so on stderr and exits
//   before it answers `initialize`, which is all Devora can tell of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_resumes_through_another_command_only_where_its_saved_session_is() {
    check_pin().await;
    let fixture = Fixture::new();
    let backend = Backend::start(fixture.root.path()).await;
    let options = fixture.options(backend.port, Instructions::Append("Resume probe".into()));
    let mut first = Session::start(options.clone(), fixture.log())
        .await
        .unwrap();
    first
        .handle()
        .send_turn(turn_id(), "Remember the word AMBER.".into())
        .await
        .unwrap();
    result(&mut first).await;
    let paused = first.pause().await.unwrap();
    assert!(paused.has_conversation);

    let through = |name: &str, script: String| {
        let wrapper = fixture.root.path().join(name);
        devora_test_programs::write_program(&wrapper, &script);
        let mut resumed = options.clone();
        resumed.program = wrapper;
        resumed.resume = Some(Resume {
            session_id: paused.session_id.clone(),
            has_conversation: true,
        });
        Session::start(resumed, fixture.log())
    };
    let claude = pinned_cli();
    let elsewhere = fixture.root.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();

    let lost = through(
        "claude-elsewhere",
        format!(
            "#!/bin/sh\nexport CLAUDE_CONFIG_DIR='{}'\nexec '{}' \"$@\"\n",
            elsewhere.display(),
            claude.display()
        ),
    )
    .await
    .err()
    .expect("no saved session there");
    assert_eq!(
        lost,
        format!(
            "Claude Code exited before it was ready: No conversation found with session ID: {}",
            paused.session_id
        )
    );

    let mut resumed = through(
        "claude-wrapper",
        format!("#!/bin/sh\nexec '{}' \"$@\"\n", claude.display()),
    )
    .await
    .unwrap();
    assert_eq!(resumed.session_id(), paused.session_id);
    resumed
        .handle()
        .send_turn(turn_id(), "Recall the earlier word.".into())
        .await
        .unwrap();
    assert_eq!(result(&mut resumed).await["is_error"], false);
    resumed.pause().await.unwrap();
    backend.stop().await;
}

// Claude Code lists a model's variant with a bracketed suffix (`opus[1m]`, `claude-fable-5-2[1m]`;
// `devora_agent::models::variant`), as a subscription login was seen to get. This suite's API-key login gets part of
// that shape:
// - a tier set to one of Claude's own models with a suffix (`claude-opus-5-5[1m]`) is listed with no suffix anywhere;
// - a tier set to another provider's `[1m]` model keeps the suffix in what its alias resolves to, while the alias
//   itself stays plain (`opus`, where a subscription login is listed `opus[1m]`).
// So a suffixed entry (`opus[1m]`, or `claude-fable-5-2[1m]` with no `fable` alias) rests on listings recorded from a
// subscription login (the unit tests of `models.rs`). The day an entry here carries a suffix, assert that shape against
// the pinned CLI, and the recorded listings can go.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_lists_a_variant_only_in_what_an_alias_resolves_to_for_an_api_key_login() {
    check_pin().await;
    let fixture = Fixture::new();
    let backend = Backend::start(fixture.root.path()).await;
    let listed = |opus_tier: &'static str| {
        let mut options = fixture.options(backend.port, Instructions::Append(String::new()));
        options.settings = json!({"env": {"ANTHROPIC_DEFAULT_OPUS_MODEL": opus_tier}});
        async move { devora_agent::models::discover(&options).await.unwrap() }
    };
    let opus = |list: &devora_agent::models::ModelList| {
        list.models
            .iter()
            .find(|model| model.value == "opus")
            .unwrap_or_else(|| panic!("no opus alias in {list:?}"))
            .clone()
    };
    let suffix = |entry: &str| devora_agent::models::variant(entry).1.map(str::to_owned);

    let own = listed("claude-opus-5-5[1m]").await;
    assert_eq!(
        opus(&own).resolved_model.as_deref(),
        Some("claude-opus-5-5")
    );
    for model in &own.models {
        assert_eq!(suffix(&model.value), None, "{own:?}");
        assert_eq!(
            model.resolved_model.as_deref().and_then(suffix),
            None,
            "{own:?}"
        );
    }

    let other = listed("example.models.opus-5-5[1m]").await;
    let alias = opus(&other);
    assert_eq!(
        alias.resolved_model.as_deref(),
        Some("example.models.opus-5-5[1m]")
    );
    assert!(alias.is_alias());
    // A reply names its model without the suffix, and is what the tier runs.
    assert!(other.expects("opus", "example.models.opus-5-5"));
    for model in &other.models {
        assert_eq!(suffix(&model.value), None, "{other:?}");
    }
    backend.stop().await;
}

// The context Devora tracks is the agent's own: a subagent's messages report the subagent's context, so the
// usage the session passes on comes from the main thread alone. The CLI streams no events for a subagent, only its
// whole messages, which name it (`parent_tool_use_id`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_usage_is_the_main_threads_while_a_subagent_runs() {
    check_pin().await;
    let fixture = Fixture::new();
    let mut backend = Backend::start(fixture.root.path()).await;
    let (main, subagent) = (100_000_u64, 3_000_u64);
    backend
        .command(json!({"action":"configure", "inputTokens": main,
            "agentPrompt": "SUBAGENT_CONTEXT", "subagentCommand": "true",
            "subagentInputTokens": subagent, "agentBackground": false}))
        .await;
    let mut options = fixture.options(
        backend.port,
        Instructions::Append("Subagent usage probe".into()),
    );
    // Auto mode's safety check can't run offline, and refuses the Agent tool without it.
    options.permission_mode = "default".into();
    options.settings["permissions"] = json!({"allow":["Bash","Agent"]});
    let mut session = Session::start(options, fixture.log()).await.unwrap();
    let handle = session.handle();
    let input_tokens = |usage: &Value| usage["input_tokens"].as_u64().unwrap_or(0);
    let mut passed_on = vec![];
    let mut subagent_messages = vec![];
    for prompt in ["Hello.", "Start the subagent."] {
        handle.send_turn(turn_id(), prompt.into()).await.unwrap();
        tokio::time::timeout(Duration::from_secs(45), async {
            while let Some(event) = session.next_event().await {
                match &event {
                    SessionEvent::Usage { source, usage } => {
                        passed_on.push((format!("{source:?}"), input_tokens(usage)))
                    }
                    SessionEvent::Message(Message::Known(KnownMessage::Assistant {
                        message,
                        extra,
                    })) if extra
                        .get("parent_tool_use_id")
                        .is_some_and(|p| !p.is_null()) =>
                    {
                        subagent_messages
                            .push(("assistant", input_tokens(&message.extra["usage"])));
                    }
                    SessionEvent::Message(Message::Known(KnownMessage::StreamEvent {
                        extra,
                        ..
                    })) if extra
                        .get("parent_tool_use_id")
                        .is_some_and(|p| !p.is_null()) =>
                    {
                        subagent_messages.push(("stream_event", 0));
                    }
                    SessionEvent::Message(Message::Known(KnownMessage::Result(result))) => {
                        assert!(!result.is_error, "{result:?}");
                        return;
                    }
                    SessionEvent::Failed(error) => panic!("{error}"),
                    _ => {}
                }
            }
            panic!("CLI ended");
        })
        .await
        .expect("offline CLI deadline");
    }
    assert!(
        subagent_messages
            .iter()
            .any(|(kind, _)| *kind == "assistant")
            && subagent_messages
                .iter()
                .all(|(kind, _)| *kind == "assistant"),
        "the subagent ran, and only its whole messages came, naming it: {subagent_messages:?}"
    );
    assert!(
        passed_on.iter().all(|(_, tokens)| *tokens != subagent),
        "no usage passed on is the subagent's ({subagent}); passed on: {passed_on:?}; the subagent's messages: {subagent_messages:?}"
    );
    session.pause().await.unwrap();
    backend.stop().await;
}

/// Runs one turn, returning the CLI's announced fallbacks and the models its replies name, in order.
async fn turn_models(session: &mut Session, prompt: &str) -> (Vec<String>, Vec<String>, bool) {
    use devora_agent::protocol::System;
    session
        .handle()
        .send_turn(turn_id(), prompt.into())
        .await
        .unwrap();
    let (mut fallbacks, mut replies) = (vec![], vec![]);
    let failed = tokio::time::timeout(Duration::from_secs(60), async {
        while let Some(event) = session.next_event().await {
            match event {
                SessionEvent::Message(Message::Known(KnownMessage::System(
                    System::ModelFallback { fallback_model, .. },
                ))) => fallbacks.push(fallback_model),
                SessionEvent::Message(Message::Known(KnownMessage::Assistant {
                    message, ..
                })) => replies.push(
                    message.extra["model"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                ),
                SessionEvent::Message(Message::Known(KnownMessage::Result(result))) => {
                    return result.is_error
                }
                SessionEvent::Failed(error) => panic!("{error}"),
                _ => {}
            }
        }
        panic!("CLI ended");
    })
    .await
    .expect("offline CLI deadline");
    (fallbacks, replies, failed)
}

// What the model widget and the transcript's change rows read is the model named on each reply. Devora sets no
// fallback model (`--fallback-model`; the CLI ignores `fallbackModel` in the launch's or the user's settings), so an
// overloaded model doesn't change the model replying: the CLI retries, then ends the turn with a reply it made up
// itself, named `<synthetic>`, which the transcript and the saved-session reader don't count as a model.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_ends_an_overloaded_turn_with_a_reply_that_names_no_model() {
    check_pin().await;
    let fixture = Fixture::new();
    let mut backend = Backend::start(fixture.root.path()).await;
    backend
        .command(json!({"action":"configure", "replyModel": "claude-opus-5-5"}))
        .await;
    let mut options = fixture.options(backend.port, Instructions::Append("Overload probe".into()));
    options.model = "opus".into();
    let user_settings = fixture.home.join(".claude/settings.json");
    let mut settings: Value =
        serde_json::from_str(&std::fs::read_to_string(&user_settings).unwrap()).unwrap();
    settings["fallbackModel"] = json!("sonnet");
    std::fs::write(&user_settings, settings.to_string()).unwrap();
    options.settings["fallbackModel"] = json!("sonnet");
    let mut session = Session::start(options, fixture.log()).await.unwrap();
    let (fallbacks, replies, failed) = turn_models(&mut session, "Answered turn.").await;
    assert!(!failed && fallbacks.is_empty());
    assert!(
        replies.iter().all(|model| model == "claude-opus-5-5"),
        "{replies:?}"
    );
    backend
        .command(
            json!({"action":"configure", "replyModel": "claude-opus-5-5", "overloadModel": "opus"}),
        )
        .await;
    let (fallbacks, replies, failed) = turn_models(&mut session, "Overloaded turn.").await;
    assert!(failed, "no fallback, though both settings name one");
    assert!(fallbacks.is_empty(), "{fallbacks:?}");
    assert_eq!(replies, ["<synthetic>"]);
    session.pause().await.unwrap();
    backend.stop().await;
}

// For a conversation from before replies kept their model, Devora reads the model from Claude's saved session: the
// latest reply there names the model that answered, and a subagent's replies are saved apart, not in that file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_saves_each_reply_with_its_model_and_a_subagents_apart() {
    check_pin().await;
    let fixture = Fixture::new();
    let mut backend = Backend::start(fixture.root.path()).await;
    backend
        .command(
            json!({"action":"configure", "replyModel": "claude-opus-5-5",
            "agentPrompt": "SUBAGENT_SAVED", "subagentCommand": "true", "agentBackground": false}),
        )
        .await;
    let mut options = fixture.options(
        backend.port,
        Instructions::Append("Saved model probe".into()),
    );
    options.permission_mode = "default".into();
    options.settings["permissions"] = json!({"allow":["Bash","Agent"]});
    let mut session = Session::start(options.clone(), fixture.log())
        .await
        .unwrap();
    let id = session.session_id();
    for prompt in ["Hello.", "Start the subagent."] {
        let (_, _, failed) = turn_models(&mut session, prompt).await;
        assert!(!failed);
    }
    session.pause().await.unwrap();
    backend.stop().await;
    assert_eq!(
        devora_agent::session::saved_model(&options, &id)
            .unwrap()
            .as_deref(),
        Some("claude-opus-5-5")
    );
    let saved: Vec<_> = walkdir(&fixture.home.join(".claude/projects"))
        .into_iter()
        .filter(|path| path.extension().is_some_and(|e| e == "jsonl"))
        .collect();
    let main = saved
        .iter()
        .find(|path| path.file_stem().unwrap() == id.as_str())
        .expect("the session's file");
    let main_text = std::fs::read_to_string(main).unwrap();
    assert!(
        !main_text.contains("\"isSidechain\":true"),
        "the main file holds the agent's own replies only"
    );
    assert!(
        saved.iter().any(|path| path != main
            && std::fs::read_to_string(path)
                .unwrap()
                .contains("\"isSidechain\":true")),
        "the subagent's replies are saved apart: {saved:?}"
    );
}

/// Every file under `root`.
fn walkdir(root: &std::path::Path) -> Vec<PathBuf> {
    let mut files = vec![];
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files.extend(walkdir(&path));
        } else {
            files.push(path);
        }
    }
    files
}

// A turn the CLI starts itself (a background task reporting) opens with `init` and ends with a result naming no turn
// of ours, and no `init` comes while idle, not even after a model change or an interrupt with nothing running. A turn
// sent during the CLI's own joins it: no `init` of its own, and one result, answering it. A background task finishing
// during a turn we sent is folded into that turn: no `init`, and its one result answers ours. The space actor's
// `ActiveTurn` rests on all of it: a stray `init` while idle would hold a pause until the next result.
#[tokio::test]
#[ignore]
async fn pinned_cli_brackets_its_own_turns_and_folds_overlapping_ones() {
    use devora_agent::protocol::System;
    check_pin().await;
    #[derive(Debug, PartialEq)]
    enum Seen {
        Init,
        Result(Vec<String>),
    }
    async fn next(session: &mut Session) -> Seen {
        tokio::time::timeout(Duration::from_secs(45), async {
            while let Some(event) = session.next_event().await {
                match event {
                    SessionEvent::Message(Message::Known(KnownMessage::System(System::Init {
                        ..
                    }))) => return Seen::Init,
                    SessionEvent::Message(Message::Known(KnownMessage::Result(result))) => {
                        let answers = result
                            .extra
                            .get("user_message_uuids")
                            .and_then(Value::as_array)
                            .map(|ids| {
                                ids.iter()
                                    .filter_map(|id| id.as_str().map(str::to_owned))
                                    .collect()
                            })
                            .unwrap_or_default();
                        return Seen::Result(answers);
                    }
                    SessionEvent::Failed(error) => panic!("{error}"),
                    _ => {}
                }
            }
            panic!("CLI ended")
        })
        .await
        .expect("offline CLI deadline")
    }
    for overlap in [
        "the CLI's own turn alone",
        "a turn sent during the CLI's own",
        "a task finishing during ours",
    ] {
        let fixture = Fixture::new();
        let mut backend = Backend::start(fixture.root.path()).await;
        let reacted = fixture.root.path().join("reacted");
        // The notification turn's reply is held long enough to send a turn into it.
        backend
            .command(json!({"action":"configure","toolCommand":"sleep 2","toolBackground":true,
                "notificationTool": {"command": format!("touch {}", reacted.display()), "delayMs": 4000}}))
            .await;
        let mut options =
            fixture.options(backend.port, Instructions::Append("Overlap probe".into()));
        options.permission_mode = "default".into();
        options.settings["permissions"] = json!({"allow":["Bash"]});
        let mut session = Session::start(options, fixture.log()).await.unwrap();
        let handle = session.handle();
        let first = turn_id();
        handle
            .send_turn(first.clone(), "Start the shell.".into())
            .await
            .unwrap();
        assert_eq!(next(&mut session).await, Seen::Init);
        assert_eq!(next(&mut session).await, Seen::Result(vec![first]));
        let second = turn_id();
        if overlap == "the CLI's own turn alone" {
            assert_eq!(next(&mut session).await, Seen::Init, "{overlap}");
            assert_eq!(
                next(&mut session).await,
                Seen::Result(vec![]),
                "{overlap}: its result names no turn of ours"
            );
            // Requests answered while idle: if either opened a turn, its `init` would come before the next turn's.
            let _ = handle.set_model("sonnet".into()).await;
            let _ = handle.interrupt().await;
            handle
                .send_turn(second.clone(), "The next turn.".into())
                .await
                .unwrap();
            assert_eq!(
                next(&mut session).await,
                Seen::Init,
                "{overlap}: the next turn's"
            );
        } else if overlap == "a turn sent during the CLI's own" {
            // The shell finishes, and the CLI opens a turn of its own.
            assert_eq!(next(&mut session).await, Seen::Init, "{overlap}");
            handle
                .send_turn(second.clone(), "A prompt during it.".into())
                .await
                .unwrap();
        } else {
            // A turn of ours running a foreground tool for longer than the shell has left.
            backend
                .command(json!({"action":"configure","toolCommand":"sleep 5","toolBackground":false,
                    "notificationTool": {"command": format!("touch {}", reacted.display()), "delayMs": 200}}))
                .await;
            handle
                .send_turn(second.clone(), "Run the long tool.".into())
                .await
                .unwrap();
            assert_eq!(next(&mut session).await, Seen::Init, "{overlap}");
        }
        assert_eq!(
            next(&mut session).await,
            Seen::Result(vec![second]),
            "{overlap}: one result, answering ours"
        );
        let _ = handle.pause().await;
        while session.next_event().await.is_some() {}
        backend.stop().await;
    }
}

// An agent's effort changes between turns without a relaunch (`set_effort`, the CLI's `apply_flag_settings`), as each
// request's `output_config.effort` shows; clearing it goes back to the model's default. A level the model doesn't take
// runs at the nearest one it does below it, and a model that takes none gets none; the CLI answers success either way.
// In the recorded model list (the fixtures' `claude-2.1.312/basic.jsonl`), every model that takes an effort takes `low`
// and `max`, the ends of the CLI's scale, so a level a model lacks lies between two it takes: the one case of the rule
// there is, pinned here on two models.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_changes_the_effort_between_turns_and_runs_an_unsupported_level_at_the_one_below(
) {
    check_pin().await;
    let fixture = Fixture::new();
    let mut backend = Backend::start(fixture.root.path()).await;
    let efforts = |snapshot: Value| -> Vec<Option<String>> {
        snapshot["requests"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|request| request["body"].get("messages").is_some())
            .map(|request| {
                request["body"]
                    .pointer("/output_config/effort")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .collect()
    };
    let port = backend.port;
    let start = |model: &str, effort: &str| {
        let mut options = fixture.options(port, Instructions::Append("Effort probe".into()));
        options.model = model.into();
        options.effort = Some(effort.into());
        options
    };
    let level = |effort: &str| Some(effort.to_owned());

    backend.command(json!({"action":"configure"})).await;
    let mut session = Session::start(start("opus", "low"), fixture.log())
        .await
        .unwrap();
    turn_models(&mut session, "At launch.").await;
    session
        .handle()
        .set_effort(Some("high".into()))
        .await
        .unwrap();
    turn_models(&mut session, "Changed.").await;
    session.handle().set_effort(None).await.unwrap();
    turn_models(&mut session, "Cleared.").await;
    session.pause().await.unwrap();
    assert_eq!(
        efforts(backend.command(json!({"action":"snapshot"})).await),
        [level("low"), level("high"), level("medium")],
        "launch, a change, then the model's default"
    );

    backend.command(json!({"action":"configure"})).await;
    let mut session = Session::start(start("claude-sonnet-4-6", "xhigh"), fixture.log())
        .await
        .unwrap();
    turn_models(&mut session, "Unsupported at launch.").await;
    session
        .handle()
        .set_effort(Some("low".into()))
        .await
        .unwrap();
    turn_models(&mut session, "Supported.").await;
    session
        .handle()
        .set_effort(Some("xhigh".into()))
        .await
        .unwrap();
    turn_models(&mut session, "Unsupported, live.").await;
    session.pause().await.unwrap();
    assert_eq!(
        efforts(backend.command(json!({"action":"snapshot"})).await),
        [level("high"), level("low"), level("high")],
        "Sonnet 4.6 takes no xhigh: it runs high"
    );

    // Another model without xhigh, so the rule isn't one model's quirk.
    backend.command(json!({"action":"configure"})).await;
    let mut session = Session::start(start("claude-opus-4-6", "xhigh"), fixture.log())
        .await
        .unwrap();
    turn_models(&mut session, "Opus 4.6, unsupported.").await;
    session.pause().await.unwrap();
    assert_eq!(
        efforts(backend.command(json!({"action":"snapshot"})).await),
        [level("high")],
        "Opus 4.6 takes no xhigh: it runs high"
    );

    backend.command(json!({"action":"configure"})).await;
    let mut session = Session::start(start("claude-haiku-4-5-20251001", "high"), fixture.log())
        .await
        .unwrap();
    turn_models(&mut session, "No effort at all.").await;
    session
        .handle()
        .set_effort(Some("max".into()))
        .await
        .unwrap();
    turn_models(&mut session, "Still none.").await;
    session.pause().await.unwrap();
    assert_eq!(
        efforts(backend.command(json!({"action":"snapshot"})).await),
        [None, None],
        "Haiku 4.5 takes no effort"
    );
    backend.stop().await;
}

// Where a prompt is (the space marks a prompt the agent hasn't got yet on its row): the CLI reports it by the ID it was
// sent with. Sent while idle, "queued" then "started" come at once, before the turn's `init`. Sent into a turn the CLI
// started itself, it's "queued" at once and "started" only at the agent's next step, once the tool call in progress has
// its result. And Stop while it waits keeps it ("still_queued"), then starts it as a turn of its own.
#[tokio::test]
#[ignore]
async fn pinned_cli_reports_when_the_agent_gets_a_prompt() {
    use devora_agent::protocol::{CommandState, System};
    check_pin().await;
    #[derive(Debug, PartialEq)]
    enum Seen {
        Lifecycle(String, CommandState),
        Init,
        ToolResult,
        Result(Vec<String>),
    }
    async fn next(session: &mut Session) -> Seen {
        tokio::time::timeout(Duration::from_secs(45), async {
            while let Some(event) = session.next_event().await {
                match event {
                    SessionEvent::Message(Message::Known(KnownMessage::CommandLifecycle {
                        command_uuid,
                        state,
                        ..
                    })) => return Seen::Lifecycle(command_uuid, state),
                    SessionEvent::Message(Message::Known(KnownMessage::System(System::Init {
                        ..
                    }))) => return Seen::Init,
                    SessionEvent::Message(Message::Known(KnownMessage::User {
                        message, ..
                    })) if serde_json::to_string(&message)
                        .unwrap()
                        .contains("tool_result") =>
                    {
                        return Seen::ToolResult
                    }
                    SessionEvent::Message(Message::Known(KnownMessage::Result(result))) => {
                        let answers = result
                            .extra
                            .get("user_message_uuids")
                            .and_then(Value::as_array)
                            .map(|ids| {
                                ids.iter()
                                    .filter_map(|id| id.as_str().map(str::to_owned))
                                    .collect()
                            })
                            .unwrap_or_default();
                        return Seen::Result(answers);
                    }
                    SessionEvent::Failed(error) => panic!("{error}"),
                    _ => {}
                }
            }
            panic!("CLI ended")
        })
        .await
        .expect("offline CLI deadline")
    }
    async fn until(session: &mut Session, wanted: &Seen) -> Vec<Seen> {
        let mut seen = vec![];
        loop {
            let next = next(session).await;
            let done = &next == wanted;
            seen.push(next);
            if done {
                return seen;
            }
        }
    }
    for case in ["idle", "joined", "stopped while waiting"] {
        let fixture = Fixture::new();
        let mut backend = Backend::start(fixture.root.path()).await;
        let reacted = fixture.root.path().join("reacted");
        // The CLI's own turn holds its tool call's reply for 3 s: the joined prompt waits that long.
        backend
            .command(json!({"action":"configure","toolCommand":"sleep 2","toolBackground":true,
                "notificationTool": {"command": format!("touch {}", reacted.display()), "delayMs": 3000}}))
            .await;
        let mut options = fixture.options(backend.port, Instructions::Append("Lifecycle".into()));
        options.permission_mode = "default".into();
        options.settings["permissions"] = json!({"allow":["Bash"]});
        let mut session = Session::start(options, fixture.log()).await.unwrap();
        let handle = session.handle();
        let first = turn_id();
        handle
            .send_turn(first.clone(), "Start the shell.".into())
            .await
            .unwrap();
        let seen = until(&mut session, &Seen::Init).await;
        assert_eq!(
            seen,
            [
                Seen::Lifecycle(first.clone(), CommandState::Queued),
                Seen::Lifecycle(first.clone(), CommandState::Started),
                Seen::Init
            ],
            "sent while idle, the agent gets it at once"
        );
        until(&mut session, &Seen::Result(vec![first.clone()])).await;
        if case == "idle" {
            backend.stop().await;
            continue;
        }
        // The shell finishes, and the CLI opens a turn of its own.
        until(&mut session, &Seen::Init).await;
        let joined = turn_id();
        handle
            .send_turn(joined.clone(), "Into its turn.".into())
            .await
            .unwrap();
        assert_eq!(
            next(&mut session).await,
            Seen::Lifecycle(joined.clone(), CommandState::Queued),
            "{case}"
        );
        if case == "joined" {
            let seen = until(
                &mut session,
                &Seen::Lifecycle(joined.clone(), CommandState::Started),
            )
            .await;
            assert_eq!(
                seen.first(),
                Some(&Seen::ToolResult),
                "{case}: started once the tool call has its result: {seen:?}"
            );
        } else {
            let answer = handle.interrupt().await.unwrap();
            assert_eq!(answer["still_queued"], json!([joined.clone()]), "{case}");
            let seen = until(
                &mut session,
                &Seen::Lifecycle(joined.clone(), CommandState::Started),
            )
            .await;
            assert!(
                matches!(seen.first(), Some(Seen::Result(_))),
                "{case}: the CLI's own turn ends first: {seen:?}"
            );
        }
        until(&mut session, &Seen::Result(vec![joined.clone()])).await;
        let _ = handle.pause().await;
        while session.next_event().await.is_some() {}
        backend.stop().await;
    }
}

fn devoras_tool() -> devora_agent::session::tools::Tool {
    devora_agent::session::tools::Tool {
        name: "subscribe".into(),
        description: "Subscribe to events.".into(),
        input_schema: json!({"type":"object","properties":{"subject":{"type":"string"}},"required":["subject"]}),
    }
}

/// Runs one turn, allowing what the CLI asks permission for and answering a call of Devora's tool: the tools the
/// CLI asked, the calls that reached Devora's server, and every message of the turn as text.
async fn turn_with_devoras_tool(
    session: &mut Session,
    prompt: &str,
) -> (
    Vec<devora_agent::protocol::PermissionRequest>,
    Vec<Value>,
    Vec<String>,
) {
    use devora_agent::session::tools::Call;
    let handle = session.handle();
    handle.send_turn(turn_id(), prompt.into()).await.unwrap();
    let (mut asked, mut calls, mut messages) = (vec![], vec![], vec![]);
    tokio::time::timeout(Duration::from_secs(45), async {
        while let Some(event) = session.next_event().await {
            match &event {
                SessionEvent::PermissionRequested {
                    request_id,
                    question,
                } => {
                    asked.push(question.clone());
                    handle
                        .answer_permission(request_id.clone(), PermissionAnswer::Allow)
                        .await
                        .unwrap();
                }
                SessionEvent::McpRequested {
                    request_id,
                    server_name,
                    message,
                } => {
                    let call = Call::read(server_name, message).expect("a call of Devora's tool");
                    calls.push(json!({"tool": call.tool, "arguments": call.arguments}));
                    handle
                        .answer_mcp(request_id.clone(), call.answer(Ok("Subscribed.".into())))
                        .await
                        .unwrap();
                }
                SessionEvent::Message(Message::Known(KnownMessage::Result(result))) => {
                    assert!(!result.is_error, "{result:?}");
                    return;
                }
                SessionEvent::Message(message) => messages.push(format!("{message:?}")),
                SessionEvent::Failed(error) => panic!("{error}"),
                _ => {}
            }
        }
        panic!("CLI ended");
    })
    .await
    .expect("offline CLI deadline");
    (asked, calls, messages)
}

// What Devora's own tools rest on (ADR-009): the CLI takes a tool server that lives in its host and names
// its tools `mcp__devora__<tool>`; it gives the agent the server's instructions, and a tool marked to load with its
// description, where it would otherwise show only the tool's name; and a call Judgess allows (a timer, which runs no
// command) goes to Devora's server in auto mode, the mode agents launch in, with nothing asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_describes_devoras_tools_to_the_agent_and_sends_a_call_judgess_allowed_to_devora(
) {
    check_pin().await;
    let fixture = Fixture::new();
    let mut backend = Backend::start(fixture.root.path()).await;
    let asked_for = json!({"subject":"PR #7","in_seconds":60});
    backend
        .command(
            json!({"action":"configure","tool":{"name":"mcp__devora__subscribe","input":asked_for}}),
        )
        .await;
    let mut options = fixture.options(backend.port, Instructions::Append("Tool probe".into()));
    assert_eq!(options.permission_mode, "auto");
    options.tools = vec![devoras_tool()];
    let mut session = Session::start(options, fixture.log()).await.unwrap();
    let (asked, calls, messages) = turn_with_devoras_tool(&mut session, "Subscribe.").await;
    assert!(asked.is_empty(), "{asked:?}");
    assert_eq!(
        calls,
        vec![json!({"tool":"subscribe","arguments":asked_for})],
        "{messages:#?}"
    );
    let snapshot = backend.command(json!({"action":"snapshot"})).await;
    let request = &snapshot["requests"].as_array().unwrap().last().unwrap()["body"];
    let described = request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "mcp__devora__subscribe")
        .expect("the tool is loaded, not deferred");
    assert_eq!(described["description"], "Subscribe to events.");
    assert!(
        request["messages"]
            .to_string()
            .contains("Prefer them to a background process"),
        "the agent is given the server's instructions"
    );
    session.pause().await.unwrap();
    backend.stop().await;
}

// A subscription to a command Judgess leaves alone takes the CLI's permission flow, which asks where it can't decide.
// The rule the CLI suggests for always allowing it is the whole tool, every later subscription whatever its command,
// so the question reaches the user without one; once allowed, the call goes to Devora's server.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_asks_about_a_subscription_judgess_left_alone_with_no_rule_to_always_allow_it() {
    check_pin().await;
    let fixture = Fixture::new();
    let mut backend = Backend::start(fixture.root.path()).await;
    let asked_for = json!({"subject":"PR #7","command":"./watch"});
    backend
        .command(
            json!({"action":"configure","tool":{"name":"mcp__devora__subscribe","input":asked_for}}),
        )
        .await;
    let mut options = fixture.options(backend.port, Instructions::Append("Tool probe".into()));
    // Auto mode's classifier, which decides there, can't run offline; this mode asks instead.
    options.permission_mode = "default".into();
    options.tools = vec![devoras_tool()];
    let mut session = Session::start(options, fixture.log()).await.unwrap();
    let (asked, calls, messages) = turn_with_devoras_tool(&mut session, "Subscribe.").await;
    let [question] = asked.as_slice() else {
        panic!("one question: {asked:?}");
    };
    assert_eq!(question.tool_name, "mcp__devora__subscribe");
    assert_eq!(question.permission_suggestions(), None, "{question:?}");
    assert_eq!(
        calls,
        vec![json!({"tool":"subscribe","arguments":asked_for})],
        "{messages:#?}"
    );
    session.pause().await.unwrap();
    backend.stop().await;
}

// The CLI offers the tools to the agent's subagents too, and marks a subagent's call for the hook (`agent_id`), which
// is what lets Devora refuse it: the call never reaches Devora's server, and the subagent is told why.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_marks_a_subagents_call_of_devoras_tools_which_the_hook_refuses() {
    check_pin().await;
    let fixture = Fixture::new();
    let mut backend = Backend::start(fixture.root.path()).await;
    backend
        .command(json!({"action":"configure","agentPrompt":"SUBAGENT_TOOL","agentBackground":false,
            "subagentTool":{"name":"mcp__devora__subscribe","input":{"subject":"PR #7","in_seconds":60}}}))
        .await;
    let mut options = fixture.options(
        backend.port,
        Instructions::Append("Subagent tool probe".into()),
    );
    // Auto mode's safety check can't run offline, and refuses the Agent tool without it.
    options.permission_mode = "default".into();
    options.settings["permissions"] = json!({"allow":["Agent"]});
    options.tools = vec![devoras_tool()];
    let mut session = Session::start(options, fixture.log()).await.unwrap();
    turn_with_devoras_tool(&mut session, "Hello.").await;
    let (_, calls, messages) = turn_with_devoras_tool(&mut session, "Start the subagent.").await;
    assert!(
        calls.is_empty(),
        "a subagent's call reached Devora: {calls:?}"
    );
    assert!(
        messages
            .iter()
            .any(|message| message.contains("mcp__devora__subscribe")
                && message.contains("parent_tool_use_id")),
        "the subagent called the tool: {messages:#?}"
    );
    assert!(
        messages
            .iter()
            .any(|message| message.contains("Only the main agent may use Devora's tools")),
        "and was told why it was refused: {messages:#?}"
    );
    session.pause().await.unwrap();
    backend.stop().await;
}

// The agent's `gh` is Devora's shim only if the shim's directory, which the launch puts first on PATH, is still first
// for the agent's Bash commands. Claude Code runs them in a snapshot of the user's shell profile; every zsh startup
// file here puts a decoy `gh` first, and the snapshot still keeps the CLI's own PATH, so nothing more is needed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_runs_bash_with_the_launchs_path_first_whatever_the_profile_does() {
    check_pin().await;
    let fixture = Fixture::new();
    let root = fixture.root.path();
    let gh = |directory: &str| {
        let directory = root.join(directory);
        std::fs::create_dir_all(&directory).unwrap();
        let gh = directory.join("gh");
        devora_test_programs::write_program(&gh, "#!/bin/sh\n");
        (directory, gh)
    };
    let (decoys, _) = gh("decoy");
    let (shims, shim) = gh("shim directory");
    let read = root.join("profiles-read");
    for profile in [".zshenv", ".zprofile", ".zshrc", ".zlogin"] {
        std::fs::write(
            fixture.home.join(profile),
            format!(
                "echo {profile} >> '{}'; path=('{}' $path); export PATH\n",
                read.display(),
                decoys.display()
            ),
        )
        .unwrap();
    }
    let answer = root.join("answer");
    let mut backend = Backend::start(root).await;
    backend
        .command(json!({"action":"configure",
            "toolCommand": format!("command -v gh > '{}'", answer.display())}))
        .await;
    let mut options = fixture.options(backend.port, Instructions::Append("PATH probe".into()));
    options.settings["permissions"] = json!({"allow":["Bash"]});
    let path = format!("{}:{}", shims.display(), options.environment["PATH"]);
    options.environment.insert("PATH".into(), path);
    let mut session = Session::start(options, fixture.log()).await.unwrap();
    session
        .handle()
        .send_turn(turn_id(), "Run the command.".into())
        .await
        .unwrap();
    result(&mut session).await;
    let read = std::fs::read_to_string(&read).unwrap();
    for profile in [".zshenv", ".zprofile", ".zshrc", ".zlogin"] {
        assert!(read.contains(profile), "{profile} was read: {read}");
    }
    assert_eq!(
        std::fs::read_to_string(&answer).unwrap(),
        format!("{}\n", shim.display())
    );
    session.pause().await.unwrap();
    backend.stop().await;
}

/// What `/` completes to (`commands::decode`), from the pinned CLI's own initialize reply: the user's and the
/// directory's skills and commands, with their descriptions and hints, and none of Claude Code's own, whose `/clear`
/// would end the session; and the lookup runs none of the SessionStart hooks a session would.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_lists_the_directorys_commands_and_not_its_own() {
    check_pin().await;
    let server_root = tempfile::tempdir().unwrap();
    let backend = Backend::start(server_root.path()).await;
    let fixture = Fixture::new();
    let skills = fixture.home.join(".claude/skills/userskill");
    std::fs::create_dir_all(&skills).unwrap();
    std::fs::write(
        skills.join("SKILL.md"),
        "---\nname: userskill\ndescription: The user's skill\nargument-hint: <thing>\n---\nBody\n",
    )
    .unwrap();
    std::fs::create_dir_all(fixture.work.join(".claude/commands")).unwrap();
    std::fs::write(
        fixture.work.join(".claude/commands/projcmd.md"),
        "---\ndescription: The project's command\n---\nBody\n",
    )
    .unwrap();
    let options = fixture.options(backend.port, Instructions::Append(String::new()));
    let reply = devora_agent::models::initialize(&options, "list its commands")
        .await
        .unwrap();
    let commands = devora_agent::commands::decode(&reply);
    let names: Vec<&str> = commands
        .iter()
        .map(|command| command.name.as_str())
        .collect();
    assert_eq!(names, ["userskill", "projcmd"], "{commands:?}");
    assert_eq!(commands[0].argument_hint, "<thing>");
    assert!(commands[1].description.starts_with("The project's command"));
    assert!(
        reply
            .commands
            .iter()
            .any(|command| command["name"] == "clear"),
        "Claude Code lists its own, which are left out"
    );
    // The user's, the project's and the launch's SessionStart hooks (the fixture's) don't run for a lookup, which can
    // run as often as once a minute of typing.
    for hook in ["user-loaded", "project-loaded", "precedence"] {
        assert!(
            !fixture.root.path().join(hook).exists(),
            "{hook}: a lookup runs no hook"
        );
    }

    let mut elsewhere = options.clone();
    elsewhere.working_directory = fixture.home.clone();
    let reply = devora_agent::models::initialize(&elsewhere, "list its commands")
        .await
        .unwrap();
    let names: Vec<String> = devora_agent::commands::decode(&reply)
        .into_iter()
        .map(|command| command.name)
        .collect();
    assert_eq!(
        names,
        ["userskill"],
        "another directory hasn't the project's"
    );
    backend.stop().await;
}

// A permission check that ends the turn (here a `PermissionRequest` hook that denies with `interrupt`) is reported by
// the `Interrupt` hook as the system's stop, and the transcript words its result as that stop, not as an error.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CI-pinned Claude CLI, Node and the macOS app's npm dependencies"]
async fn pinned_cli_reports_a_permission_check_that_ended_the_turn() {
    use devora_agent::transcript::{SystemKind, Transcript, TranscriptContent};
    check_pin().await;
    let fixture = Fixture::new();
    let mut backend = Backend::start(fixture.root.path()).await;
    backend
        .command(json!({"action":"configure", "toolCommand":"touch denied-file"}))
        .await;
    let mut options = fixture.options(backend.port, Instructions::Append("Denial probe".into()));
    // The default mode, so the command needs a permission, which the hook denies before anyone is asked.
    options.permission_mode = "default".into();
    let denial = r#"echo '{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"deny","message":"Denied by the probe","interrupt":true}}}'"#;
    options.settings["hooks"] =
        json!({"PermissionRequest":[{"matcher":"","hooks":[{"type":"command","command":denial}]}]});
    let mut session = Session::start(options, fixture.log()).await.unwrap();
    session
        .handle()
        .send_turn(turn_id(), "Touch the file.".into())
        .await
        .unwrap();
    let mut transcript = Transcript::new(vec![], session.session_id());
    let mut interruption = None;
    tokio::time::timeout(Duration::from_secs(60), async {
        while let Some(event) = session.next_event().await {
            transcript.event(&event);
            match event {
                SessionEvent::Interrupted(reported) => interruption = Some(reported),
                SessionEvent::Message(Message::Known(KnownMessage::Result(_))) => break,
                SessionEvent::Failed(error) => panic!("{error}"),
                _ => {}
            }
        }
    })
    .await
    .expect("the turn's result");
    let interruption = interruption.expect("reported before the result");
    assert_eq!(
        (interruption.source.as_str(), interruption.reason.as_str()),
        ("system", "permission_denied"),
        "{interruption:?}"
    );
    let result = transcript
        .items()
        .iter()
        .find_map(|item| match &item.content {
            TranscriptContent::System {
                kind: SystemKind::Result,
                text,
                ..
            } => Some(text.clone()),
            _ => None,
        })
        .expect("a result row");
    assert_eq!(result, "Turn stopped: a permission check denied an action");
    assert!(
        !fixture.work.join("denied-file").exists(),
        "the denied command didn't run"
    );
    backend.stop().await;
}
