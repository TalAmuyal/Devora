//! Watching one file for changes, through the OS's file events (FSEvents on macOS, inotify on Linux, by `notify`).
//!
//! The file's directory is watched, not the file: an editor saves by writing a new file and renaming it over the old
//! one, which a watch on the old file's inode would miss, and the watch also sees a file deleted and made again.

use notify::{RecursiveMode, Watcher};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

/// What became of the watched file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileChange {
    /// Its content may differ from what was read: read it again.
    Changed,
    /// It no longer exists (deleted, or renamed away); a `Changed` follows if it comes back.
    Gone,
}

/// Watches a file from `start` until dropped.
pub struct FileWatch {
    _watcher: notify::RecommendedWatcher,
}

/// What the file was at the last report: its size and modification time, or nothing when it didn't exist.
type Seen = Option<(u64, Option<SystemTime>)>;

impl FileWatch {
    /// Calls `on_change` (on the watcher's own thread) each time the file at `file` changes or goes, once per change:
    /// the OS may report one save as several events, and those that leave the file's size and time as they were
    /// aren't reported.
    pub fn start(file: &Path, on_change: impl Fn(FileChange) + Send + 'static) -> io::Result<Self> {
        let name = file
            .file_name()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a file's path"))?
            .to_owned();
        let directory = file
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .to_path_buf();
        let target: PathBuf = directory.join(&name);
        let last_seen = Mutex::new(seen(&target));
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                // An error, or an event that may have dropped others (a rescan), is a reason to look: the file may have
                // changed unseen.
                let about_it = match &event {
                    Ok(event) => {
                        event.need_rescan()
                            || event
                                .paths
                                .iter()
                                .any(|path| path.file_name() == Some(&name))
                    }
                    Err(_) => true,
                };
                if !about_it {
                    return;
                }
                let now = seen(&target);
                let mut last = seen_lock(&last_seen);
                if *last == now {
                    return;
                }
                *last = now;
                drop(last);
                on_change(if now.is_some() {
                    FileChange::Changed
                } else {
                    FileChange::Gone
                });
            })
            .map_err(to_io)?;
        watcher
            .watch(&directory, RecursiveMode::NonRecursive)
            .map_err(to_io)?;
        Ok(Self { _watcher: watcher })
    }
}

fn seen(file: &Path) -> Seen {
    std::fs::metadata(file)
        .ok()
        .map(|meta| (meta.len(), meta.modified().ok()))
}

fn seen_lock(seen: &Mutex<Seen>) -> std::sync::MutexGuard<'_, Seen> {
    seen.lock().unwrap_or_else(|e| e.into_inner())
}

fn to_io(error: notify::Error) -> io::Error {
    io::Error::other(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    /// A minute: a change is late on a busy machine rather than lost (project-core/CLAUDE.md).
    const BUDGET: Duration = Duration::from_secs(60);

    fn watching(file: &Path) -> (FileWatch, mpsc::Receiver<FileChange>) {
        let (sender, changes) = mpsc::channel();
        let watch = FileWatch::start(file, move |change| {
            let _ = sender.send(change);
        })
        .unwrap();
        (watch, changes)
    }

    /// Waits for `expected`, past any other report (the OS may report the file's making before the test's change).
    fn expect(changes: &mpsc::Receiver<FileChange>, expected: FileChange) {
        let deadline = std::time::Instant::now() + BUDGET;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match changes.recv_timeout(left) {
                Ok(change) if change == expected => return,
                Ok(_) => continue,
                Err(_) => panic!("no {expected:?} within {BUDGET:?}"),
            }
        }
    }

    #[test]
    fn a_write_in_place_a_save_by_rename_and_a_deletion_are_each_reported() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("notes.md");
        std::fs::write(&file, "one").unwrap();
        let (_watch, changes) = watching(&file);

        std::fs::write(&file, "two, longer").unwrap();
        expect(&changes, FileChange::Changed);

        // As an editor saves: a new file, renamed over the old one.
        let saved = directory.path().join(".notes.md.swp");
        std::fs::write(&saved, "three, longer still").unwrap();
        std::fs::rename(&saved, &file).unwrap();
        expect(&changes, FileChange::Changed);

        std::fs::remove_file(&file).unwrap();
        expect(&changes, FileChange::Gone);

        std::fs::write(&file, "back").unwrap();
        expect(&changes, FileChange::Changed);
    }

    #[test]
    fn another_files_change_in_the_directory_isnt_reported() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("watched.txt");
        std::fs::write(&file, "one").unwrap();
        let (_watch, changes) = watching(&file);
        std::fs::write(directory.path().join("other.txt"), "x").unwrap();
        // The watched file's change, made after the other's, is the first report: the other's made none before it.
        std::fs::write(&file, "two, longer").unwrap();
        assert_eq!(changes.recv_timeout(BUDGET), Ok(FileChange::Changed));
    }
}
