//! For tests only: writes or copies a program a test then runs, without the test process ever holding it open for
//! writing.
//!
//! A test binary runs its tests on threads of one process, and many of them spawn. A spawn forks the whole process,
//! and the child holds a copy of every descriptor the parent had open at that instant until its own exec (the
//! close-on-exec ones included). A program the test process writes itself is open for writing while it does, so a
//! child another thread forks meanwhile keeps it open, and exec'ing the program fails on Linux with "Text file busy"
//! (macOS runs it). A child process writes or copies it here instead, with the content as an argument rather than
//! through a pipe, so the test process holds no descriptor of it at all; no lock is needed, which matters because the
//! spawns that race with it are often inside the code under test, where no lock of the test's can reach.

use std::path::Path;
use std::process::Command;

/// Writes `contents` to `path` as an executable (mode 755), through a child process.
pub fn write_program(path: &Path, contents: &str) {
    let written = Command::new("/bin/sh")
        .args(["-c", r#"printf %s "$1" > "$0" && chmod 755 "$0""#])
        .arg(path)
        .arg(contents)
        .status()
        .expect("/bin/sh writes the program");
    assert!(written.success(), "couldn't write {}", path.display());
}

/// Copies the program at `source` (a binary as well as a script) to `destination` as an executable (mode 755),
/// through a child process.
pub fn copy_program(source: &Path, destination: &Path) {
    let copied = Command::new("/bin/sh")
        .args(["-c", r#"cp "$0" "$1" && chmod 755 "$1""#])
        .arg(source)
        .arg(destination)
        .status()
        .expect("/bin/sh copies the program");
    assert!(
        copied.success(),
        "couldn't copy {} to {}",
        source.display(),
        destination.display()
    );
}

/// Writes the Python `source` (without a shebang) to `path` as an executable run by this machine's `python3`, named
/// by its absolute path, since the code under test may run it with `PATH` cleared.
pub fn write_python_program(path: &Path, source: &str) {
    let asked = Command::new("python3")
        .args(["-c", "import sys; print(sys.executable)"])
        .output()
        .expect("Python 3 is required for the tests' Python programs");
    assert!(asked.status.success());
    let python = String::from_utf8(asked.stdout).unwrap();
    write_program(path, &format!("#!{}\n{source}", python.trim()));
}

/// Writes to `path` a stand-in for Claude Code with claude.ai's artifacts connector (`devora-artifacts`' runs): it does
/// what the real one does with Devora's fake model, asking the model, asking permission for each tool call on stdin,
/// and printing the connector's results as stream-json. Its behavior comes from its environment:
/// - `FAKE_CLI_CONNECTED`: "1" for a connected connector.
/// - `FAKE_CLI_DENY_SLUG`: a slug it asks about once more first, with another input, to see that ask refused.
/// - `FAKE_CLI_RESULTS`: a JSON file, read at each run, of each call's result text by "<tool> <input as sorted JSON>";
///   a call it doesn't list gets "<tool> of <input>". A call on a slug that starts with "missing" is refused.
/// - `FAKE_CLI_DIES`: "before answering" makes it exit before asking the model; "before posting" or "after posting"
///   makes it exit at a reply's call without its result, having added the reply to its thread in `FAKE_CLI_RESULTS`
///   for the latter, as a connector that posted it would.
///
/// `FAKE_CLI_CONNECTED` and `FAKE_CLI_DIES` in the results file override the environment's, for a CLI whose
/// environment a test can't change.
///
/// It fails when the connector's switches aren't set, or when the test process's environment leaked into it (cargo's
/// `CARGO_MANIFEST_DIR`).
pub fn write_claude_artifacts(path: &Path) {
    write_python_program(path, include_str!("claude_artifacts.py"));
}

/// The entries of a report the fake Claude Code writes (`DEVORA_FAKE_REPORT`: a JSON object per line), in order.
///
/// An entry still being written is left out: on Linux a reader sees an append page by page, so the last line can be cut
/// at any page boundary until its newline is there.
pub fn fake_cli_report(path: &Path) -> Vec<serde_json::Value> {
    let report = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    report
        .split_inclusive(|byte| *byte == b'\n')
        .filter(|line| line.ends_with(b"\n"))
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_still_being_written_is_left_out_of_the_report() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("report.jsonl");
        // Cut inside a character, as a page boundary may.
        let mut written = "{\"kind\": \"start\"}\n{\"kind\": \"é".as_bytes().to_vec();
        written.pop();
        std::fs::write(&path, &written).unwrap();
        assert_eq!(
            fake_cli_report(&path),
            [serde_json::json!({"kind": "start"})]
        );
    }

    #[test]
    fn a_program_is_written_as_given_and_runs() {
        let directory = tempfile::tempdir().unwrap();
        let program = directory.path().join("it's a program");
        let contents = "#!/bin/sh\nprintf '%s\\n' \"ran with $1\" '$HOME stays literal' \"it's\"\n";
        write_program(&program, contents);
        assert_eq!(std::fs::read_to_string(&program).unwrap(), contents);
        let ran = Command::new(&program).arg("x").output().unwrap();
        assert_eq!(
            String::from_utf8_lossy(&ran.stdout),
            "ran with x\n$HOME stays literal\nit's\n"
        );
    }

    #[test]
    fn a_program_is_copied_as_it_is_and_runs() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source");
        std::fs::write(&source, "#!/bin/sh\necho copied\n").unwrap();
        let copy = directory.path().join("it's a copy");
        copy_program(&source, &copy);
        assert_eq!(
            std::fs::read(&copy).unwrap(),
            std::fs::read(&source).unwrap()
        );
        let ran = Command::new(&copy).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&ran.stdout), "copied\n");
    }

    #[test]
    fn a_python_program_runs_by_pythons_absolute_path() {
        let directory = tempfile::tempdir().unwrap();
        let program = directory.path().join("python-program");
        write_python_program(&program, "import sys\nprint('ran', sys.argv[1])\n");
        let ran = Command::new(&program)
            .arg("x")
            .env_clear()
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&ran.stdout), "ran x\n");
    }

    /// The race the helper exists for: while another thread forks and execs in a loop, a program it writes still runs.
    /// Linux only, where writing it in the test process itself is refused now and then with "Text file busy"; macOS runs
    /// it either way, and spawns too slowly there for the loop to be worth its time.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_written_program_runs_while_another_thread_spawns() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        let directory = tempfile::tempdir().unwrap();
        let spawning = Arc::new(AtomicBool::new(true));
        let spawner = {
            let spawning = spawning.clone();
            std::thread::spawn(move || {
                use std::os::unix::process::CommandExt;
                while spawning.load(Ordering::Relaxed) {
                    // A process group makes the standard library fork and exec, as the session's spawns do.
                    let _ = Command::new("/bin/true").process_group(0).status();
                }
            })
        };
        for n in 0..300 {
            let program = directory.path().join(format!("program-{n}"));
            write_program(&program, "#!/bin/sh\nexit 0\n");
            let ran = Command::new(&program).status();
            assert!(
                matches!(&ran, Ok(status) if status.success()),
                "run {n}: {ran:?}"
            );
        }
        spawning.store(false, Ordering::Relaxed);
        spawner.join().unwrap();
    }
}
