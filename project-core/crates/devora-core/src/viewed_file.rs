//! A file a Little Dev window shows: its text, read whole, and its changes, pulled in batches as a UI pulls any
//! stream (ADR-010).

use devora_platform::watch::{FileChange, FileWatch};
use devora_state::{feed, Subscription};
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

pub fn read(path: &Path) -> Read {
    let size = match std::fs::metadata(path) {
        Ok(meta) if meta.is_dir() => return Read::Unreadable("it's a folder".to_owned()),
        Ok(meta) => meta.len(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Read::Gone,
        Err(error) => return Read::Unreadable(error.to_string()),
    };
    if size > MOST_BYTES {
        return Read::TooLarge(size);
    }
    match std::fs::read(path) {
        Ok(bytes) => String::from_utf8(bytes).map_or(Read::NotText, Read::Text),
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
        assert_eq!(batch, [FileChange::Changed]);
        watched.close();
        assert!(watched.next_batch(10).await.is_empty());
    }
}
