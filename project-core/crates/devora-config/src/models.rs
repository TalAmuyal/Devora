//! The models the user describes in their config (`claude.models`): for an ID Claude Code lists that Devora wouldn't
//! otherwise know, its name, its place among the models, and the names its replies carry.
//!
//! A list in the global config and one in a profile's; a profile's entry replaces the global one with the same `id`
//! whole, never field by field. The rules for an entry exist once ([`check`]): the files are read by them, and the
//! Settings Hub's editor asks them of each draft, so it can't write an entry the read would refuse.
use crate::config;
use crate::doc::ConfigDoc;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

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
    /// The version as it's written ("2", "2.0"), which is how it's shown and written back.
    pub version_text: String,
    /// The model names its replies may carry.
    pub answers_as: Vec<String>,
}

/// An entry as it's typed, before it's known to be one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Draft {
    pub id: String,
    pub name: String,
    pub family: String,
    pub version: String,
    /// Blank names are left out.
    pub answers_as: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Id,
    Name,
    Family,
    Version,
}

impl Field {
    fn word(self) -> &'static str {
        match self {
            Field::Id => "id",
            Field::Name => "name",
            Field::Family => "family",
            Field::Version => "version",
        }
    }
}

/// Why a draft isn't an entry, and the field to fix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    Missing(Field),
    /// A version that isn't `major` or `major.minor`, as written.
    BadVersion(String),
    /// Another entry of the same file has this id.
    Duplicate(String),
}

impl Problem {
    pub fn field(&self) -> Field {
        match self {
            Problem::Missing(field) => *field,
            Problem::BadVersion(_) => Field::Version,
            Problem::Duplicate(_) => Field::Id,
        }
    }

    /// What its field says in an editor.
    pub fn message(&self) -> String {
        match self {
            Problem::Missing(Field::Id) => "A model needs its ID".into(),
            Problem::Missing(field) => format!("A model needs a {}", field.word()),
            Problem::BadVersion(version) => {
                format!("“{version}” isn't a version such as 2 or 2.1")
            }
            Problem::Duplicate(_) => "Another model here already has this ID".into(),
        }
    }

    /// What a file's read says of its entry `id`, the `position`th of the file (from 1), which names one with no id.
    fn in_file(&self, id: &str, position: usize) -> String {
        match self {
            Problem::Missing(Field::Id) => format!("entry {position} has no id"),
            Problem::Missing(field) => format!("“{id}” has no {}", field.word()),
            Problem::BadVersion(version) => {
                format!("“{id}” has version “{version}”, which isn't a version such as 2 or 2.1")
            }
            Problem::Duplicate(id) => format!("“{id}” is listed twice"),
        }
    }
}

/// The entry a draft is, or the first thing wrong with it, in the fields' order.
pub fn check(draft: &Draft) -> Result<ModelEntry, Problem> {
    let required = |text: &str, field| {
        Some(text.trim())
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
            .ok_or(Problem::Missing(field))
    };
    let id = required(&draft.id, Field::Id)?;
    let name = required(&draft.name, Field::Name)?;
    let family = required(&draft.family, Field::Family)?;
    let version_text = required(&draft.version, Field::Version)?;
    let version =
        parse_version(&version_text).ok_or_else(|| Problem::BadVersion(version_text.clone()))?;
    Ok(ModelEntry {
        id,
        name,
        family,
        version,
        version_text,
        answers_as: draft
            .answers_as
            .iter()
            .map(|name| name.trim())
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect(),
    })
}

/// [`check`], and that no other entry of the scope's own file has the draft's id: `previous_id` is the entry being
/// edited, which may keep its id. A profile's entry may have the id of one of the User Defaults', which it replaces.
pub fn check_in_scope(
    global_config: &Path,
    profile: Option<&str>,
    previous_id: Option<&str>,
    draft: &Draft,
) -> Result<ModelEntry, Problem> {
    // A file that can't be read refuses the write itself, with its own message.
    let others = entries_in(&scope_file(global_config, profile)).unwrap_or_default();
    check_among(&others, previous_id, draft)
}

/// [`check`], and that none of `others` but `previous_id` has the draft's id.
fn check_among(
    others: &[ModelEntry],
    previous_id: Option<&str>,
    draft: &Draft,
) -> Result<ModelEntry, Problem> {
    // The ID's own refusal comes first, as its field does, whatever else is still missing.
    let id = draft.id.trim();
    if !id.is_empty() && previous_id != Some(id) && others.iter().any(|other| other.id == id) {
        return Err(Problem::Duplicate(id.to_owned()));
    }
    check(draft)
}

/// The entries that apply to `profile` (to no profile: the global ones): the global list in its order, a profile's
/// entry in the place of the global one with the same `id`, then the profile's other entries. A bad entry in either file
/// fails the read, with a message naming the file and the entry.
pub fn model_entries(
    global_config: &Path,
    profile: Option<&str>,
) -> Result<Vec<ModelEntry>, String> {
    Ok(read_scope(global_config, profile)?
        .into_iter()
        .map(|scoped| scoped.entry)
        .collect())
}

/// Where an entry that applies to a scope is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum From {
    /// In the scope's own file.
    Here,
    /// In the profile's file, where it replaces the User Defaults' entry with its id.
    HereReplacingGlobal,
    /// In the User Defaults, for a profile that has no entry with its id.
    Global,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedEntry {
    pub entry: ModelEntry,
    pub from: From,
}

/// [`model_entries`], each with where it is written, as a scope's page of the Settings Hub lists them.
pub fn read_scope(global_config: &Path, profile: Option<&str>) -> Result<Vec<ScopedEntry>, String> {
    let global = entries_in(global_config)?;
    let Some(profile) = profile else {
        return Ok(global
            .into_iter()
            .map(|entry| ScopedEntry {
                entry,
                from: From::Here,
            })
            .collect());
    };
    let mut entries: Vec<ScopedEntry> = global
        .into_iter()
        .map(|entry| ScopedEntry {
            entry,
            from: From::Global,
        })
        .collect();
    for entry in entries_in(&config::profile_config_path(profile))? {
        match entries
            .iter_mut()
            .find(|scoped| scoped.entry.id == entry.id)
        {
            Some(scoped) => {
                *scoped = ScopedEntry {
                    entry,
                    from: From::HereReplacingGlobal,
                }
            }
            None => entries.push(ScopedEntry {
                entry,
                from: From::Here,
            }),
        }
    }
    Ok(entries)
}

/// Writes `draft` to the scope's own file: in the place of its entry `previous_id` (which a changed id renames
/// there), else after its other entries. Refused for a draft that isn't an entry ([`check_in_scope`]). On a profile,
/// an entry with the id of one of the User Defaults' replaces that one whole.
pub fn write_entry(
    global_config: &Path,
    profile: Option<&str>,
    previous_id: Option<&str>,
    draft: &Draft,
) -> Result<(), String> {
    let file = scope_file(global_config, profile);
    ConfigDoc::edit(&file, |document, _| {
        // A list that can't be read isn't rewritten around its bad entry.
        let others = entries_of(Some(document), &file)?;
        let entry =
            check_among(&others, previous_id, draft).map_err(|problem| problem.message())?;
        let mut written = json!({
            "id": entry.id,
            "name": entry.name,
            "family": entry.family,
            "version": entry.version_text,
        });
        if !entry.answers_as.is_empty() {
            written["answers-as"] = json!(entry.answers_as);
        }
        change_list(document, |listed| {
            let at = |id: &str| {
                listed
                    .iter()
                    .position(|entry| written_id(entry) == Some(id))
            };
            match previous_id {
                Some(previous) => {
                    let at = at(previous).ok_or_else(|| {
                        format!("“{previous}” isn't a model described here any more")
                    })?;
                    listed[at] = written;
                }
                None => listed.push(written),
            }
            Ok(())
        })
    })
}

/// Removes the scope's own entry `id`. On a profile, the User Defaults' entry with that id applies again.
pub fn remove_entry(global_config: &Path, profile: Option<&str>, id: &str) -> Result<(), String> {
    let file = scope_file(global_config, profile);
    ConfigDoc::edit(&file, |document, _| {
        entries_of(Some(document), &file)?;
        change_list(document, |listed| {
            let before = listed.len();
            listed.retain(|entry| written_id(entry) != Some(id));
            if listed.len() == before {
                return Err(format!("“{id}” isn't a model described here"));
            }
            Ok(())
        })
    })
}

/// The id of an entry as it is in its file, read as the list reads it: without the spaces a hand edit left around it.
fn written_id(entry: &Value) -> Option<&str> {
    entry.get("id")?.as_str().map(str::trim)
}

/// Changes the document's `claude.models`, keeping the rest of it; an emptied list leaves no key.
fn change_list(
    document: &mut Value,
    change: impl FnOnce(&mut Vec<Value>) -> Result<(), String>,
) -> Result<(), String> {
    let root = document
        .as_object_mut()
        .ok_or("config is not a JSON object")?;
    let claude = root
        .entry("claude")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or("\"claude\" is not an object in config")?;
    let mut listed = match claude.remove(KEY) {
        Some(Value::Array(listed)) => listed,
        _ => vec![],
    };
    change(&mut listed)?;
    if !listed.is_empty() {
        claude.insert(KEY.into(), Value::Array(listed));
    }
    if claude.is_empty() {
        root.remove("claude");
    }
    Ok(())
}

fn scope_file(global_config: &Path, profile: Option<&str>) -> PathBuf {
    profile.map_or_else(|| global_config.to_path_buf(), config::profile_config_path)
}

fn entries_in(config_path: &Path) -> Result<Vec<ModelEntry>, String> {
    entries_of(config::read_config_opt(config_path)?.as_ref(), config_path)
}

/// The entries of `config_path`'s document, read as [`entries_in`] reads them.
fn entries_of(document: Option<&Value>, config_path: &Path) -> Result<Vec<ModelEntry>, String> {
    let Some(listed) = document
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
            return Err(bad(Problem::Duplicate(entry.id).in_file("", index + 1)));
        }
        entries.push(entry);
    }
    Ok(entries)
}

/// The entry `listed`, the `position`th of its file (from 1), which is how one with no id is named.
fn entry(listed: &Value, position: usize) -> Result<ModelEntry, String> {
    if !listed.is_object() {
        return Err(format!(
            "entry {position} isn't a model (an object with an id)"
        ));
    }
    // A value that isn't text is as good as missing.
    let text = |key: &str| {
        listed
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let id = text("id");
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
            .ok_or_else(|| format!("“{}” has an answers-as that isn't a model name", id.trim()))?,
        Some(_) => {
            return Err(format!(
                "“{}” has an answers-as that isn't a list of model names",
                id.trim()
            ))
        }
    };
    check(&Draft {
        name: text("name"),
        family: text("family"),
        version: text("version"),
        answers_as,
        id: id.clone(),
    })
    .map_err(|problem| problem.in_file(id.trim(), position))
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
                version_text: "2.1".into(),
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
                "claude.models in {}: “example.eta-1” has no name",
                f.profile.join("config.json").display()
            )
        );
        // The global scope doesn't read the profile's file.
        assert!(model_entries(&f.global, None).is_ok());
    }

    fn draft(id: &str, name: &str, family: &str, version: &str, answers_as: &[&str]) -> Draft {
        Draft {
            id: id.into(),
            name: name.into(),
            family: family.into(),
            version: version.into(),
            answers_as: answers_as.iter().map(|name| (*name).to_owned()).collect(),
        }
    }

    fn read(path: &Path) -> Value {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn a_draft_is_refused_at_its_first_bad_field_with_what_that_field_says() {
        let refused = |draft: Draft| {
            let problem = check(&draft).unwrap_err();
            (problem.field(), problem.message())
        };
        let good = draft(
            "example.zeta-2[1m]",
            "Zeta 2",
            "zeta",
            "2.0",
            &[" zeta-2-serving-v1 ", "  "],
        );
        let entry = check(&good).unwrap();
        assert_eq!(entry.version, (2, 0));
        assert_eq!(entry.version_text, "2.0", "kept as typed");
        assert_eq!(
            entry.answers_as,
            ["zeta-2-serving-v1"],
            "blank names are left out"
        );
        assert_eq!(
            refused(Draft {
                id: " ".into(),
                name: String::new(),
                ..good.clone()
            }),
            (Field::Id, "A model needs its ID".into()),
            "the first field wrong, in the fields' order"
        );
        assert_eq!(
            refused(Draft {
                name: String::new(),
                ..good.clone()
            }),
            (Field::Name, "A model needs a name".into())
        );
        assert_eq!(
            refused(Draft {
                family: " ".into(),
                ..good.clone()
            }),
            (Field::Family, "A model needs a family".into())
        );
        assert_eq!(
            refused(Draft {
                version: String::new(),
                ..good.clone()
            }),
            (Field::Version, "A model needs a version".into())
        );
        assert_eq!(
            refused(Draft {
                version: "two".into(),
                ..good
            }),
            (
                Field::Version,
                "“two” isn't a version such as 2 or 2.1".into()
            )
        );
    }

    #[test]
    fn an_id_another_entry_of_the_same_file_has_is_refused_as_typed_except_the_edited_entrys_own() {
        let f = files(
            json!({"claude": {"models": [zeta()]}}),
            json!({"claude": {"models": [{"id": "example.eta-1", "name": "Eta", "family": "eta", "version": "1"}]}}),
        );
        let zeta = draft("example.zeta-2[1m]", "Zeta", "zeta", "2", &[]);
        let problem = check_in_scope(&f.global, None, None, &zeta).unwrap_err();
        assert_eq!(
            (problem.field(), problem.message()),
            (Field::Id, "Another model here already has this ID".into())
        );
        // Refused at the ID, before the fields after it are filled in.
        let only_id = Draft {
            id: "example.zeta-2[1m]".into(),
            ..Draft::default()
        };
        assert_eq!(
            check_in_scope(&f.global, None, None, &only_id)
                .unwrap_err()
                .field(),
            Field::Id
        );
        // The entry being edited keeps its id.
        assert!(check_in_scope(&f.global, None, Some("example.zeta-2[1m]"), &zeta).is_ok());
        // A profile's entry may have the id of a User Defaults one: it replaces it.
        assert!(check_in_scope(&f.global, f.profile.to_str(), None, &zeta).is_ok());
        // Renaming a profile's entry onto another of the profile's is refused.
        let eta = draft("example.eta-1", "Eta", "eta", "1", &[]);
        assert!(
            check_in_scope(&f.global, f.profile.to_str(), Some("example.other"), &eta).is_err()
        );
    }

    #[test]
    fn an_entry_is_written_in_its_place_or_after_the_others_and_the_rest_of_the_file_is_kept() {
        let f = files(
            json!({"profiles": ["/p"], "claude": {"effort": "max", "models": [zeta(), {"id": "example.eta-1", "name": "Eta", "family": "eta", "version": "1"}]}}),
            json!({"name": "p"}),
        );
        // Edited in place, its id changed with it, the version as typed.
        write_entry(
            &f.global,
            None,
            Some("example.zeta-2[1m]"),
            &draft(
                "example.zeta-2",
                "Zeta Two",
                "zeta",
                "2.0",
                &["zeta-serving", ""],
            ),
        )
        .unwrap();
        write_entry(
            &f.global,
            None,
            None,
            &draft("example.theta-3", "Theta", "theta", "3", &[]),
        )
        .unwrap();
        let written = read(&f.global);
        assert_eq!(
            written["claude"]["models"],
            json!([
                {"id": "example.zeta-2", "name": "Zeta Two", "family": "zeta", "version": "2.0", "answers-as": ["zeta-serving"]},
                {"id": "example.eta-1", "name": "Eta", "family": "eta", "version": "1"},
                {"id": "example.theta-3", "name": "Theta", "family": "theta", "version": "3"},
            ])
        );
        assert_eq!(written["claude"]["effort"], "max");
        assert_eq!(written["profiles"], json!(["/p"]));

        // Refused drafts write nothing.
        let before = std::fs::read_to_string(&f.global).unwrap();
        assert_eq!(
            write_entry(
                &f.global,
                None,
                None,
                &draft("example.eta-1", "Again", "eta", "1", &[])
            ),
            Err("Another model here already has this ID".into())
        );
        assert_eq!(
            write_entry(
                &f.global,
                None,
                None,
                &draft("example.new", "New", "eta", "one", &[])
            ),
            Err("“one” isn't a version such as 2 or 2.1".into())
        );
        assert_eq!(std::fs::read_to_string(&f.global).unwrap(), before);
    }

    #[test]
    fn a_profiles_page_lists_where_each_entry_is_written_and_its_edits_stay_in_the_profile() {
        let f = files(
            json!({"claude": {"models": [zeta(), {"id": "example.eta-1", "name": "Eta", "family": "eta", "version": "1"}]}}),
            json!({"name": "p"}),
        );
        let profile = f.profile.to_str();
        let listed = |profile: Option<&str>| {
            read_scope(&f.global, profile)
                .unwrap()
                .into_iter()
                .map(|scoped| (scoped.entry.id, scoped.entry.name, scoped.from))
                .collect::<Vec<_>>()
        };
        let row = |id: &str, name: &str, from| (id.to_owned(), name.to_owned(), from);
        assert_eq!(
            listed(profile),
            [
                row("example.zeta-2[1m]", "Zeta 2", From::Global),
                row("example.eta-1", "Eta", From::Global)
            ]
        );
        // Editing a User Defaults entry on the profile's page makes the profile's own, which replaces it whole.
        write_entry(
            &f.global,
            profile,
            None,
            &draft("example.zeta-2[1m]", "Zeta (work)", "zeta", "2", &[]),
        )
        .unwrap();
        write_entry(
            &f.global,
            profile,
            None,
            &draft("example.theta-3", "Theta", "theta", "3", &[]),
        )
        .unwrap();
        assert_eq!(
            listed(profile),
            [
                row(
                    "example.zeta-2[1m]",
                    "Zeta (work)",
                    From::HereReplacingGlobal
                ),
                row("example.eta-1", "Eta", From::Global),
                row("example.theta-3", "Theta", From::Here),
            ]
        );
        assert_eq!(
            read(&f.global)["claude"]["models"]
                .as_array()
                .unwrap()
                .len(),
            2,
            "the User Defaults are untouched"
        );
        assert_eq!(
            listed(None)[0],
            row("example.zeta-2[1m]", "Zeta 2", From::Here)
        );

        // Renaming the profile's replacement brings the User Defaults entry back as a row of its own.
        write_entry(
            &f.global,
            profile,
            Some("example.zeta-2[1m]"),
            &draft("example.zeta-2-work", "Zeta (work)", "zeta", "2", &[]),
        )
        .unwrap();
        assert_eq!(
            listed(profile),
            [
                row("example.zeta-2[1m]", "Zeta 2", From::Global),
                row("example.eta-1", "Eta", From::Global),
                row("example.zeta-2-work", "Zeta (work)", From::Here),
                row("example.theta-3", "Theta", From::Here),
            ]
        );
    }

    #[test]
    fn removing_a_profiles_entry_brings_the_user_defaults_one_back_and_the_last_one_leaves_no_key()
    {
        let f = files(
            json!({"claude": {"models": [zeta()]}}),
            json!({"name": "p", "claude": {"models": [{"id": "example.zeta-2[1m]", "name": "Zeta (work)", "family": "zeta", "version": "2"}]}}),
        );
        let profile = f.profile.to_str();
        remove_entry(&f.global, profile, "example.zeta-2[1m]").unwrap();
        assert_eq!(read(&f.profile.join("config.json")), json!({"name": "p"}));
        let back = read_scope(&f.global, profile).unwrap();
        assert_eq!(
            (back[0].entry.name.as_str(), back[0].from),
            ("Zeta 2", From::Global)
        );
        // The User Defaults' entry isn't the profile's to remove.
        assert_eq!(
            remove_entry(&f.global, profile, "example.zeta-2[1m]"),
            Err("“example.zeta-2[1m]” isn't a model described here".into())
        );
        remove_entry(&f.global, None, "example.zeta-2[1m]").unwrap();
        assert_eq!(read(&f.global), json!({}));
    }

    // The list reads an id without the spaces around it, so an entry written by hand with some is found by the id it
    // is listed under.
    #[test]
    fn an_entry_whose_id_was_written_with_spaces_around_it_is_edited_and_removed_by_the_id_it_lists_under(
    ) {
        let f = files(
            json!({"claude": {"models": [{"id": " example.zeta-2 ", "name": "Zeta", "family": "zeta", "version": "2"}]}}),
            json!({}),
        );
        assert_eq!(
            model_entries(&f.global, None).unwrap()[0].id,
            "example.zeta-2"
        );
        write_entry(
            &f.global,
            None,
            Some("example.zeta-2"),
            &draft("example.zeta-2", "Zeta Two", "zeta", "2", &[]),
        )
        .unwrap();
        assert_eq!(
            read(&f.global)["claude"]["models"],
            json!([{"id": "example.zeta-2", "name": "Zeta Two", "family": "zeta", "version": "2"}])
        );
        std::fs::write(&f.global, r#"{"claude": {"models": [{"id": " example.zeta-2 ", "name": "Zeta", "family": "zeta", "version": "2"}]}}"#).unwrap();
        remove_entry(&f.global, None, "example.zeta-2").unwrap();
        assert_eq!(read(&f.global), json!({}));
    }

    #[test]
    fn a_list_that_cannot_be_read_is_not_written_around() {
        let f = files(
            json!({"claude": {"models": [{"id": "example.eta-1"}]}}),
            json!({}),
        );
        let before = std::fs::read_to_string(&f.global).unwrap();
        let error = write_entry(
            &f.global,
            None,
            None,
            &draft("example.new", "New", "eta", "1", &[]),
        )
        .unwrap_err();
        assert!(error.ends_with("“example.eta-1” has no name"), "{error}");
        assert!(remove_entry(&f.global, None, "example.eta-1").is_err());
        assert_eq!(std::fs::read_to_string(&f.global).unwrap(), before);
    }
}
