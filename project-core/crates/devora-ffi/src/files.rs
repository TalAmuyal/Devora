//! Quick Open's search and what a Little Dev window shows of a file (`devora-core`'s `agents::quick_open` and
//! `viewed_file`).
use crate::{CoreError, DevoraCore};
use devora_core::agents::quick_open;
use devora_core::viewed_file;
use devora_core::FileChange;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The space a Quick Open query searches: the focused tab's.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum QuickOpenSpace {
    Workspace { path: String },
    AgentSpace { profile_path: String, name: String },
}

/// One file (or, for a path query, a directory) a Quick Open query found.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QuickOpenHit {
    /// What the row shows: relative to the space, or for a path query as typed, which the field becomes when a
    /// directory is picked (ending in `/`).
    pub shown: String,
    /// The absolute path.
    pub path: String,
    pub directory: bool,
    /// The characters of `shown` the query matched, by character, in order.
    pub matched: Vec<u32>,
}

/// What a Quick Open query found.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QuickOpenAnswer {
    pub hits: Vec<QuickOpenHit>,
    /// The space has more files than Quick Open lists (200 000), so some can't be found.
    pub cut: bool,
}

/// What a shown file holds, or why it shows no text.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ViewedFile {
    Text { text: String },
    TooLarge { size: u64 },
    NotText,
    Gone,
    Unreadable { reason: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ViewedFileChange {
    /// Read it again.
    Changed,
    /// It was deleted or moved away; `Changed` follows if it comes back.
    Gone,
}

/// A shown file's changes, pulled in batches until closed; closing stops the watch.
#[derive(uniffi::Object)]
pub struct ViewedFileSubscription {
    inner: viewed_file::Watched,
}

#[uniffi::export]
impl ViewedFileSubscription {
    /// Waits for at least one change, then returns up to `max`; an empty batch means the subscription is closed.
    pub async fn next_batch(&self, max: u32) -> Result<Vec<ViewedFileChange>, CoreError> {
        Ok(self
            .inner
            .next_batch(max)
            .await
            .into_iter()
            .map(|change| match change {
                FileChange::Changed => ViewedFileChange::Changed,
                FileChange::Gone => ViewedFileChange::Gone,
            })
            .collect())
    }

    pub fn close(&self) -> Result<(), CoreError> {
        self.inner.close();
        Ok(())
    }
}

#[uniffi::export]
impl DevoraCore {
    /// What Quick Open's `query` finds: for one starting with `/` or `~`, the entries of the directory it names; for
    /// any other, the files of `space` it matches fuzzily (none without a space), best first. `show_ignored` lists what
    /// git ignores and hidden entries too. At most 100.
    pub async fn quick_open(
        &self,
        space: Option<QuickOpenSpace>,
        query: String,
        show_ignored: bool,
    ) -> Result<QuickOpenAnswer, CoreError> {
        let space = space.map(|space| match space {
            QuickOpenSpace::Workspace { path } => quick_open::Space::Workspace(PathBuf::from(path)),
            QuickOpenSpace::AgentSpace { profile_path, name } => quick_open::Space::Agent {
                profile: PathBuf::from(profile_path),
                name,
            },
        });
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let answer = self
            .agents
            .quick_open(space, query, show_ignored, home)
            .await?;
        let hits = answer
            .hits
            .into_iter()
            .map(|hit| QuickOpenHit {
                shown: hit.shown,
                path: hit.path.to_string_lossy().into_owned(),
                directory: hit.directory,
                matched: hit.matched,
            })
            .collect();
        Ok(QuickOpenAnswer {
            hits,
            cut: answer.cut,
        })
    }

    /// The file at `path` as a Little Dev window shows it: its text when it's UTF-8 and at most 10 MB.
    pub fn read_viewed_file(&self, path: String) -> Result<ViewedFile, CoreError> {
        Ok(match viewed_file::read(Path::new(&path)) {
            viewed_file::Read::Text(text) => ViewedFile::Text { text },
            viewed_file::Read::TooLarge(size) => ViewedFile::TooLarge { size },
            viewed_file::Read::NotText => ViewedFile::NotText,
            viewed_file::Read::Gone => ViewedFile::Gone,
            viewed_file::Read::Unreadable(reason) => ViewedFile::Unreadable { reason },
        })
    }

    /// Watches the file at `path` (through its directory, so a save by rename is seen) until the subscription closes.
    pub fn watch_viewed_file(
        &self,
        path: String,
    ) -> Result<Arc<ViewedFileSubscription>, CoreError> {
        Ok(Arc::new(ViewedFileSubscription {
            inner: viewed_file::watch(Path::new(&path))?,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{core, git};
    use futures_lite::future::block_on;

    /// A workspace's files are found fuzzily, as git lists its worktrees; a path query lists a directory; without a
    /// space a fuzzy query finds nothing.
    #[test]
    fn quick_open_finds_a_workspaces_files_and_a_paths_entries() {
        let (core, _log) = core();
        let workspace = tempfile::tempdir().unwrap();
        let repo = workspace.path().join("Repo");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        git(&repo, &["init", "-q"]);
        std::fs::write(repo.join("src/main.rs"), "").unwrap();
        let space = QuickOpenSpace::Workspace {
            path: workspace.path().to_string_lossy().into_owned(),
        };

        let hits = block_on(core.quick_open(Some(space), "main".into(), false))
            .unwrap()
            .hits;
        assert_eq!(hits[0].shown, "Repo/src/main.rs");
        assert_eq!(
            hits[0].path,
            repo.join("src/main.rs").to_string_lossy().into_owned()
        );

        let query = format!("{}/s", repo.display());
        let hits = block_on(core.quick_open(None, query, false)).unwrap().hits;
        assert_eq!(hits.len(), 1);
        assert!(hits[0].directory && hits[0].shown.ends_with("Repo/src/"));

        assert!(block_on(core.quick_open(None, "main".into(), false))
            .unwrap()
            .hits
            .is_empty());
    }

    #[test]
    fn a_viewed_file_reads_as_text_and_its_deletion_is_pulled() {
        let (core, _log) = core();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.md");
        std::fs::write(&file, "# Hi\n").unwrap();
        let path = file.to_string_lossy().into_owned();
        assert_eq!(
            core.read_viewed_file(path.clone()).unwrap(),
            ViewedFile::Text {
                text: "# Hi\n".into()
            }
        );
        let changes = core.watch_viewed_file(path.clone()).unwrap();
        std::fs::remove_file(&file).unwrap();
        // Pulled on a thread, so the test waits a minute for the deletion, as for any expected event
        // (project-core/CLAUDE.md), and fails with a message rather than hanging.
        let (gone, deleted) = std::sync::mpsc::channel();
        let pulling = changes.clone();
        std::thread::spawn(move || loop {
            let batch = block_on(pulling.next_batch(10)).unwrap();
            if batch.is_empty() || batch.contains(&ViewedFileChange::Gone) {
                let _ = gone.send(!batch.is_empty());
                return;
            }
        });
        assert_eq!(
            deleted.recv_timeout(std::time::Duration::from_secs(60)),
            Ok(true),
            "the deletion is reported within a minute"
        );
        assert_eq!(core.read_viewed_file(path).unwrap(), ViewedFile::Gone);
        changes.close().unwrap();
        assert!(block_on(changes.next_batch(10)).unwrap().is_empty());
    }
}
