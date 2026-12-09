//! A profile's knowledge bases (`agent.bases` in its own config, never the global one): repos of the profile or
//! folders where the team keeps what every agent should know, each with a one-line purpose and a one-line way to
//! contribute, which a new agent's instructions list. Devora prescribes nothing about a base's content.
//!
//! A repo base is named by its repo's name, a folder base by its absolute path. Whether either still resolves (the repo
//! is still the profile's, the folder exists) is the reader's question: a base that doesn't is kept as written.
use crate::config::read_json_file;
use crate::doc::ConfigDoc;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

/// How to contribute, as the form offers it for each kind until the user writes their own.
pub const DEFAULT_REPO_CONTRIBUTE: &str = "Open a PR; a maintainer merges it.";
pub const DEFAULT_FOLDER_CONTRIBUTE: &str = "Read only; ask me to change it.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Location {
    Repo(String),
    Folder(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Base {
    pub location: Location,
    pub purpose: String,
    pub contribute: String,
}

/// The form's field a refusal is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Location,
    Purpose,
    Contribute,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub field: Field,
    pub message: String,
}

fn config_file(profile: &Path) -> PathBuf {
    profile.join("config.json")
}

/// The profile's bases, in the order they were added.
pub fn read(profile: &Path) -> Result<Vec<Base>, String> {
    let file = config_file(profile);
    if !file.exists() {
        return Ok(vec![]);
    }
    parse(&read_json_file(&file)?)
}

fn parse(document: &Value) -> Result<Vec<Base>, String> {
    let Some(bases) = document.get("agent").and_then(|agent| agent.get("bases")) else {
        return Ok(vec![]);
    };
    let bases = bases.as_array().ok_or("agent.bases must be a list")?;
    bases
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            from_json(entry).map_err(|message| format!("agent.bases[{index}]: {message}"))
        })
        .collect()
}

fn from_json(entry: &Value) -> Result<Base, String> {
    let text = |key: &str| {
        entry
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or(format!("{key} must be a string"))
    };
    let location = match (entry.get("repo"), entry.get("folder")) {
        (Some(_), None) => Location::Repo(text("repo")?),
        (None, Some(_)) => Location::Folder(PathBuf::from(text("folder")?)),
        _ => return Err("needs either a repo or a folder".into()),
    };
    Ok(Base {
        location,
        purpose: text("purpose")?,
        contribute: text("contribute")?,
    })
}

fn to_json(base: &Base) -> Value {
    let mut entry = Map::new();
    match &base.location {
        Location::Repo(name) => entry.insert("repo".into(), json!(name)),
        Location::Folder(path) => entry.insert("folder".into(), json!(path.to_string_lossy())),
    };
    entry.insert("purpose".into(), json!(base.purpose));
    entry.insert("contribute".into(), json!(base.contribute));
    Value::Object(entry)
}

/// Whether `base` may replace `previous` (or be added, with none) among `existing`: each of its lines is one line of
/// text, a folder is an absolute path, and no other base is at the same place.
pub fn check(existing: &[Base], previous: Option<&Location>, base: &Base) -> Result<(), Refusal> {
    let refuse = |field, message: &str| {
        Err(Refusal {
            field,
            message: message.into(),
        })
    };
    match &base.location {
        Location::Repo(name) if name.trim().is_empty() => {
            return refuse(Field::Location, "Choose a repo.")
        }
        Location::Folder(path) if !path.is_absolute() => {
            return refuse(Field::Location, "Choose a folder.")
        }
        _ => {}
    }
    if existing
        .iter()
        .any(|other| other.location == base.location && Some(&other.location) != previous)
    {
        return refuse(Field::Location, "This is already a knowledge base.");
    }
    for (field, text, name) in [
        (Field::Purpose, &base.purpose, "the purpose"),
        (Field::Contribute, &base.contribute, "how to contribute"),
    ] {
        if text.trim().is_empty() {
            return refuse(field, &format!("Write {name}."));
        }
        if text.contains('\n') {
            return refuse(field, &format!("Keep {name} to one line."));
        }
    }
    Ok(())
}

/// Adds `base` (with no `previous`), replaces the base at `previous` with it, or removes the base at `previous` (with
/// no `base`), as one write of the profile's config.
pub fn write(
    profile: &Path,
    previous: Option<&Location>,
    base: Option<&Base>,
) -> Result<(), String> {
    ConfigDoc::edit(&config_file(profile), |document, _| {
        let mut bases = parse(document)?;
        if let Some(base) = base {
            check(&bases, previous, base).map_err(|refusal| refusal.message)?;
        }
        let position = previous.map(|previous| {
            bases
                .iter()
                .position(|other| &other.location == previous)
                .ok_or("that knowledge base was removed meanwhile")
        });
        match (position.transpose()?, base) {
            (Some(index), Some(base)) => bases[index] = base.clone(),
            (Some(index), None) => {
                bases.remove(index);
            }
            (None, Some(base)) => bases.push(base.clone()),
            (None, None) => return Err("nothing to write".into()),
        }
        let section = document
            .as_object_mut()
            .ok_or("config is not a JSON object")?
            .entry("agent")
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or("agent config must be an object")?;
        if bases.is_empty() {
            section.remove("bases");
        } else {
            section.insert("bases".into(), bases.iter().map(to_json).collect());
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(location: Location) -> Base {
        Base {
            location,
            purpose: "Shared rules".into(),
            contribute: DEFAULT_REPO_CONTRIBUTE.into(),
        }
    }

    #[test]
    fn bases_are_added_replaced_and_removed_in_one_write_each_keeping_the_rest_of_the_config() {
        let profile = tempfile::tempdir().unwrap();
        let file = profile.path().join("config.json");
        std::fs::write(&file, r#"{"agent":{"role":"r"},"other":1}"#).unwrap();
        let notes = base(Location::Repo("notes".into()));
        let handbook = base(Location::Folder("/team/handbook".into()));
        write(profile.path(), None, Some(&notes)).unwrap();
        write(profile.path(), None, Some(&handbook)).unwrap();
        assert_eq!(
            read(profile.path()).unwrap(),
            [notes.clone(), handbook.clone()]
        );

        let edited = Base {
            purpose: "Edited".into(),
            ..notes.clone()
        };
        write(profile.path(), Some(&notes.location), Some(&edited)).unwrap();
        assert_eq!(
            read(profile.path()).unwrap(),
            [edited.clone(), handbook.clone()]
        );

        write(profile.path(), Some(&edited.location), None).unwrap();
        write(profile.path(), Some(&handbook.location), None).unwrap();
        assert_eq!(
            read_json_file(&file).unwrap(),
            json!({"agent":{"role":"r"},"other":1}),
            "the last removal leaves no empty list"
        );
    }

    #[test]
    fn a_base_is_refused_for_a_blank_or_multiline_line_a_relative_folder_or_a_place_already_taken()
    {
        let notes = base(Location::Repo("notes".into()));
        let existing = [notes.clone()];
        let field = |previous: Option<&Location>, base: Base| {
            check(&existing, previous, &base).err().map(|r| r.field)
        };
        assert_eq!(field(None, notes.clone()), Some(Field::Location));
        assert_eq!(
            field(Some(&notes.location), notes.clone()),
            None,
            "a base may keep its place"
        );
        assert_eq!(
            field(None, base(Location::Folder("relative".into()))),
            Some(Field::Location)
        );
        assert_eq!(
            field(None, base(Location::Repo(" ".into()))),
            Some(Field::Location)
        );
        let other = Location::Repo("other".into());
        assert_eq!(
            field(
                None,
                Base {
                    purpose: " ".into(),
                    ..base(other.clone())
                }
            ),
            Some(Field::Purpose)
        );
        assert_eq!(
            field(
                None,
                Base {
                    contribute: "a\nb".into(),
                    ..base(other)
                }
            ),
            Some(Field::Contribute)
        );

        let profile = tempfile::tempdir().unwrap();
        write(profile.path(), None, Some(&notes)).unwrap();
        let before = std::fs::read(profile.path().join("config.json")).unwrap();
        assert!(write(profile.path(), None, Some(&notes)).is_err());
        assert_eq!(
            std::fs::read(profile.path().join("config.json")).unwrap(),
            before
        );
    }
}
