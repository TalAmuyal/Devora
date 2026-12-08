//! `debi agent memory-core`, Devora's SessionStart hook, against a fake app on the IPC route.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::{Command, Output, Stdio};

/// Answers one request: the core's text for the key `right`, a refusal for any other; returns the port, and what it
/// was asked once it has answered.
fn app() -> (u16, std::thread::JoinHandle<serde_json::Value>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let answered = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let (mut length, mut route) = (0, String::new());
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if route.is_empty() {
                route = line.split(' ').nth(1).unwrap().to_owned();
            }
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse().unwrap();
            }
            if line == "\r\n" {
                break;
            }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        let request: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let (status, answer) = if route == "/agent/memory-core" && request["key"] == "right" {
            (
                200,
                serde_json::json!({"text": format!("the core, for {}\n", request["source"].as_str().unwrap())}),
            )
        } else {
            (
                403,
                serde_json::json!({"error": "not a running agent's key"}),
            )
        };
        let answer = answer.to_string();
        write!(
            stream,
            "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
            answer.len()
        )
        .unwrap();
        request
    });
    (port, answered)
}

fn hook(port: Option<u16>, key: &str, input: &str) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_debi"));
    command
        .args(["agent", "memory-core"])
        .env_remove("DEVORA_IPC_PORT")
        .env_remove("DEVORA_AGENT_KEY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(port) = port {
        command
            .env("DEVORA_IPC_PORT", port.to_string())
            .env("DEVORA_AGENT_KEY", key);
    }
    let mut child = command.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn the_hook_prints_what_the_app_answers_for_its_source_and_fails_saying_why_when_it_cant() {
    let (port, asked) = app();
    let printed = hook(
        Some(port),
        "right",
        r#"{"hook_event_name":"SessionStart","source":"compact"}"#,
    );
    assert!(printed.status.success());
    assert_eq!(
        String::from_utf8_lossy(&printed.stdout),
        "the core, for compact\n"
    );
    assert_eq!(
        asked.join().unwrap(),
        serde_json::json!({"key": "right", "source": "compact"})
    );

    let (port, _) = app();
    let refused = hook(Some(port), "wrong", r#"{"source":"startup"}"#);
    assert!(!refused.status.success());
    assert!(refused.stdout.is_empty());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("not a running agent's key"));

    let outside = hook(None, "", "{}");
    assert!(!outside.status.success());
    assert!(String::from_utf8_lossy(&outside.stderr).contains("not in an agent launched by Devora"));
}
