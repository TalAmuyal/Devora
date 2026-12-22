//! A file a Little Dev window shows: its text, read whole, and its changes, pulled in batches as a UI pulls any
//! stream (ADR-010).

use devora_platform::watch::{FileChange, FileWatch};
use devora_state::{feed, Subscription};
use std::io::Read as _;
use std::path::Path;
use std::sync::Mutex;

/// The largest file shown: a larger one is said to be too large rather than read.
pub const MOST_BYTES: u64 = 10 * 1024 * 1024;

/// What reading a shown file found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Read {
    Text(String),
    /// Larger than [`MOST_BYTES`]; its size.
    TooLarge(u64),
    /// Not UTF-8 text (a binary file, or another encoding).
    NotText,
    /// It doesn't exist.
    Gone,
    /// It can't be read, and why.
    Unreadable(String),
}

/// Only a regular file is read (a path query can name `/dev/zero`, whose size is 0 and whose read never ends, or a FIFO,
/// whose opening blocks), and never past [`MOST_BYTES`], should it grow after its size was looked at.
pub fn read(path: &Path) -> Read {
    let size = match std::fs::metadata(path) {
        Ok(meta) if meta.is_dir() => return Read::Unreadable("it's a folder".to_owned()),
        Ok(meta) if !meta.is_file() => {
            return Read::Unreadable("it isn't a regular file".to_owned())
        }
        Ok(meta) => meta.len(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Read::Gone,
        Err(error) => return Read::Unreadable(error.to_string()),
    };
    if size > MOST_BYTES {
        return Read::TooLarge(size);
    }
    let mut bytes = Vec::new();
    let read = std::fs::File::open(path)
        .and_then(|file| file.take(MOST_BYTES + 1).read_to_end(&mut bytes));
    match read {
        Ok(_) if bytes.len() as u64 > MOST_BYTES => Read::TooLarge(bytes.len() as u64),
        Ok(_) => String::from_utf8(bytes).map_or(Read::NotText, Read::Text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Read::Gone,
        Err(error) => Read::Unreadable(error.to_string()),
    }
}

/// A shown file's changes, from `watch` until closed: closing stops the watch, as dropping it does.
pub struct Watched {
    changes: Subscription<FileChange>,
    watch: Mutex<Option<FileWatch>>,
}

impl Watched {
    /// Waits for at least one change, then takes up to `max`; an empty batch once closed.
    pub async fn next_batch(&self, max: u32) -> Vec<FileChange> {
        self.changes.next_batch(max).await
    }

    pub fn close(&self) {
        self.watch.lock().unwrap_or_else(|e| e.into_inner()).take();
        self.changes.close();
    }
}

pub fn watch(path: &Path) -> Result<Watched, String> {
    let (changes_feed, changes) = feed();
    let watch = FileWatch::start(path, move |change| {
        changes_feed.push(&[change]);
    })
    .map_err(|e| format!("couldn't watch {}: {e}", path.display()))?;
    Ok(Watched {
        changes,
        watch: Mutex::new(Some(watch)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_file_reads_as_text_too_large_not_text_or_gone() {
        let dir = tempfile::tempdir().unwrap();
        let text = dir.path().join("a.md");
        std::fs::write(&text, "# Hi\n").unwrap();
        assert_eq!(read(&text), Read::Text("# Hi\n".to_owned()));
        let binary = dir.path().join("b.bin");
        std::fs::write(&binary, [0xff, 0xfe, 0x00]).unwrap();
        assert_eq!(read(&binary), Read::NotText);
        let large = dir.path().join("large.txt");
        std::fs::File::create(&large)
            .unwrap()
            .set_len(MOST_BYTES + 1)
            .unwrap();
        assert_eq!(read(&large), Read::TooLarge(MOST_BYTES + 1));
        assert_eq!(read(&dir.path().join("none")), Read::Gone);
        assert!(matches!(read(dir.path()), Read::Unreadable(_)));
    }

    /// A device or a FIFO, which a path query can name, is refused without opening it: `/dev/zero` would be read until
    /// memory ran out, and a FIFO's opening would block until a writer came.
    #[test]
    fn what_isnt_a_regular_file_is_refused_unread() {
        let refused = Read::Unreadable("it isn't a regular file".to_owned());
        assert_eq!(read(Path::new("/dev/zero")), refused);
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("pipe");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(read(&fifo), refused);
    }

    #[tokio::test]
    async fn a_watched_files_change_is_pulled_and_closing_ends_the_batches() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.md");
        std::fs::write(&file, "one").unwrap();
        let watched = watch(&file).unwrap();
        std::fs::write(&file, "two, longer").unwrap();
        let batch = tokio::time::timeout(Duration::from_secs(60), watched.next_batch(10))
            .await
            .expect("a change within a minute");
        // `fs::write` truncates, then writes: a watcher that looks between the two sees two states, and says so twice.
        assert!(
            !batch.is_empty() && batch.iter().all(|change| *change == FileChange::Changed),
            "{batch:?}"
        );
        watched.close();
        assert!(watched.next_batch(10).await.is_empty());
    }
}
