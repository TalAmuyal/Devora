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
    ) -> Result<Vec<QuickOpenHit>, CoreError> {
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
        let hits = self
            .agents
            .quick_open(space, query, show_ignored, home)
            .await?;
        Ok(hits
            .into_iter()
            .map(|hit| QuickOpenHit {
                shown: hit.shown,
                path: hit.path.to_string_lossy().into_owned(),
                directory: hit.directory,
                matched: hit.matched,
            })
            .collect())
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

        let hits = block_on(core.quick_open(Some(space), "main".into(), false)).unwrap();
        assert_eq!(hits[0].shown, "Repo/src/main.rs");
        assert_eq!(
            hits[0].path,
            repo.join("src/main.rs").to_string_lossy().into_owned()
        );

        let query = format!("{}/s", repo.display());
        let hits = block_on(core.quick_open(None, query, false)).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].directory && hits[0].shown.ends_with("Repo/src/"));

        assert!(block_on(core.quick_open(None, "main".into(), false))
            .unwrap()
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
        // No deadline of its own: on a busy machine the report comes late, not never.
        loop {
            let batch = block_on(changes.next_batch(10)).unwrap();
            if batch.contains(&ViewedFileChange::Gone) {
                break;
            }
        }
        assert_eq!(core.read_viewed_file(path).unwrap(), ViewedFile::Gone);
        changes.close().unwrap();
        assert!(block_on(changes.next_batch(10)).unwrap().is_empty());
    }
}
