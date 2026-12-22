#![cfg(unix)]

use devora_agent::protocol::{Extensible, KnownMessage, Message};
use devora_agent::session::*;
use devora_app::log::Log;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Writes the fake CLI, run by Python's absolute path, since the session clears `PATH`.
fn write_fake_cli(path: &Path) {
    let source = include_str!("support/fake_cli.py")
        .split_once('\n')
        .unwrap()
        .1;
    devora_test_programs::write_python_program(path, source);
}

struct Fixture {
    root: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        write_fake_cli(&root.path().join("fake-cli"));
        Self { root }
    }

    fn options(&self) -> SessionOptions {
        let crate_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        SessionOptions {
            program: self.root.path().join("fake-cli"),
            working_directory: self.root.path().into(),
            instructions: Instructions::Append("Caller instructions".into()),
            model: "haiku".into(),
            effort: Some("high".into()),
            permission_mode: "auto".into(),
            plugins: vec![
                Plugin {
                    name: "judgess".into(),
                    directory: "/excluded/judgess".into(),
                },
                Plugin {
                    name: "other".into(),
                    directory: "/included/other".into(),
                },
            ],
            settings: json!({"env":{"DISABLE_AUTO_COMPACT":"0","CONFIGURED":"yes"}}),
            environment: BTreeMap::from_iter([
                ("PATH".into(), std::env::var("PATH").unwrap()),
                ("HOME".into(), self.root.path().to_str().unwrap().into()),
                (
                    "DEVORA_FAKE_FIXTURES".into(),
                    crate_root
                        .join("tests/fixtures/claude-2.1.312")
                        .to_str()
                        .unwrap()
                        .into(),
                ),
                (
                    "DEVORA_FAKE_REPORT".into(),
                    self.root
                        .path()
                        .join("report.jsonl")
                        .to_str()
                        .unwrap()
                        .into(),
                ),
                ("EXPLICIT_CALLER_ENV".into(), "yes".into()),
                (
                    "ANTHROPIC_API_KEY".into(),
                    "fake-secret-transport-value".into(),
                ),
            ]),
            resume: None,
            tools: vec![],
            tool_groups: std::collections::BTreeSet::new(),
        }
    }

    fn log(&self) -> Arc<Log> {
        Arc::new(Log::open(&self.root.path().join("session.log")).unwrap())
    }

    fn reports(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("report.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

async fn event(session: &mut Session, matches: impl Fn(&SessionEvent) -> bool) -> SessionEvent {
    tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(event) = session.next_event().await {
            if matches(&event) {
                return event;
            }
        }
        panic!("session ended before expected event");
    })
    .await
    .expect("session event deadline")
}

async fn turn_ended(session: &mut Session) {
    event(session, |event| {
        matches!(
            event,
            SessionEvent::Message(Message::Known(KnownMessage::Result(_)))
        )
    })
    .await;
}

#[tokio::test]
async fn launch_is_explicit_and_a_session_runs_multiple_turns() {
    let fixture = Fixture::new();
    let mut session = Session::start(fixture.options(), fixture.log())
        .await
        .unwrap();
    let handle = session.handle();
    handle.send_turn(turn_id(), "first".into()).await.unwrap();
    let usage = event(&mut session, |event| {
        matches!(
            event,
            SessionEvent::Usage {
                source: UsageSource::Assistant,
                ..
            }
        )
    })
    .await;
    let SessionEvent::Usage { usage, .. } = usage else {
        unreachable!()
    };
    assert!(usage["input_tokens"].is_number());
    turn_ended(&mut session).await;
    handle.send_turn(turn_id(), "second".into()).await.unwrap();
    turn_ended(&mut session).await;
    session.pause().await.unwrap();
    let reports = fixture.reports();
    let start = &reports[0];
    assert_eq!(
        start["cwd"],
        fixture
            .root
            .path()
            .canonicalize()
            .unwrap()
            .to_str()
            .unwrap()
    );
    assert_eq!(start["environment"]["EXPLICIT_CALLER_ENV"], "yes");
    assert_eq!(start["environment"]["DISABLE_AUTO_COMPACT"], "1");
    let env = start["environment"].as_object().unwrap();
    let allowed = [
        "PATH",
        "HOME",
        "DEVORA_FAKE_FIXTURES",
        "DEVORA_FAKE_REPORT",
        "EXPLICIT_CALLER_ENV",
        "ANTHROPIC_API_KEY",
        "DISABLE_AUTO_COMPACT",
        // Python initializes locale and CoreFoundation text encoding on macOS.
        "LC_CTYPE",
        "__CF_USER_TEXT_ENCODING",
    ];
    assert!(
        env.keys().all(|key| allowed.contains(&key.as_str())),
        "{env:?}"
    );
    let args = start["args"].as_array().unwrap();
    assert!(!args.contains(&json!("/excluded/judgess")));
    assert!(args.contains(&json!("/included/other")));
    assert!(!args.contains(&json!("--setting-sources")));
    assert!(!args.contains(&json!("--bare")));
    let settings = args.iter().position(|value| value == "--settings").unwrap();
    let settings: Value = serde_json::from_str(args[settings + 1].as_str().unwrap()).unwrap();
    assert_eq!(settings["env"]["DISABLE_AUTO_COMPACT"], "1");
    assert_eq!(settings["env"]["CONFIGURED"], "yes");
    assert!(!settings["env"]
        .as_object()
        .unwrap()
        .contains_key("ANTHROPIC_API_KEY"));
    assert!(!args.iter().any(|argument| argument
        .as_str()
        .is_some_and(|value| value.contains("fake-secret-transport-value"))));
}

#[tokio::test]
async fn questions_can_apply_suggested_rules_and_withdrawn_answers_are_rejected() {
    let fixture = Fixture::new();
    let mut session = Session::start(fixture.options(), fixture.log())
        .await
        .unwrap();
    let handle = session.handle();
    handle
        .send_turn(turn_id(), "permission".into())
        .await
        .unwrap();
    let SessionEvent::PermissionRequested {
        request_id,
        question,
    } = event(&mut session, |event| {
        matches!(event, SessionEvent::PermissionRequested { .. })
    })
    .await
    else {
        unreachable!()
    };
    assert_eq!(question.decision_reason(), Some("Ask rule"));
    assert_eq!(question.tool_use_id, "tool-1");
    handle
        .answer_permission(request_id, PermissionAnswer::AllowWithSuggestedRule)
        .await
        .unwrap();
    let SessionEvent::Message(Message::Raw(answer))=event(&mut session,|event|matches!(event,SessionEvent::Message(Message::Raw(value)) if value["type"]=="fake_answer")).await else { unreachable!() };
    assert_eq!(answer["answer"]["behavior"], "allow");
    assert_eq!(
        answer["answer"]["updatedPermissions"][0]["destination"],
        "localSettings"
    );
    turn_ended(&mut session).await;
    handle
        .send_turn(turn_id(), "cancel-permission".into())
        .await
        .unwrap();
    event(&mut session,|event|matches!(event,SessionEvent::PermissionCancelled { request_id } if request_id=="question")).await;
    assert!(handle
        .answer_permission("question".into(), PermissionAnswer::Allow)
        .await
        .unwrap_err()
        .contains("no longer pending"));
    turn_ended(&mut session).await;
    session.pause().await.unwrap();
}

#[tokio::test]
async fn judgess_and_mcp_are_driven_over_the_real_child_stdio() {
    let fixture = Fixture::new();
    let mut session = Session::start(fixture.options(), fixture.log())
        .await
        .unwrap();
    let handle = session.handle();
    handle
        .send_turn(turn_id(), "hook:eval foo".into())
        .await
        .unwrap();
    let SessionEvent::ToolJudged {
        tool_use_id,
        verdict,
    } = event(&mut session, |event| {
        matches!(event, SessionEvent::ToolJudged { .. })
    })
    .await
    else {
        unreachable!()
    };
    assert_eq!(tool_use_id.as_deref(), Some("tool-1"));
    assert_eq!(verdict.kind().as_str(), "deny");
    let SessionEvent::Message(Message::Raw(answer))=event(&mut session,|event|matches!(event,SessionEvent::Message(Message::Raw(value)) if value["type"]=="fake_answer")).await else { unreachable!() };
    assert_eq!(
        answer["answer"]["hookSpecificOutput"]["permissionDecision"],
        "deny"
    );
    turn_ended(&mut session).await;
    handle.send_turn(turn_id(), "mcp".into()).await.unwrap();
    let SessionEvent::McpRequested {
        request_id,
        message,
        ..
    } = event(&mut session, |event| {
        matches!(event, SessionEvent::McpRequested { .. })
    })
    .await
    else {
        unreachable!()
    };
    assert_eq!(message["method"], "tools/list");
    handle
        .answer_mcp(
            request_id,
            json!({"jsonrpc":"2.0","id":1,"result":{"tools":[]}}),
        )
        .await
        .unwrap();
    let SessionEvent::Message(Message::Raw(answer)) = event(&mut session, |event|
        matches!(event,SessionEvent::Message(Message::Raw(value)) if value["type"]=="fake_answer")
    ).await else { unreachable!() };
    assert_eq!(
        answer["answer"]["mcp_response"],
        json!({"jsonrpc":"2.0","id":1,"result":{"tools":[]}})
    );
    turn_ended(&mut session).await;
    session.pause().await.unwrap();
}

#[tokio::test]
async fn pause_interrupts_before_eof_and_reopening_resumes_the_same_id() {
    let fixture = Fixture::new();
    let mut session = Session::start(fixture.options(), fixture.log())
        .await
        .unwrap();
    let handle = session.handle();
    handle.send_turn(turn_id(), "stream".into()).await.unwrap();
    event(&mut session,|event|matches!(event,SessionEvent::Message(Message::Raw(value)) if value["type"]=="fake_stream_ready")).await;
    let stopped = session.pause().await.unwrap();
    assert!(stopped.graceful);
    let mut interruption = false;
    let mut stopped_event = false;
    while let Some(event) = session.next_event().await {
        match event {
            SessionEvent::Message(Message::Known(KnownMessage::Result(result))) => {
                interruption = result.is_error
            }
            SessionEvent::Stopped(info) => {
                assert_eq!(info, stopped);
                stopped_event = true;
            }
            _ => {}
        }
    }
    assert!(
        interruption && stopped_event,
        "pause must retain the final transcript events"
    );
    let reports = fixture.reports();
    let interrupt = reports
        .iter()
        .position(|value| value["kind"] == "interrupt")
        .unwrap();
    let eof = reports
        .iter()
        .position(|value| value["kind"] == "eof")
        .unwrap();
    assert!(interrupt < eof);
    let mut options = fixture.options();
    options.resume = Some(Resume {
        session_id: stopped.session_id.clone(),
        has_conversation: stopped.has_conversation,
    });
    let mut reopened = Session::start(options, fixture.log()).await.unwrap();
    assert_eq!(reopened.session_id(), stopped.session_id);
    event(&mut reopened, |event| {
        matches!(event, SessionEvent::Ready { resumed: true, .. })
    })
    .await;
    reopened.pause().await.unwrap();
}

#[tokio::test]
async fn crash_recovery_preserves_id_model_effort_and_mode_and_bounds_crash_loops() {
    let fixture = Fixture::new();
    let mut session = Session::start(fixture.options(), fixture.log())
        .await
        .unwrap();
    let handle = session.handle();
    handle.set_model("sonnet".into()).await.unwrap();
    handle.set_effort(Some("max".into())).await.unwrap();
    handle.set_permission_mode("plan".into()).await.unwrap();
    let id = session.session_id().to_owned();
    handle
        .send_turn(turn_id(), "establish conversation".into())
        .await
        .unwrap();
    turn_ended(&mut session).await;
    handle.send_turn(turn_id(), "crash".into()).await.unwrap();
    event(&mut session, |event| {
        matches!(event, SessionEvent::Ready { resumed: true, .. })
    })
    .await;
    let starts: Vec<_> = fixture
        .reports()
        .into_iter()
        .filter(|value| value["kind"] == "start")
        .collect();
    assert_eq!(starts.len(), 2);
    let args = starts[1]["args"].as_array().unwrap();
    for (key, value) in [
        ("--resume", id.as_str()),
        ("--model", "sonnet"),
        ("--effort", "max"),
        ("--permission-mode", "plan"),
    ] {
        let index = args.iter().position(|arg| arg == key).unwrap();
        assert_eq!(args[index + 1], value);
    }
    assert!(args.contains(&json!("--allow-account-switch")));
    handle.send_turn(turn_id(), "crash".into()).await.unwrap();
    event(&mut session, |event| {
        matches!(event, SessionEvent::Failed(_))
    })
    .await;
    assert_eq!(
        fixture
            .reports()
            .iter()
            .filter(|value| value["kind"] == "start")
            .count(),
        2
    );
    assert!(session.pause().await.is_err());
}

#[tokio::test]
async fn usage_compaction_and_once_per_problem_drift_are_visible() {
    let fixture = Fixture::new();
    let log = fixture.log();
    let mut session = Session::start(fixture.options(), log).await.unwrap();
    let handle = session.handle();
    handle.send_turn(turn_id(), "drift".into()).await.unwrap();
    let mut drifts = vec![];
    let mut raw_assistants = 0;
    loop {
        match session.next_event().await.unwrap() {
            SessionEvent::ProtocolDrift(drift) => drifts.push(drift),
            SessionEvent::Message(Message::Raw(value)) if value["type"] == "assistant" => {
                raw_assistants += 1
            }
            SessionEvent::Message(Message::Known(KnownMessage::Result(_))) => break,
            _ => {}
        }
    }
    assert_eq!(raw_assistants, 3);
    // Once per kind, subtype and class of error, each with the message as it came and why it didn't fit. A kind or
    // subtype Devora doesn't know is no drift: it is only logged (below).
    let [assistant, missing, init] = drifts.as_slice() else {
        panic!("{drifts:?}");
    };
    assert_eq!(
        (assistant.kind.as_str(), &assistant.subtype),
        ("assistant", &None)
    );
    assert_eq!(assistant.message, json!({"type":"assistant","message":7}));
    assert_eq!(
        missing.error_class(),
        "missing field `message`",
        "another problem of the same kind"
    );
    assert_eq!(init.subtype.as_deref(), Some("init"));
    assert_eq!(init.error_class(), "missing field `session_id`");
    handle.send_turn(turn_id(), "compact".into()).await.unwrap();
    let SessionEvent::Compacted(metadata) = event(&mut session, |event| {
        matches!(event, SessionEvent::Compacted(_))
    })
    .await
    else {
        unreachable!()
    };
    assert_eq!(metadata.trigger, "manual");
    turn_ended(&mut session).await;
    session.pause().await.unwrap();
    let log = std::fs::read_to_string(fixture.root.path().join("session.log")).unwrap();
    assert_eq!(log.matches("protocol drift").count(), 3);
    // Each unknown kind or subtype is logged once per session, with its text values replaced by their length.
    let unknown: Vec<&str> = log
        .lines()
        .filter(|line| line.contains("a message Devora doesn't know"))
        .collect();
    assert_eq!(unknown.len(), 3, "{unknown:?}");
    for (line, what) in unknown.iter().zip([
        "(kind future_message)",
        "(kind system, subtype future_subtype)",
        "(kind system, subtype other_future_subtype)",
    ]) {
        assert!(line.contains(what), "{line}");
    }
    assert!(
        unknown[1].contains(r#""note":"<13 chars>""#),
        "{}",
        unknown[1]
    );
    assert!(!log.contains("private words"), "{log}");
}

#[tokio::test]
async fn initialization_and_invalid_protocol_fail_visibly() {
    let fixture = Fixture::new();
    let mut options = fixture.options();
    options
        .environment
        .insert("DEVORA_FAKE_INIT_ERROR".into(), "1".into());
    let refused = Session::start(options, fixture.log()).await.err().unwrap();
    assert!(refused.contains("initialize refused"), "{refused}");
    let mut session = Session::start(fixture.options(), fixture.log())
        .await
        .unwrap();
    session
        .handle()
        .send_turn(turn_id(), "malformed".into())
        .await
        .unwrap();
    let SessionEvent::Failed(error) = event(&mut session, |event| {
        matches!(event, SessionEvent::Failed(_))
    })
    .await
    else {
        unreachable!()
    };
    assert!(error.contains("invalid Claude protocol JSON"));
    assert!(session.pause().await.is_err());
}

// A CLI that exits before it's ready fails the session with the last thing it said. Something it left behind may hold
// its stderr and keep writing (a command that ran Claude Code as its child): the session reads on only until a deadline,
// rather than for as long as lines keep coming.
#[tokio::test]
async fn a_cli_that_exits_before_it_is_ready_fails_even_while_something_keeps_writing_to_its_stderr(
) {
    let fixture = Fixture::new();
    let (still_writing, writer) = (
        fixture.root.path().join("writer-done"),
        fixture.root.path().join("writer-pid"),
    );
    let program = fixture.root.path().join("leaves-a-writer");
    // The writer goes on for ten seconds, a line every 50 ms, each well inside any per-line wait.
    devora_test_programs::write_program(
        &program,
        &format!(
            "#!/bin/sh\n[ \"$1\" = --version ] && {{ echo '2.1.330 (Claude Code)'; exit 0; }}\n\
             ( i=0; while [ $i -lt 200 ]; do echo noise >&2; sleep 0.05; i=$((i+1)); done; touch '{}' ) >/dev/null &\n\
             echo $! > '{}'\necho 'No conversation found' >&2\nexit 1\n",
            still_writing.display(),
            writer.display()
        ),
    );
    let mut options = fixture.options();
    options.program = program;

    let error = Session::start(options, fixture.log()).await.err().unwrap();
    assert!(
        error.starts_with("Claude Code exited before it was ready: "),
        "{error}"
    );
    assert!(
        !still_writing.exists(),
        "the session failed while the writer was still at it"
    );
    let pid = std::fs::read_to_string(&writer).unwrap();
    let _ = std::process::Command::new("kill").arg(pid.trim()).status();
}

#[tokio::test]
async fn an_unsupported_cli_is_rejected_before_session_start() {
    let fixture = Fixture::new();
    let mut options = fixture.options();
    options
        .environment
        .insert("DEVORA_FAKE_VERSION".into(), "2.1.311".into());
    assert!(Session::start(options, fixture.log())
        .await
        .err()
        .unwrap()
        .contains("unsupported"));
    assert!(!fixture.root.path().join("report.jsonl").exists());
}

#[tokio::test]
async fn an_unknown_request_stays_raw_and_gets_an_explicit_unsupported_response() {
    let fixture = Fixture::new();
    let mut session = Session::start(fixture.options(), fixture.log())
        .await
        .unwrap();
    let handle = session.handle();
    handle
        .send_turn(turn_id(), "unknown-request".into())
        .await
        .unwrap();
    event(&mut session, |event| {
        matches!(event,
            SessionEvent::Message(Message::Known(KnownMessage::ControlRequest {
                request: Extensible::Raw(value), ..
            })) if value["subtype"] == "future_request"
        )
    })
    .await;
    let SessionEvent::Message(Message::Raw(answer))=event(&mut session,|event|matches!(event,SessionEvent::Message(Message::Raw(value)) if value["type"]=="fake_answer")).await else { unreachable!() };
    assert_eq!(answer["answer"]["error"], "unsupported CLI control request");
    turn_ended(&mut session).await;
    let stopped = handle.pause().await.unwrap();
    let SessionEvent::Stopped(event) = event(&mut session, |event| {
        matches!(event, SessionEvent::Stopped(_))
    })
    .await
    else {
        unreachable!()
    };
    assert_eq!(event, stopped);
    assert!(handle.send_turn(turn_id(), "late".into()).await.is_err());
    drop(session);
}

#[tokio::test]
async fn an_unresponsive_process_is_reaped_after_the_pause_grace_period() {
    let fixture = Fixture::new();
    let mut session = Session::start(fixture.options(), fixture.log())
        .await
        .unwrap();
    session
        .handle()
        .send_turn(turn_id(), "ignore-interrupt".into())
        .await
        .unwrap();
    event(&mut session,|event|matches!(event,SessionEvent::Message(Message::Raw(value)) if value["type"]=="fake_stream_ready")).await;
    let stopped = tokio::time::timeout(Duration::from_secs(10), session.pause())
        .await
        .expect("bounded pause")
        .unwrap();
    assert!(!stopped.graceful);
    let reports = fixture.reports();
    assert!(reports.iter().any(|report| report["kind"] == "interrupt"));
}

#[tokio::test]
async fn an_unused_session_recovers_with_a_fresh_id_without_resuming() {
    let fixture = Fixture::new();
    let mut options = fixture.options();
    options.environment.insert(
        "DEVORA_FAKE_CRASH_UNUSED".into(),
        fixture
            .root
            .path()
            .join("crashed-once")
            .to_str()
            .unwrap()
            .into(),
    );
    let mut session = Session::start(options, fixture.log()).await.unwrap();
    event(&mut session, |event| {
        matches!(
            event,
            SessionEvent::Exited {
                restarting: true,
                ..
            }
        )
    })
    .await;
    event(&mut session, |event| {
        matches!(event, SessionEvent::Ready { resumed: false, .. })
    })
    .await;
    let starts: Vec<_> = fixture
        .reports()
        .into_iter()
        .filter(|row| row["kind"] == "start")
        .collect();
    assert_eq!(starts.len(), 2);
    let ids: Vec<_> = starts
        .iter()
        .map(|start| {
            let args = start["args"].as_array().unwrap();
            assert!(!args.contains(&json!("--resume")));
            assert!(!args.contains(&json!("--allow-account-switch")));
            let index = args.iter().position(|arg| arg == "--session-id").unwrap();
            args[index + 1].as_str().unwrap().to_owned()
        })
        .collect();
    assert_ne!(ids[0], ids[1]);
    assert_eq!(session.session_id(), ids[1]);
    assert!(!session.pause().await.unwrap().has_conversation);
}

#[tokio::test]
async fn a_control_timeout_uses_the_same_bounded_recovery_as_a_crash() {
    let fixture = Fixture::new();
    let mut session = Session::start(fixture.options(), fixture.log())
        .await
        .unwrap();
    let handle = session.handle();
    handle
        .send_turn(turn_id(), "establish conversation".into())
        .await
        .unwrap();
    turn_ended(&mut session).await;
    for attempt in 0..2 {
        let control = handle.clone();
        let reply = tokio::spawn(async move { control.set_model("hang".into()).await });
        event(&mut session, |event| matches!(event,
            SessionEvent::Message(Message::Raw(value)) if value["type"] == "fake_control_waiting"
        )).await;
        // Advance only after the child confirms it received the request. Real
        // subprocess I/O remains on the running clock during restart.
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(30)).await;
        tokio::time::resume();
        assert!(reply.await.unwrap().is_err());
        event(&mut session, |event| {
            matches!(event,
                SessionEvent::Exited { restarting, .. } if *restarting == (attempt == 0)
            )
        })
        .await;
        if attempt == 0 {
            event(&mut session, |event| {
                matches!(event, SessionEvent::Ready { resumed: true, .. })
            })
            .await;
        } else {
            event(&mut session, |event| {
                matches!(event, SessionEvent::Failed(_))
            })
            .await;
        }
    }
    assert_eq!(
        fixture
            .reports()
            .iter()
            .filter(|row| row["kind"] == "start")
            .count(),
        2
    );
}

#[tokio::test]
async fn a_first_turn_crash_before_result_starts_fresh_even_after_assistant_output() {
    let fixture = Fixture::new();
    let mut session = Session::start(fixture.options(), fixture.log())
        .await
        .unwrap();
    session
        .handle()
        .send_turn(turn_id(), "assistant-then-crash".into())
        .await
        .unwrap();
    event(&mut session, |event| {
        matches!(
            event,
            SessionEvent::Message(Message::Known(KnownMessage::Assistant { .. }))
        )
    })
    .await;
    event(&mut session, |event| {
        matches!(event, SessionEvent::Ready { resumed: false, .. })
    })
    .await;
    assert!(!session.pause().await.unwrap().has_conversation);
    let starts: Vec<_> = fixture
        .reports()
        .into_iter()
        .filter(|r| r["kind"] == "start")
        .collect();
    assert!(starts[1]["args"]
        .as_array()
        .unwrap()
        .contains(&json!("--session-id")));
}

/// A fresh ID for one sent turn.
fn turn_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

// The CLI also emits results nobody sent a turn for: one for a turn it starts
// itself when background work finishes, and a zero-turn one on resume. Only the
// result naming the sent turn's ID ends it.
#[tokio::test]
async fn only_the_result_naming_the_sent_turn_ends_it() {
    let fixture = Fixture::new();
    let mut session = Session::start(fixture.options(), fixture.log())
        .await
        .unwrap();
    let handle = session.handle();
    let id = turn_id();
    handle
        .send_turn(id.clone(), "unrequested-result".into())
        .await
        .unwrap();
    let SessionEvent::Message(Message::Known(KnownMessage::Result(unrequested))) =
        event(&mut session, |event| {
            matches!(
                event,
                SessionEvent::Message(Message::Known(KnownMessage::Result(_)))
            )
        })
        .await
    else {
        unreachable!()
    };
    assert!(!unrequested.answers(&id));
    event(&mut session,|event|matches!(event,SessionEvent::Message(Message::Raw(value)) if value["type"]=="fake_stream_ready")).await;
    assert_eq!(
        handle.send_turn(turn_id(), "second".into()).await,
        Err("a turn is already running".into()),
        "a result the CLI started by itself must not end the sent turn"
    );
    handle.interrupt().await.unwrap();
    let SessionEvent::Message(Message::Known(KnownMessage::Result(answer))) =
        event(&mut session, |event| {
            matches!(
                event,
                SessionEvent::Message(Message::Known(KnownMessage::Result(_)))
            )
        })
        .await
    else {
        unreachable!()
    };
    assert!(answer.answers(&id));
    handle.send_turn(turn_id(), "second".into()).await.unwrap();
    turn_ended(&mut session).await;
    session.pause().await.unwrap();
    let sent: Vec<_> = fixture
        .reports()
        .into_iter()
        .filter(|report| report["kind"] == "user")
        .map(|report| report["uuid"].clone())
        .collect();
    assert_eq!(sent.len(), 2);
    assert_eq!(
        sent[0],
        json!(id),
        "the CLI receives the turn's ID as its uuid"
    );
}

#[tokio::test]
async fn the_session_reports_the_cli_it_spawned() {
    let fixture = Fixture::new();
    let mut session = Session::start(fixture.options(), fixture.log())
        .await
        .unwrap();
    let SessionEvent::Spawned(cli) = event(&mut session, |event| {
        matches!(event, SessionEvent::Spawned(_))
    })
    .await
    else {
        unreachable!()
    };
    let started = fixture
        .reports()
        .into_iter()
        .find(|report| report["kind"] == "start")
        .unwrap();
    assert_eq!(json!(cli.pid), started["pid"]);
    session.pause().await.unwrap();
}

// A stop is graceful when the CLI exits by itself within the grace, whatever its
// exit code: the CLI exits 1 after an interrupted turn, which mustn't read as a
// forced stop (and so as a shutdown problem).
#[tokio::test]
async fn a_cli_that_exits_by_itself_with_an_error_code_stopped_gracefully() {
    let fixture = Fixture::new();
    let mut options = fixture.options();
    options
        .environment
        .insert("DEVORA_FAKE_EOF_EXIT".into(), "1".into());
    let mut session = Session::start(options, fixture.log()).await.unwrap();
    session
        .handle()
        .send_turn(turn_id(), "first".into())
        .await
        .unwrap();
    turn_ended(&mut session).await;
    assert!(session.pause().await.unwrap().graceful);
}

fn plan_options(fixture: &Fixture, plan: &str) -> SessionOptions {
    let mut options = fixture.options();
    options
        .environment
        .insert("DEVORA_FAKE_PLAN".into(), plan.into());
    options
}

async fn usage_asked(fixture: &Fixture, times: usize) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while fixture
            .reports()
            .iter()
            .filter(|row| row["kind"] == "get_usage_asked")
            .count()
            < times
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("get_usage asked");
}

fn window_labels(event: SessionEvent) -> Vec<String> {
    match event {
        SessionEvent::PlanUsage(plan) => plan
            .windows
            .into_iter()
            .map(|window| window.label)
            .collect(),
        _ => unreachable!(),
    }
}

fn plan_reported(event: &SessionEvent) -> bool {
    matches!(event, SessionEvent::PlanUsage(_))
}

// Where the CLI answers get_usage, the windows are its reply's, by the names the user reads: a turn's rate_limit_event
// doesn't rename them while the next turn runs.
#[tokio::test]
async fn where_the_cli_answers_get_usage_its_reply_alone_names_the_windows() {
    let fixture = Fixture::new();
    let mut session = Session::start(plan_options(&fixture, "max"), fixture.log())
        .await
        .unwrap();
    let handle = session.handle();
    let fable = ["5-hour", "7-day", "Fable, 7-day"];
    handle.send_turn(turn_id(), "first".into()).await.unwrap();
    assert!(window_labels(event(&mut session, plan_reported).await).is_empty());
    assert_eq!(
        window_labels(event(&mut session, plan_reported).await),
        fable
    );
    handle.send_turn(turn_id(), "second".into()).await.unwrap();
    assert_eq!(
        window_labels(event(&mut session, plan_reported).await),
        fable
    );
    assert_eq!(
        window_labels(event(&mut session, plan_reported).await),
        fable
    );
    let asked: Vec<_> = fixture
        .reports()
        .into_iter()
        .filter(|row| row["kind"] == "get_usage_asked")
        .collect();
    assert_eq!(
        asked,
        vec![json!({"kind":"get_usage_asked","skip_behaviors":true}); 2]
    );
    session.pause().await.unwrap();
}

// A CLI that doesn't answer get_usage isn't asked, and its rate_limit_event's windows are all there is.
#[tokio::test]
async fn where_the_cli_doesnt_answer_get_usage_the_rate_limit_event_names_the_windows() {
    let fixture = Fixture::new();
    let mut session = Session::start(plan_options(&fixture, "max-old"), fixture.log())
        .await
        .unwrap();
    session
        .handle()
        .send_turn(turn_id(), "first".into())
        .await
        .unwrap();
    assert_eq!(
        window_labels(event(&mut session, plan_reported).await),
        ["5-hour", "7-day", "7-day, model"]
    );
    turn_ended(&mut session).await;
    session.pause().await.unwrap();
    assert!(!fixture
        .reports()
        .iter()
        .any(|row| row["kind"] == "get_usage_asked"));
}

// The request after a turn holds nothing up: a CLI that never answers it ends its turns, takes the next, and pauses at
// once, and isn't taken for an unresponsive one however long the reply takes.
#[tokio::test]
async fn a_get_usage_that_is_never_answered_holds_nothing_up() {
    let fixture = Fixture::new();
    let mut session = Session::start(plan_options(&fixture, "max-silent"), fixture.log())
        .await
        .unwrap();
    let handle = session.handle();
    handle.send_turn(turn_id(), "first".into()).await.unwrap();
    turn_ended(&mut session).await;
    usage_asked(&fixture, 1).await;
    // Well past a control request's deadline.
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(120)).await;
    tokio::time::resume();
    handle.send_turn(turn_id(), "second".into()).await.unwrap();
    let mut events = vec![];
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let event = session.next_event().await.unwrap();
            let ended = matches!(
                event,
                SessionEvent::Message(Message::Known(KnownMessage::Result(_)))
            );
            events.push(event);
            if ended {
                break;
            }
        }
    })
    .await
    .expect("the second turn ends");
    assert!(
        !events.iter().any(|event| matches!(
            event,
            SessionEvent::Exited { .. } | SessionEvent::Warning(_)
        )),
        "{events:?}"
    );
    usage_asked(&fixture, 2).await;
    let started = std::time::Instant::now();
    let stopped = session.pause().await.unwrap();
    assert!(stopped.graceful);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(
        fixture
            .reports()
            .iter()
            .filter(|row| row["kind"] == "start")
            .count(),
        1
    );
}

// Until its own get_usage answers, it has no windows.
#[tokio::test]
async fn a_cli_restarted_after_a_crash_reports_no_windows_of_the_one_that_ended() {
    let fixture = Fixture::new();
    let mut session = Session::start(plan_options(&fixture, "max"), fixture.log())
        .await
        .unwrap();
    let handle = session.handle();
    handle.send_turn(turn_id(), "first".into()).await.unwrap();
    event(&mut session, plan_reported).await;
    assert_eq!(
        window_labels(event(&mut session, plan_reported).await).len(),
        3
    );
    handle.send_turn(turn_id(), "crash".into()).await.unwrap();
    event(&mut session, |event| {
        matches!(event, SessionEvent::Ready { resumed: true, .. })
    })
    .await;
    handle.send_turn(turn_id(), "second".into()).await.unwrap();
    assert!(window_labels(event(&mut session, plan_reported).await).is_empty());
    session.pause().await.unwrap();
}
