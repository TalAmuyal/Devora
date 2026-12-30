//! Moves the data the app kept while it was called "Devora Sapphire" to where [`crate::app_state::app_state_path`] keeps it now.
//!
//! It goes once updating from a build of that name no longer matters, together with its startup problems in the app and the installer's removal of the old app.

use std::path::Path;

use devora_core::state;

use crate::app_state::{application_support, build_of, data_dir_name, state_dir_override, Build};
use crate::CoreError;

/// Moves an earlier build's data to where this one keeps its own, before the app state is opened there; returns what to log, if there was such data.
///
/// The whole directory moves in one rename, so an interrupted move leaves the data in one place or the other, never in both.
/// It never replaces or merges anything: each case it can't decide is an error that names the directories, and the app then opens nothing.
/// A development build moves nothing, nor does a run with `DEVORA_STATE_DIR`.
#[uniffi::export]
pub fn move_sapphire_data(resources_dir: Option<String>) -> Result<Option<String>, CoreError> {
    let build = build_of(resources_dir);
    if state_dir_override().is_some() || matches!(build, Build::Development) {
        return Ok(None);
    }
    let support = application_support()?;
    move_data(
        &support.join(data_dir_name("Devora Sapphire", &build)),
        &support.join(data_dir_name("Devora", &build)),
    )
}

fn move_data(old: &Path, new: &Path) -> Result<Option<String>, CoreError> {
    let shown = |path: &Path| path.display().to_string();
    let exists = |path: &Path| {
        path.try_exists()
            .map_err(|error| CoreError::SapphireDataNotMoved {
                old: shown(old),
                new: shown(new),
                message: format!("{} can't be read: {error}", path.display()),
            })
    };
    if !exists(old)? {
        return Ok(None);
    }
    if exists(&new.join("state.db"))? {
        return Ok(Some(format!(
            "Devora Sapphire's data stays at {}: Devora already has its own at {}",
            old.display(),
            new.display()
        )));
    }
    if state::in_use(&old.join("state.db")) {
        return Err(CoreError::SapphireRunning { path: shown(old) });
    }
    if exists(new)? {
        return Err(CoreError::SapphireDataInTheWay {
            old: shown(old),
            new: shown(new),
        });
    }
    std::fs::rename(old, new).map_err(|error| CoreError::SapphireDataNotMoved {
        old: shown(old),
        new: shown(new),
        message: error.to_string(),
    })?;
    Ok(Some(format!(
        "Moved Devora Sapphire's data from {} to {}",
        old.display(),
        new.display()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    use devora_core::state::{Command, SessionKind, Store};

    struct Support {
        dir: tempfile::TempDir,
        old: PathBuf,
        new: PathBuf,
    }

    /// An Application Support whose old directory holds a state with one tab, an inbox and the prompt editor's files.
    fn support() -> Support {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("Devora Sapphire");
        let new = dir.path().join("Devora");
        open_shell(&Store::open(old.join("state.db")).unwrap());
        fs::write(old.join("user-inbox.db"), "inbox").unwrap();
        fs::create_dir_all(old.join("neovim/config")).unwrap();
        fs::write(old.join("neovim/config/words.add"), "Devora").unwrap();
        Support { dir, old, new }
    }

    fn open_shell(store: &Store) {
        store
            .dispatch(Command::OpenSession {
                title: "kept".into(),
                kind: SessionKind::Shell,
                profile_path: None,
            })
            .unwrap();
    }

    fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut found = BTreeMap::new();
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                found.extend(files(&path));
            } else {
                found.insert(path.clone(), fs::read(&path).unwrap());
            }
        }
        found
    }

    fn path(path: &Path) -> String {
        path.display().to_string()
    }

    #[test]
    fn the_whole_directory_moves_and_the_state_opens_in_its_new_place() {
        let Support {
            dir: _dir,
            old,
            new,
        } = support();

        assert!(move_data(&old, &new).unwrap().is_some());

        assert!(!old.exists());
        assert_eq!(fs::read(new.join("user-inbox.db")).unwrap(), b"inbox");
        assert_eq!(
            fs::read(new.join("neovim/config/words.add")).unwrap(),
            b"Devora"
        );
        let store = Store::open(new.join("state.db")).unwrap();
        assert_eq!(store.snapshot().window.tabs[0].title, "kept");
        drop(store);
        assert_eq!(move_data(&old, &new), Ok(None), "it moves only once");
    }

    #[test]
    fn an_unreadable_state_moves_as_it_is() {
        let Support {
            dir: _dir,
            old,
            new,
        } = support();
        let corrupt = vec![0x5a; 8192];
        for name in ["state.db", "state.db-wal"] {
            fs::write(old.join(name), &corrupt).unwrap();
        }

        move_data(&old, &new).unwrap();

        assert_eq!(fs::read(new.join("state.db")).unwrap(), corrupt);
    }

    #[test]
    fn without_old_data_nothing_is_created() {
        let dir = tempfile::tempdir().unwrap();
        let new = dir.path().join("Devora");
        assert_eq!(
            move_data(&dir.path().join("Devora Sapphire"), &new),
            Ok(None)
        );
        assert!(!new.exists());
    }

    #[test]
    fn data_a_running_app_holds_stays() {
        let Support {
            dir: _dir,
            old,
            new,
        } = support();
        let running = Store::open(old.join("state.db")).unwrap();

        assert_eq!(
            move_data(&old, &new),
            Err(CoreError::SapphireRunning { path: path(&old) })
        );
        assert!(old.exists() && !new.exists());

        drop(running);
        assert!(move_data(&old, &new).unwrap().is_some());
    }

    #[test]
    fn a_state_already_in_the_new_place_wins_and_the_old_data_stays_untouched() {
        let Support {
            dir: _dir,
            old,
            new,
        } = support();
        drop(Store::open(new.join("state.db")).unwrap());
        let (before_old, before_new) = (files(&old), files(&new));

        let note = move_data(&old, &new).unwrap().unwrap();

        assert!(
            note.contains(&path(&old)) && note.contains(&path(&new)),
            "{note}"
        );
        assert_eq!((files(&old), files(&new)), (before_old, before_new));
    }

    #[test]
    fn a_new_directory_without_a_state_is_for_the_user_to_decide() {
        let Support {
            dir: _dir,
            old,
            new,
        } = support();
        fs::create_dir(&new).unwrap();
        fs::write(new.join("someone-elses"), "file").unwrap();
        let before_new = files(&new);

        assert_eq!(
            move_data(&old, &new),
            Err(CoreError::SapphireDataInTheWay {
                old: path(&old),
                new: path(&new)
            })
        );
        assert!(old.join("user-inbox.db").exists());
        assert_eq!(files(&new), before_new);
    }

    #[test]
    fn a_move_that_fails_names_both_places_and_leaves_the_data() {
        let Support { dir, old, new } = support();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o500)).unwrap();

        let result = move_data(&old, &new);
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();

        let Err(CoreError::SapphireDataNotMoved {
            old: from,
            new: to,
            message,
        }) = result
        else {
            panic!("expected SapphireDataNotMoved, got {result:?}");
        };
        assert_eq!((from, to), (path(&old), path(&new)));
        assert!(message.contains("ermission denied"), "{message}");
        assert!(old.join("user-inbox.db").exists() && !new.exists());
    }
}
