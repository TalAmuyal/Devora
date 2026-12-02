//! The one way to change a config file: read, change, atomic replace, all under the crate's write guard.
//!
//! The guard is one process-wide lock, so that a write never loses a sibling key another writer changed between its read
//! and its replace (an old Settings scope's queued write overlapping a new one, or another app worker). It isn't
//! reentrant: an `edit` or `read` from inside a change would wait for itself forever, which panics instead, saying so.

use std::cell::Cell;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::{Map, Value};

use crate::config;

/// A config file, changed only through `ConfigDoc::edit`.
pub(crate) struct ConfigDoc;

/// What a change can do besides changing its document, under the same guard.
pub(crate) struct Held(());

impl Held {
    /// Replaces another whole file atomically, as a change that makes a file of its own does (a new profile's config).
    pub(crate) fn replace(&self, file: &Path, document: &Value) -> Result<(), String> {
        write(file, document)
    }
}

thread_local! {
    /// Whether this thread holds the guard, so that taking it again panics rather than deadlocks.
    static HELD: Cell<bool> = const { Cell::new(false) };
}

/// The guard, held for as long as it lives, and marked held on its thread.
struct Guard(#[allow(dead_code)] MutexGuard<'static, ()>);

impl Guard {
    fn take(what: &str) -> Guard {
        static WRITES: Mutex<()> = Mutex::new(());
        if HELD.get() {
            panic!("ConfigDoc::{what} was called while this thread already holds the config write guard, inside a change or a read; it would wait for itself forever");
        }
        let guard = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
        HELD.set(true);
        Guard(guard)
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        HELD.set(false);
    }
}

impl ConfigDoc {
    /// Reads `file` (a missing file is `{}`), runs `change` on it, and, if it succeeds, replaces the file atomically,
    /// creating its directory; a change that fails writes nothing. The guard is held throughout.
    pub(crate) fn edit<T>(
        file: &Path,
        change: impl FnOnce(&mut Value, &Held) -> Result<T, String>,
    ) -> Result<T, String> {
        let _guard = Guard::take("edit");
        let mut document =
            config::read_config_opt(file)?.unwrap_or_else(|| Value::Object(Map::new()));
        let changed = change(&mut document, &Held(()))?;
        write(file, &document)?;
        Ok(changed)
    }

    /// Runs `read` under the guard, so that what it reads across files is one moment's (a settings snapshot).
    pub(crate) fn read<T>(read: impl FnOnce() -> T) -> T {
        let _guard = Guard::take("read");
        read()
    }
}

fn write(file: &Path, document: &Value) -> Result<(), String> {
    if let Some(parent) = file.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    config::write_pretty_json(file, document)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Arc, Barrier};
    use std::thread;

    #[test]
    fn concurrent_edits_of_one_file_all_land() {
        let dir = tempfile::tempdir().unwrap();
        let file = Arc::new(dir.path().join("config.json"));
        let start = Arc::new(Barrier::new(2));
        let writers: Vec<_> = ["first", "second"]
            .into_iter()
            .map(|key| {
                let (file, start) = (file.clone(), start.clone());
                thread::spawn(move || {
                    start.wait();
                    for round in 0..50 {
                        ConfigDoc::edit(&file, |doc, _| {
                            doc.as_object_mut()
                                .unwrap()
                                .insert(key.into(), json!(round));
                            Ok(())
                        })
                        .unwrap();
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }
        let written = config::read_json_file(&file).unwrap();
        assert_eq!(written, json!({"first": 49, "second": 49}));
    }

    #[test]
    fn the_registry_the_models_and_the_agent_inputs_written_at_once_all_land() {
        // The writers no other concurrency test covers, on one global config.
        let dir = tempfile::tempdir().unwrap();
        let global = Arc::new(dir.path().join("config.json"));
        let start = Arc::new(Barrier::new(3));
        let mut writers = Vec::new();
        for writer in 0..3 {
            let (global, start, root) = (global.clone(), start.clone(), dir.path().to_path_buf());
            writers.push(thread::spawn(move || {
                start.wait();
                for round in 0..20 {
                    match writer {
                        0 => {
                            let profile = root.join(format!("profile-{round}"));
                            crate::profile::register_profile(
                                &global,
                                profile.to_str().unwrap(),
                                "Work",
                            )
                            .unwrap();
                        }
                        1 => {
                            let draft = crate::models::Draft {
                                id: format!("example.model-{round}"),
                                name: format!("Model {round}"),
                                family: "model".into(),
                                version: "1".into(),
                                answers_as: vec![],
                            };
                            crate::models::write_entry(&global, None, None, &draft).unwrap();
                        }
                        _ => crate::agent::write(&global, "team", &round.to_string()).unwrap(),
                    }
                }
            }));
        }
        for writer in writers {
            writer.join().unwrap();
        }
        let written = config::read_json_file(&global).unwrap();
        assert_eq!(
            written["profiles"].as_array().unwrap().len(),
            20,
            "{written}"
        );
        assert_eq!(
            written["claude"]["models"].as_array().unwrap().len(),
            20,
            "{written}"
        );
        assert_eq!(written["agent"]["inputs"]["team"], json!("19"), "{written}");
    }

    #[test]
    fn a_change_that_fails_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.json");
        std::fs::write(&file, "{\"kept\": true}").unwrap();
        let failed: Result<(), String> = ConfigDoc::edit(&file, |doc, _| {
            doc.as_object_mut().unwrap().insert("lost".into(), json!(1));
            Err("refused".into())
        });
        assert_eq!(failed, Err("refused".into()));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{\"kept\": true}");
    }

    #[test]
    fn a_missing_file_and_its_directory_are_created() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("nested/profile/config.json");
        ConfigDoc::edit(&file, |doc, _| {
            doc.as_object_mut()
                .unwrap()
                .insert("name".into(), json!("Work"));
            Ok(())
        })
        .unwrap();
        assert_eq!(
            config::read_json_file(&file).unwrap(),
            json!({"name": "Work"})
        );
    }

    #[test]
    #[should_panic(expected = "already holds the config write guard")]
    fn an_edit_inside_a_change_panics_rather_than_waiting_for_itself() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.json");
        let _ = ConfigDoc::edit(&file, |_, _| ConfigDoc::edit(&file, |_, _| Ok(())));
    }

    #[test]
    #[should_panic(expected = "already holds the config write guard")]
    fn a_read_inside_a_change_panics_rather_than_waiting_for_itself() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.json");
        let _ = ConfigDoc::edit(&file, |_, _| Ok(ConfigDoc::read(|| 0)));
    }

    #[test]
    fn the_guard_is_free_again_after_a_change_that_panicked() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.json");
        let panicked = std::panic::catch_unwind(|| {
            let _ = ConfigDoc::edit(&file, |_, _| -> Result<(), String> {
                panic!("a change that panics")
            });
        });
        assert!(panicked.is_err());
        ConfigDoc::edit(&file, |_, _| Ok(())).unwrap();
    }
}
