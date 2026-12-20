//! `debi artifact check`, against the stand-in for Claude Code with claude.ai's artifacts connector.

use std::process::{Command, Output};

fn check(connected: bool) -> Output {
    let directory = tempfile::tempdir().unwrap();
    let program = directory.path().join("claude");
    devora_test_programs::write_claude_artifacts(&program);
    let config = directory.path().join("config.json");
    std::fs::write(
        &config,
        serde_json::json!({"claude": {"command": program}}).to_string(),
    )
    .unwrap();
    Command::new(env!("CARGO_BIN_EXE_debi"))
        .args(["artifact", "check"])
        // What the CLI runs with is debi's own environment: the test process's (cargo's) would leak into it.
        .env_clear()
        .env("HOME", directory.path())
        .env("DEVORA_CONFIG_PATH", &config)
        .env("FAKE_CLI_CONNECTED", if connected { "1" } else { "0" })
        .output()
        .unwrap()
}

#[test]
fn the_check_says_whether_claude_code_reads_artifacts() {
    let works = check(true);
    assert!(works.status.success(), "{works:?}");
    let said = String::from_utf8(works.stdout).unwrap();
    assert!(said.ends_with("reads claude.ai artifacts\n"), "{said}");

    let broken = check(false);
    assert_eq!(broken.status.code(), Some(1), "{broken:?}");
    let why = String::from_utf8(broken.stderr).unwrap();
    assert!(why.starts_with("debi artifact: "), "{why}");
}
