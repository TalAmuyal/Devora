//! For tests only: writes a program a test then runs, without the test process ever holding it open for writing.
//!
//! A test binary runs its tests on threads of one process, and many of them spawn. A spawn forks the whole process,
//! and the child holds a copy of every descriptor the parent had open at that instant until its own exec (the
//! close-on-exec ones included). A program the test process writes itself is open for writing while it does, so a
//! child another thread forks meanwhile keeps it open, and exec'ing the program fails on Linux with "Text file busy"
//! (macOS runs it). A child process writes it here instead, with the content as an argument rather than through a
//! pipe, so the test process holds no descriptor of it at all; no lock is needed, which matters because the spawns
//! that race with it are often inside the code under test, where no lock of the test's can reach.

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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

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

    /// While another thread spawns in a loop, a program written here always runs; one the test process writes itself
    /// doesn't, on Linux. TEMPORARY PROBE for the CI run that confirms the cause: the half that writes it in-process
    /// goes before review.
    #[test]
    fn written_programs_run_while_another_thread_spawns() {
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
        let busy = |write: &dyn Fn(&Path, &str)| {
            (0..300)
                .filter(|n| {
                    let program = directory
                        .path()
                        .join(format!("p{n}-{}", write as *const _ as *const () as usize));
                    write(&program, "#!/bin/sh\nexit 0\n");
                    match Command::new(&program).status() {
                        Ok(status) => {
                            assert!(status.success());
                            false
                        }
                        Err(error) => {
                            assert_eq!(error.raw_os_error(), Some(26), "{error}");
                            true
                        }
                    }
                })
                .count()
        };
        let in_process = busy(&|path, contents| {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(path, contents).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        });
        let through_a_child = busy(&|path, contents| write_program(path, contents));
        spawning.store(false, Ordering::Relaxed);
        spawner.join().unwrap();
        assert_eq!(through_a_child, 0, "written through a child");
        if cfg!(target_os = "linux") {
            assert!(
                in_process > 0,
                "PROBE: written in-process, none of 300 runs was refused, so the cause isn't confirmed"
            );
        }
        eprintln!("PROBE: Text file busy, in-process {in_process} of 300, through a child {through_a_child} of 300");
    }
}
