//! A cooperative, cross-process lock for mutations of one Git common directory.
use devora_platform::lock::FileLock;
use std::fs::OpenOptions;
use std::path::Path;
use std::thread;
use std::time::Duration;

/// Held until dropped.
pub struct RepoLock {
    _held: FileLock,
}

impl RepoLock {
    pub fn acquire(
        repo: &Path,
        cancelled: impl Fn() -> bool,
        mut on_wait: impl FnMut(),
    ) -> Result<Option<Self>, String> {
        let common = crate::repo_update::git_output(
            repo,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?;
        let path = Path::new(&common).join("devora-repo.lock");
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let mut announced = false;
        loop {
            if cancelled() {
                return Ok(None);
            }
            let attempt = file.try_clone().and_then(FileLock::try_exclusive);
            match attempt {
                Ok(lock) => return Ok(Some(Self { _held: lock })),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if !announced {
                        on_wait();
                        announced = true;
                    }
                    thread::sleep(Duration::from_millis(50))
                }
                Err(error) => return Err(format!("locking {}: {error}", path.display())),
            }
        }
    }
}
