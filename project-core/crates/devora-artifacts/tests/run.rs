//! A whole run against the stand-in CLI.

mod common;

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use devora_artifacts::{run, Call, ConnectorError, Outcome};

const BUDGET: Duration = Duration::from_secs(60);

#[test]
fn the_planned_calls_come_back_with_the_connector_results_in_order() {
    let directory = tempfile::tempdir().unwrap();
    let outcomes = run(
        &common::stand_in(directory.path(), true, "a", None),
        vec![
            Call::read_threads("a"),
            Call::read_thread("a", "t1"),
            Call::read_document("missing"),
        ],
        BUDGET,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(
        outcomes,
        vec![
            Outcome::Answered(r#"read_all_comments of {"slug": "a"}"#.into()),
            Outcome::Answered(r#"read_all_comments of {"slug": "a", "thread": "t1"}"#.into()),
            Outcome::Refused(r#"read_artifact of {"slug": "missing"}"#.into()),
        ]
    );
}

#[test]
fn a_cli_without_the_connector_is_told_apart() {
    let directory = tempfile::tempdir().unwrap();
    let error = run(
        &common::stand_in(directory.path(), false, "", None),
        vec![Call::read_threads("a")],
        BUDGET,
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert_eq!(error, ConnectorError::NotConnected);
}
