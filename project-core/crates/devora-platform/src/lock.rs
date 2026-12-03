//! An exclusive lock on a file, the one the core takes on a lock file (a space's, the agent spaces' catalogue, a
//! repository's, workspace creation's), held for as long as its `FileLock` lives.

use fs2::FileExt;
use std::fs::File;
use std::io;

/// Held from taking it until it is dropped, which unlocks it explicitly: a lock released only by closing the file
/// would stay with a child that inherited the descriptor between its fork and its exec (Rust opens files
/// close-on-exec, which takes effect only at the exec), for as long as that child takes to get there.
pub struct FileLock(File);

impl FileLock {
    /// Waits for the lock.
    pub fn exclusive(file: File) -> io::Result<Self> {
        file.lock_exclusive()?;
        Ok(Self(file))
    }

    /// Takes the lock if it is free; `WouldBlock` when another holder has it.
    pub fn try_exclusive(file: File) -> io::Result<Self> {
        file.try_lock_exclusive()?;
        Ok(Self(file))
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;
    use std::path::Path;

    fn open(path: &Path) -> File {
        OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)
            .unwrap()
    }

    #[test]
    fn the_lock_is_free_once_dropped_even_while_a_copy_of_its_descriptor_lives() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".lock");
        let file = open(&path);
        // What a child spawned meanwhile would hold until its exec.
        let inherited = file.try_clone().unwrap();
        let lock = FileLock::try_exclusive(file).unwrap();
        assert_eq!(
            FileLock::try_exclusive(open(&path)).err().map(|e| e.kind()),
            Some(io::ErrorKind::WouldBlock),
            "held while its lock lives"
        );
        drop(lock);
        assert!(
            FileLock::try_exclusive(open(&path)).is_ok(),
            "free once dropped, with the copy still open"
        );
        drop(inherited);
    }
}
