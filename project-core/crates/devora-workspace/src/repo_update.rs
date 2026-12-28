//! Checkout-latest for eligible parent clones. Only a fetch can be interrupted.
use crate::repo_lock::RepoLock;
use devora_platform::child::{ChildRun, How, Stream, Timeout};
use devora_platform::clock::ContinuousClock;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub const FETCH_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Updated(String),
    /// Its checkout isn't one to move, for this reason, so it was only fetched.
    Fetched(String),
    Skipped(String),
}

/// Why a clone's checkout is left alone.
enum Held {
    /// Something is under way in the repo, which a fetch could disturb.
    Repo(String),
    /// The checkout is the user's own: a branch, or changes.
    Checkout(String),
}

pub(crate) fn git_output(repo: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .stdin(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim_end_matches(['\r', '\n'])
        .to_owned())
}

fn git_path(repo: &Path, name: &str) -> Result<PathBuf, String> {
    Ok(PathBuf::from(git_output(
        repo,
        &["rev-parse", "--path-format=absolute", "--git-path", name],
    )?))
}

fn leftover_lock(common: &Path) -> Result<Option<PathBuf>, String> {
    let mut pending = vec![common.to_owned()];
    while let Some(dir) = pending.pop() {
        if !dir.exists() {
            continue;
        }
        for entry in fs::read_dir(&dir).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();
            if path == common.join("devora-repo.lock") {
                continue;
            }
            if path.extension().is_some_and(|ext| ext == "lock") {
                return Ok(Some(path));
            }
            if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
                if path == common.join("objects") {
                    pending.extend([path.join("info"), path.join("pack")]);
                } else {
                    pending.push(path);
                }
            }
        }
    }
    Ok(None)
}

fn held(repo: &Path) -> Result<Option<Held>, String> {
    let common = git_output(
        repo,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    if let Some(path) = leftover_lock(Path::new(&common))? {
        return Ok(Some(Held::Repo(format!(
            "Git lock exists at {}",
            path.display()
        ))));
    }
    for marker in [
        "MERGE_HEAD",
        "rebase-merge",
        "rebase-apply",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "BISECT_LOG",
        "sequencer",
    ] {
        if git_path(repo, marker)?.exists() {
            return Ok(Some(Held::Repo(format!("{marker} in progress"))));
        }
    }
    let head = git_output(repo, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    if head != "HEAD" {
        return Ok(Some(Held::Checkout("attached HEAD".into())));
    }
    if !git_output(repo, &["status", "--porcelain=v1", "--untracked-files=all"])?.is_empty() {
        return Ok(Some(Held::Checkout("dirty worktree or index".into())));
    }
    Ok(None)
}

/// Resolves the same origin/HEAD, main, master fallback as Debi Go's gcl.
pub(crate) fn default_branch(repo: &Path) -> Result<String, String> {
    if let Ok(branch) = git_output(
        repo,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
    ) {
        return Ok(branch);
    }
    for name in ["main", "master"] {
        if git_output(
            repo,
            &["rev-parse", "--verify", &format!("refs/heads/{name}")],
        )
        .is_ok()
        {
            return Ok(format!("origin/{name}"));
        }
    }
    Err("origin/HEAD is unset and neither main nor master exists".into())
}

fn fetch(repo: &Path, stop: &AtomicBool, timeout: Duration) -> Result<(), String> {
    let mut command = crate::git::command(repo);
    command.args(["fetch", "origin"]);
    // The fetch owns its process group, which a stop or the timeout kills. Checkout never uses this path.
    let run = ChildRun::spawn(&mut command, Stream::Ignored, Stream::Collected)
        .map_err(|e| e.to_string())?;
    let ended = run
        .wait(
            stop,
            Some(Timeout {
                after: timeout,
                clock: &ContinuousClock,
            }),
        )
        .map_err(|e| format!("fetch failed: {e}"))?;
    let error = match ended.how {
        How::Exited(status) if status.success() => return Ok(()),
        How::Exited(status) => format!("git fetch exited {status}"),
        How::Stopped => "fetch cancelled on shutdown".into(),
        How::TimedOut => format!("fetch timed out after {} seconds", timeout.as_secs()),
    };
    Err(format!("{error}: {}", ended.stderr.trim()))
}

/// Hold the cooperative lock through fetch and checkout. A running checkout is
/// always reaped to completion, even after shutdown is requested.
/// With `always_fetch`, a clone whose checkout is the user's own is fetched all the same.
pub fn update(repo: &Path, always_fetch: bool, stop: &AtomicBool) -> Result<Outcome, String> {
    let Some(_guard) = RepoLock::acquire(repo, || stop.load(Ordering::Acquire), || {})? else {
        return Ok(Outcome::Skipped("shutting down".into()));
    };
    match held(repo)? {
        Some(Held::Checkout(_)) if always_fetch => {}
        Some(Held::Repo(reason) | Held::Checkout(reason)) => return Ok(Outcome::Skipped(reason)),
        None => {}
    }
    fetch(repo, stop, FETCH_TIMEOUT)?;
    if stop.load(Ordering::Acquire) {
        return Ok(Outcome::Skipped("shutting down".into()));
    }
    if let Some(Held::Repo(reason) | Held::Checkout(reason)) = held(repo)? {
        return Ok(Outcome::Fetched(reason));
    }
    let target = default_branch(repo)?;
    git_output(repo, &["checkout", "--detach", &target])?;
    Ok(Outcome::Updated(target))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::Arc;

    struct Fixture {
        _root: tempfile::TempDir,
        source: PathBuf,
        repo: PathBuf,
    }

    impl Fixture {
        fn new(branch: &str) -> Self {
            let root = tempfile::tempdir().unwrap();
            let source = root.path().join("source");
            fs::create_dir(&source).unwrap();
            git_output(&source, &["init", "-b", branch]).unwrap();
            git_output(
                &source,
                &[
                    "-c",
                    "user.name=test",
                    "-c",
                    "user.email=test@example.com",
                    "commit",
                    "--allow-empty",
                    "-m",
                    "initial",
                ],
            )
            .unwrap();
            let origin = root.path().join("origin.git");
            git_output(
                root.path(),
                &[
                    "clone",
                    "--bare",
                    source.to_str().unwrap(),
                    origin.to_str().unwrap(),
                ],
            )
            .unwrap();
            git_output(
                &source,
                &["remote", "add", "origin", origin.to_str().unwrap()],
            )
            .unwrap();
            let repo = root.path().join("clone");
            git_output(
                root.path(),
                &["clone", origin.to_str().unwrap(), repo.to_str().unwrap()],
            )
            .unwrap();
            git_output(&repo, &["checkout", "--detach"]).unwrap();
            Self {
                _root: root,
                source,
                repo,
            }
        }
        fn advance(&self) -> String {
            fs::write(self.source.join("latest.txt"), "latest").unwrap();
            git_output(&self.source, &["add", "."]).unwrap();
            git_output(
                &self.source,
                &[
                    "-c",
                    "user.name=test",
                    "-c",
                    "user.email=test@example.com",
                    "commit",
                    "-m",
                    "advance",
                ],
            )
            .unwrap();
            git_output(&self.source, &["push", "origin", "HEAD"]).unwrap();
            git_output(&self.source, &["rev-parse", "HEAD"]).unwrap()
        }
    }

    #[test]
    fn updates_detached_clones_and_preserves_dirty_attached_and_locked_repos() {
        let f = Fixture::new("main");
        let latest = f.advance();
        let stop = AtomicBool::new(false);
        fs::write(f.repo.join("untracked"), "keep").unwrap();
        assert!(matches!(
            update(&f.repo, false, &stop).unwrap(),
            Outcome::Skipped(_)
        ));
        fs::remove_file(f.repo.join("untracked")).unwrap();
        git_output(&f.repo, &["checkout", "main"]).unwrap();
        assert!(matches!(
            update(&f.repo, false, &stop).unwrap(),
            Outcome::Skipped(_)
        ));
        git_output(&f.repo, &["checkout", "--detach"]).unwrap();
        for marker in [
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "BISECT_LOG",
            "index.lock",
            "refs/heads/stale.lock",
        ] {
            let path = git_path(&f.repo, marker).unwrap();
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, "keep").unwrap();
            assert!(
                matches!(update(&f.repo, false, &stop).unwrap(), Outcome::Skipped(_)),
                "{marker}"
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), "keep");
            fs::remove_file(path).unwrap();
        }
        for marker in ["rebase-merge", "rebase-apply", "sequencer"] {
            let path = git_path(&f.repo, marker).unwrap();
            fs::create_dir(&path).unwrap();
            assert!(
                matches!(update(&f.repo, false, &stop).unwrap(), Outcome::Skipped(_)),
                "{marker}"
            );
            fs::remove_dir(path).unwrap();
        }
        assert_eq!(
            update(&f.repo, false, &stop).unwrap(),
            Outcome::Updated("origin/main".into())
        );
        assert_eq!(git_output(&f.repo, &["rev-parse", "HEAD"]).unwrap(), latest);
        assert!(git_output(&f.repo, &["status", "--porcelain"])
            .unwrap()
            .is_empty());
    }

    #[test]
    fn a_clone_always_fetched_keeps_the_users_checkout_but_not_through_something_under_way() {
        let f = Fixture::new("main");
        let stop = AtomicBool::new(false);
        let at = |name: &str| git_output(&f.repo, &["rev-parse", name]).unwrap();
        let before = at("HEAD");
        let latest = f.advance();
        git_output(&f.repo, &["checkout", "main"]).unwrap();
        fs::write(f.repo.join("untracked"), "keep").unwrap();

        let marker = git_path(&f.repo, "MERGE_HEAD").unwrap();
        fs::write(&marker, "keep").unwrap();
        assert!(matches!(
            update(&f.repo, true, &stop).unwrap(),
            Outcome::Skipped(_)
        ));
        assert_eq!(at("origin/main"), before);
        fs::remove_file(marker).unwrap();

        assert_eq!(
            update(&f.repo, true, &stop).unwrap(),
            Outcome::Fetched("attached HEAD".into())
        );
        assert_eq!(at("origin/main"), latest);
        assert_eq!(at("HEAD"), before);
        assert!(f.repo.join("untracked").exists());
    }

    #[test]
    fn default_branch_fallback_and_fetch_failures() {
        let f = Fixture::new("master");
        f.advance();
        git_output(
            &f.repo,
            &["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"],
        )
        .unwrap();
        assert_eq!(
            update(&f.repo, false, &AtomicBool::new(false)).unwrap(),
            Outcome::Updated("origin/master".into())
        );
        git_output(
            &f.repo,
            &["remote", "set-url", "origin", "/missing/devora-test-origin"],
        )
        .unwrap();
        assert!(update(&f.repo, false, &AtomicBool::new(false))
            .unwrap_err()
            .contains("fetch"));
    }

    fn fifo(path: &Path) {
        let name = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    }

    #[test]
    fn shutdown_during_checkout_finishes_it_and_leaves_the_clone_clean() {
        let f = Fixture::new("main");
        let latest = f.advance();
        let ready = f._root.path().join("ready");
        let release = f._root.path().join("release");
        fifo(&ready);
        fifo(&release);
        let hook = f.repo.join(".git/hooks/post-checkout");
        devora_test_programs::write_program(
            &hook,
            &format!(
                "#!/bin/sh\nprintf ready > '{}'\nread release < '{}'\n",
                ready.display(),
                release.display()
            ),
        );
        let stop = Arc::new(AtomicBool::new(false));
        std::thread::scope(|scope| {
            let updater = scope.spawn(|| update(&f.repo, false, &stop));
            let mut signal = String::new();
            fs::File::open(ready)
                .unwrap()
                .read_to_string(&mut signal)
                .unwrap();
            assert_eq!(signal, "ready");
            stop.store(true, Ordering::Release);
            fs::File::create(release)
                .unwrap()
                .write_all(b"finish\n")
                .unwrap();
            assert!(matches!(
                updater.join().unwrap().unwrap(),
                Outcome::Updated(_)
            ));
        });
        assert_eq!(git_output(&f.repo, &["rev-parse", "HEAD"]).unwrap(), latest);
        assert!(git_output(&f.repo, &["status", "--porcelain"])
            .unwrap()
            .is_empty());
        assert!(!f.repo.join(".git/index.lock").exists());
    }
    #[test]
    fn linked_worktrees_share_the_cooperative_lock() {
        use fs2::FileExt;
        let f = Fixture::new("main");
        let linked = f._root.path().join("linked");
        git_output(
            &f.repo,
            &[
                "worktree",
                "add",
                "--detach",
                linked.to_str().unwrap(),
                "HEAD",
            ],
        )
        .unwrap();
        let guard = RepoLock::acquire(&f.repo, || false, || {})
            .unwrap()
            .unwrap();
        let common = git_output(
            &linked,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
        .unwrap();
        let contender = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(Path::new(&common).join("devora-repo.lock"))
            .unwrap();
        assert_eq!(
            contender.try_lock_exclusive().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        assert!(RepoLock::acquire(&linked, || true, || {})
            .unwrap()
            .is_none());
        drop(guard);
        assert!(RepoLock::acquire(&linked, || false, || {})
            .unwrap()
            .is_some());
    }

    #[test]
    fn fetch_timeout_and_shutdown_are_bounded() {
        let f = Fixture::new("main");
        let ready = f._root.path().join("fetch-ready");
        let release = f._root.path().join("fetch-release");
        fifo(&ready);
        fifo(&release);
        let script = f._root.path().join("upload-pack");
        devora_test_programs::write_program(
            &script,
            &format!(
                "#!/bin/sh\nprintf ready > '{}'\nread release < '{}'\n",
                ready.display(),
                release.display()
            ),
        );
        git_output(
            &f.repo,
            &[
                "config",
                "remote.origin.uploadpack",
                script.to_str().unwrap(),
            ],
        )
        .unwrap();
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let fetching = scope.spawn(|| fetch(&f.repo, &stop, FETCH_TIMEOUT));
            let mut signal = String::new();
            fs::File::open(&ready)
                .unwrap()
                .read_to_string(&mut signal)
                .unwrap();
            stop.store(true, Ordering::Release);
            assert!(fetching
                .join()
                .unwrap()
                .unwrap_err()
                .contains("cancelled on shutdown"));
        });
        stop.store(false, Ordering::Release);
        // Cancellation can retain Git locks, so timeout gets an independent clone.
        let timeout_fixture = Fixture::new("main");
        git_output(
            &timeout_fixture.repo,
            &[
                "config",
                "remote.origin.uploadpack",
                script.to_str().unwrap(),
            ],
        )
        .unwrap();
        assert!(fetch(&timeout_fixture.repo, &stop, Duration::ZERO)
            .unwrap_err()
            .contains("timed out after 0 seconds"));
    }
}
