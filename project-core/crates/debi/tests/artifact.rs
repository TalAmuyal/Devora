//! `debi artifact check`, against the stand-in for Claude Code with claude.ai's artifacts connector.

use std::process::{Command, Output};

fn check(connected: bool, watching: bool) -> Output {
    check_with(connected, watching, &[])
}

fn check_with(connected: bool, watching: bool, environment: &[(&str, &str)]) -> Output {
    let directory = tempfile::tempdir().unwrap();
    let program = directory.path().join("claude");
    devora_test_programs::write_claude_artifacts(&program);
    let config = directory.path().join("config.json");
    std::fs::write(
        &config,
        serde_json::json!({"claude": {"command": program}, "artifact-watch": {"enabled": watching}}).to_string(),
    )
    .unwrap();
    Command::new(env!("CARGO_BIN_EXE_debi"))
        .args(["artifact", "check"])
        // What the CLI runs with is debi's own environment: the test process's (cargo's) would leak into it.
        .env_clear()
        .env("HOME", directory.path())
        .env("DEVORA_CONFIG_PATH", &config)
        .env("FAKE_CLI_CONNECTED", if connected { "1" } else { "0" })
        .envs(environment.iter().copied())
        .output()
        .unwrap()
}

#[test]
fn the_check_says_whether_claude_code_reads_artifacts_and_when_there_is_nothing_to_check() {
    let works = check(true, true);
    assert!(works.status.success(), "{works:?}");
    let said = String::from_utf8(works.stdout).unwrap();
    assert!(said.ends_with("reads claude.ai artifacts\n"), "{said}");

    let unconnected = check(false, true);
    assert_eq!(unconnected.status.code(), Some(3), "{unconnected:?}");
    let said = String::from_utf8(unconnected.stdout).unwrap();
    assert!(
        said.contains("no connected claude-artifacts connector"),
        "{said}"
    );

    let off = check(true, false);
    assert_eq!(off.status.code(), Some(3), "{off:?}");
    assert_eq!(
        String::from_utf8(off.stdout).unwrap(),
        "The artifact watch is turned off\n"
    );
}

#[test]
fn a_test_run_starts_no_claude_code_for_the_check() {
    let skipped = check_with(true, true, &[("DEVORA_TEST_MODE", "1")]);
    assert_eq!(skipped.status.code(), Some(4), "{skipped:?}");
    assert_eq!(
        String::from_utf8(skipped.stdout).unwrap(),
        "Not checked in a test run\n"
    );
}
