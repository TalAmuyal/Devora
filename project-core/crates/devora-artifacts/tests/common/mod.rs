//! The stand-in for Claude Code (`devora_test_programs::write_claude_artifacts`) as a run's CLI.

use std::collections::BTreeMap;
use std::path::Path;

use devora_artifacts::Cli;

/// The stand-in, written to `directory`, as a run's CLI: its connector connected or not, `deny_slug` asked about once
/// more with another input, and the connector's answers in `results`.
pub fn stand_in(directory: &Path, connected: bool, deny_slug: &str, results: Option<&Path>) -> Cli {
    let program = directory.join("claude");
    devora_test_programs::write_claude_artifacts(&program);
    assert!(
        std::env::var_os("CARGO_MANIFEST_DIR").is_some(),
        "the stand-in tells a leaked environment by a variable cargo sets for the tests"
    );
    let mut environment = BTreeMap::from([
        (
            "FAKE_CLI_CONNECTED".to_owned(),
            if connected { "1" } else { "0" }.to_owned(),
        ),
        ("FAKE_CLI_DENY_SLUG".to_owned(), deny_slug.to_owned()),
    ]);
    if let Some(results) = results {
        environment.insert("FAKE_CLI_RESULTS".to_owned(), results.display().to_string());
    }
    Cli {
        program,
        environment,
    }
}
