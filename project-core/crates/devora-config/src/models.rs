//! The models the user describes in their config (`claude.models`): for an ID Claude Code lists that Devora wouldn't
//! otherwise know, its name, its place among the models, and the names its replies may carry.
//!
//! A list in the global config and one in a profile's; a profile's entry replaces the global one with the same `id`
//! whole, never field by field.
use crate::config;
use serde_json::Value;
use std::path::Path;

pub const KEY: &str = "models";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelEntry {
    /// The ID as Claude Code lists it and as it's asked for, a variant's suffix included.
    pub id: String,
    pub name: String,
    /// Its place in the order, with `version`: one of Claude's tiers, or a family of its own.
    pub family: String,
    /// Major and minor ("2" is 2.0).
    pub version: (u32, u32),
    /// The model names its replies may carry.
    pub answers_as: Vec<String>,
}

/// The entries that apply to `profile` (to no profile: the global ones): the global list in its order, a profile's
/// entry in the place of the global one with the same `id`, then the profile's other entries. A bad entry in either file
/// fails the read, with a message naming the file and the entry.
pub fn model_entries(
    global_config: &Path,
    profile: Option<&str>,
) -> Result<Vec<ModelEntry>, String> {
    let mut entries = entries_in(global_config)?;
    if let Some(profile) = profile {
        for entry in entries_in(&config::profile_config_path(profile))? {
            match entries.iter_mut().find(|global| global.id == entry.id) {
                Some(global) => *global = entry,
                None => entries.push(entry),
            }
        }
    }
    Ok(entries)
}

fn entries_in(config_path: &Path) -> Result<Vec<ModelEntry>, String> {
    let Some(listed) = config::read_config_opt(config_path)?
        .as_ref()
        .and_then(|config| config.get("claude")?.get(KEY).cloned())
        .filter(|listed| !listed.is_null())
    else {
        return Ok(vec![]);
    };
    let bad = |problem: String| format!("claude.models in {}: {problem}", config_path.display());
    let listed = listed
        .as_array()
        .ok_or_else(|| bad("it must be a list of models".into()))?;
    let mut entries: Vec<ModelEntry> = Vec::new();
    for (index, listed) in listed.iter().enumerate() {
        let entry = entry(listed, index + 1).map_err(bad)?;
        if entries.iter().any(|earlier| earlier.id == entry.id) {
            return Err(bad(format!("“{}” is listed twice", entry.id)));
        }
        entries.push(entry);
    }
    Ok(entries)
}

/// The entry `listed`, the `position`th of its file (from 1), which is how one with no id is named.
fn entry(listed: &Value, position: usize) -> Result<ModelEntry, String> {
    let text = |key: &str| {
        listed
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
    };
    if !listed.is_object() {
        return Err(format!(
            "entry {position} isn't a model (an object with an id)"
        ));
    }
    let id = text("id").ok_or_else(|| format!("entry {position} has no id"))?;
    let required = |key: &str| text(key).ok_or_else(|| format!("“{id}” has no {key}"));
    let version = required("version")?;
    let answers_as = match listed.get("answers-as") {
        None | Some(Value::Null) => vec![],
        Some(Value::Array(names)) => names
            .iter()
            .map(|name| {
                name.as_str()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned)
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| format!("“{id}” has an answers-as that isn't a model name"))?,
        Some(_) => {
            return Err(format!(
                "“{id}” has an answers-as that isn't a list of model names"
            ))
        }
    };
    Ok(ModelEntry {
        id: id.to_owned(),
        name: required("name")?.to_owned(),
        family: required("family")?.to_owned(),
        version: parse_version(version).ok_or_else(|| {
            format!("“{id}” has version “{version}”, which isn't a version such as 2 or 2.1")
        })?,
        answers_as,
    })
}

/// `major` or `major.minor`, in digits.
fn parse_version(version: &str) -> Option<(u32, u32)> {
    let number = |part: &str| {
        (!part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
            .then(|| part.parse().ok())
            .flatten()
    };
    match version.split_once('.') {
        Some((major, minor)) => Some((number(major)?, number(minor)?)),
        None => Some((number(version)?, 0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Files {
        _dir: tempfile::TempDir,
        global: std::path::PathBuf,
        profile: std::path::PathBuf,
    }

    fn files(global: Value, profile: Value) -> Files {
        let dir = tempfile::tempdir().unwrap();
        let global_path = dir.path().join("config.json");
        let profile_path = dir.path().join("profile");
        std::fs::create_dir(&profile_path).unwrap();
        std::fs::write(&global_path, global.to_string()).unwrap();
        std::fs::write(profile_path.join("config.json"), profile.to_string()).unwrap();
        Files {
            _dir: dir,
            global: global_path,
            profile: profile_path,
        }
    }

    fn zeta() -> Value {
        json!({"id": "example.zeta-2[1m]", "name": "Zeta 2", "family": "zeta", "version": "2", "answers-as": ["zeta-2-serving-v1"]})
    }

    #[test]
    fn a_config_without_models_describes_none() {
        let f = files(json!({"claude": {"effort": "max"}}), json!({"name": "p"}));
        assert_eq!(model_entries(&f.global, f.profile.to_str()), Ok(vec![]));
        let missing = f.global.with_file_name("missing.json");
        assert_eq!(model_entries(&missing, None), Ok(vec![]));
    }

    #[test]
    fn a_profiles_entry_replaces_the_global_one_with_its_id_whole_and_its_others_follow() {
        let f = files(
            json!({"claude": {"models": [zeta(), {"id": "example.sonnet-5-5", "name": "Sonnet 5.5 (gateway)", "family": "sonnet", "version": "5.5"}]}}),
            json!({"claude": {"models": [
                {"id": "example.zeta-2[1m]", "name": "Zeta (work)", "family": "zeta", "version": "2.1"},
                {"id": "example.eta-1", "name": "Eta", "family": "eta", "version": "1"},
            ]}}),
        );
        let entries = model_entries(&f.global, f.profile.to_str()).unwrap();
        assert_eq!(
            entries.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            ["example.zeta-2[1m]", "example.sonnet-5-5", "example.eta-1"]
        );
        assert_eq!(
            entries[0],
            ModelEntry {
                id: "example.zeta-2[1m]".into(),
                name: "Zeta (work)".into(),
                family: "zeta".into(),
                version: (2, 1),
                // The profile's entry names none, so the global entry's aren't kept.
                answers_as: vec![],
            }
        );
        // No profile: the global entries as they are.
        let global = model_entries(&f.global, None).unwrap();
        assert_eq!(global.len(), 2);
        assert_eq!(global[0].name, "Zeta 2");
        assert_eq!(global[0].version, (2, 0));
        assert_eq!(global[0].answers_as, ["zeta-2-serving-v1"]);
    }

    #[test]
    fn a_bad_entry_fails_the_read_naming_the_file_and_the_entry() {
        let problem = |models: Value| {
            let f = files(json!({"claude": {"models": models}}), json!({}));
            let error = model_entries(&f.global, None).unwrap_err();
            let prefix = format!("claude.models in {}: ", f.global.display());
            error
                .strip_prefix(&prefix)
                .unwrap_or_else(|| panic!("{error}"))
                .to_owned()
        };
        let with = |key: &str, value: Value| {
            let mut entry = zeta();
            entry[key] = value;
            json!([entry])
        };
        assert_eq!(problem(json!("zeta")), "it must be a list of models");
        assert_eq!(
            problem(json!([zeta(), "zeta"])),
            "entry 2 isn't a model (an object with an id)"
        );
        assert_eq!(
            problem(json!([zeta(), {"name": "Eta"}])),
            "entry 2 has no id"
        );
        assert_eq!(problem(with("id", json!("  "))), "entry 1 has no id");
        assert_eq!(
            problem(with("name", Value::Null)),
            "“example.zeta-2[1m]” has no name"
        );
        assert_eq!(
            problem(with("family", json!(""))),
            "“example.zeta-2[1m]” has no family"
        );
        assert_eq!(
            problem(with("version", json!(2))),
            "“example.zeta-2[1m]” has no version"
        );
        for version in ["two", "2.", "2.1.3", "-2", "v2"] {
            assert_eq!(
                problem(with("version", json!(version))),
                format!("“example.zeta-2[1m]” has version “{version}”, which isn't a version such as 2 or 2.1")
            );
        }
        assert_eq!(
            problem(with("answers-as", json!("zeta-2-serving-v1"))),
            "“example.zeta-2[1m]” has an answers-as that isn't a list of model names"
        );
        assert_eq!(
            problem(with("answers-as", json!(["zeta-2-serving-v1", 3]))),
            "“example.zeta-2[1m]” has an answers-as that isn't a model name"
        );
        assert_eq!(
            problem(json!([zeta(), zeta()])),
            "“example.zeta-2[1m]” is listed twice"
        );
    }

    #[test]
    fn a_bad_entry_in_the_profiles_file_fails_the_read_too() {
        let f = files(
            json!({"claude": {"models": [zeta()]}}),
            json!({"claude": {"models": [{"id": "example.eta-1"}]}}),
        );
        let error = model_entries(&f.global, f.profile.to_str()).unwrap_err();
        assert_eq!(
            error,
            format!(
                "claude.models in {}: “example.eta-1” has no version",
                f.profile.join("config.json").display()
            )
        );
        // The global scope doesn't read the profile's file.
        assert!(model_entries(&f.global, None).is_ok());
    }
}
