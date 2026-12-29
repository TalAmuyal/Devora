//! Agent creation inputs, resolved per key from global then profile config.
//! Relative template-file paths are anchored at the config file defining them.
//!
//! Inputs are keyed by template placeholder.
//! `intro` and `custom-sections` fill `intro` and `custom.sections`, and win over the same placeholder in `inputs`; `inputs` holds any other placeholder.
//!
//! The first template's `inputs.role.details` and `user-details` are read, never rewritten: a file with neither `intro` nor `inputs.intro` has the intro they compose (`intro`), `user-details` still fills a custom template's `user.details`, and saving the intro to a file removes them, and its `inputs.intro`, from it.
use crate::config::{expand_tilde, read_json_file};
use crate::doc::ConfigDoc;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub mod bases;
mod inventory;
pub mod sections;
pub mod settings;
pub mod templates;

pub const DEFAULT_COMPACT_THRESHOLD: u8 = 40;

/// The percentages an agent is compacted at: above 90 there's no room left for the sweep turn before the context is full, and 10 is a minimal floor.
/// Every setter refuses a value outside it.
pub const COMPACT_THRESHOLD_RANGE: std::ops::RangeInclusive<u8> = 10..=90;

/// Why a threshold isn't taken: outside the range, or never a valid percentage.
pub const COMPACT_THRESHOLD_REFUSED: &str =
    "agent.compact-threshold must be a whole percentage from 10 to 90";

/// What a stored threshold is used as.
/// Thresholds were 1 to 100 before the range: one of those is used as the nearest percentage in the range, without rewriting what stores it; any other value was never valid, so it's refused.
pub fn limit_compact_threshold(stored: u64) -> Result<u8, &'static str> {
    (1..=100)
        .contains(&stored)
        .then(|| {
            (stored as u8).clamp(
                *COMPACT_THRESHOLD_RANGE.start(),
                *COMPACT_THRESHOLD_RANGE.end(),
            )
        })
        .ok_or(COMPACT_THRESHOLD_REFUSED)
}

/// The shared template-placeholder and free-form input key grammar.
pub fn valid_placeholder_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'_')
}

/// The named keys of the `agent` section and the placeholders they fill.
const NAMED: [(&str, &str); 2] = [("intro", "intro"), ("custom-sections", "custom.sections")];

/// Which config file an input came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Global,
    Profile,
}

#[derive(Debug, Clone, Default)]
pub struct AgentConfig {
    pub template_file: Option<PathBuf>,
    /// The config that set `template_file`.
    pub template_file_scope: Option<Scope>,
    /// `template`: the template a new agent uses unless its form picks another, as a template names one
    /// (`templates`, "built-in/Devora"), with the config that set it; `None` for the default built-in one.
    pub template: Option<(String, Scope)>,
    /// `compact-threshold`: the share of the context window, in percent, at which
    /// Devora sweeps and compacts (ADR-012); `None` for the default.
    pub compact_threshold: Option<u8>,
    /// Template inputs by placeholder, each with the config that set it.
    pub inputs: BTreeMap<String, (String, Scope)>,
}

pub fn read(global: &Path, profile: &Path) -> Result<AgentConfig, String> {
    resolve(&sections(global, Some(profile))?)
}

/// The global config file's own values, as no profile overrides them.
pub fn read_global(global: &Path) -> Result<AgentConfig, String> {
    resolve(&sections(global, None)?)
}

type ConfigSection = (PathBuf, Scope, Map<String, Value>);

fn sections(global: &Path, profile: Option<&Path>) -> Result<Vec<ConfigSection>, String> {
    let mut files = vec![(global.to_path_buf(), Scope::Global)];
    if let Some(profile) = profile {
        files.push((profile.join("config.json"), Scope::Profile));
    }
    let mut result = Vec::new();
    for (file, scope) in files {
        if let Some(section) = section(&file)? {
            result.push((file, scope, section));
        }
    }
    Ok(result)
}

fn resolve(sections: &[ConfigSection]) -> Result<AgentConfig, String> {
    let mut config = AgentConfig::default();
    for (file, scope, section) in sections {
        let scope = *scope;
        match section.get("inputs") {
            None => {}
            Some(Value::Null) => config
                .inputs
                .retain(|key, _| NAMED.iter().any(|(_, placeholder)| placeholder == key)),
            Some(Value::Object(inputs)) => {
                for (key, value) in inputs {
                    if NAMED.iter().any(|(_, placeholder)| placeholder == key) {
                        continue;
                    }
                    set(&mut config.inputs, key, value, scope)
                        .map_err(|e| format!("agent.inputs.{key} {e}"))?;
                }
            }
            Some(_) => return Err("agent.inputs must be an object".into()),
        }
        for (name, placeholder) in NAMED {
            let value = match name {
                "intro" => intro(section),
                _ => section.get(name).cloned(),
            };
            if let Some(value) = value {
                set(&mut config.inputs, placeholder, &value, scope)
                    .map_err(|e| format!("agent.{name} {e}"))?;
            }
        }
        // A custom template from before the intro may still have the placeholder the user's details filled.
        if let Some(value) = section.get("user-details") {
            set(&mut config.inputs, "user.details", value, scope)
                .map_err(|e| format!("agent.user-details {e}"))?;
        }
        match section.get("compact-threshold") {
            None => {}
            Some(Value::Null) => config.compact_threshold = None,
            Some(value) => {
                let stored = value.as_u64().ok_or(COMPACT_THRESHOLD_REFUSED)?;
                config.compact_threshold = Some(limit_compact_threshold(stored)?);
            }
        }
        match section.get("template-file") {
            None | Some(Value::Null) => {}
            Some(Value::String(text)) => {
                let path = PathBuf::from(expand_tilde(text)?);
                config.template_file = Some(if path.is_absolute() {
                    path
                } else {
                    file.parent().unwrap_or(Path::new(".")).join(path)
                });
            }
            Some(_) => return Err("agent.template-file must be a path string".into()),
        }
        if matches!(section.get("template-file"), Some(Value::String(_))) {
            config.template_file_scope = Some(scope);
        }
        match section.get("template") {
            None | Some(Value::Null) => {}
            Some(Value::String(name)) => config.template = Some((name.clone(), scope)),
            Some(_) => return Err("agent.template must be a template's name".into()),
        }
    }
    Ok(config)
}

/// The intro the first template's role details and user details make: the role's, then the user's, a blank line between and an empty one skipped.
/// A config file's (`intro`) and a creation form stored before the intro both use it.
pub fn compose_intro(role_details: Option<&str>, user_details: Option<&str>) -> String {
    [role_details, user_details]
        .into_iter()
        .flatten()
        .filter(|text| !text.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// What one file sets the intro to: its `intro`, else its `inputs.intro` (which a custom template could use before the
/// intro was named), else what its first-template keys compose ([`compose_intro`]), a JSON `null` when every one it
/// has is one.
fn intro(section: &Map<String, Value>) -> Option<Value> {
    let input = section.get("inputs").and_then(|inputs| inputs.get("intro"));
    if let Some(intro) = section.get("intro").or(input) {
        return Some(intro.clone());
    }
    let role_details = section
        .get("inputs")
        .and_then(|inputs| inputs.get("role.details"));
    let user_details = section.get("user-details");
    if role_details.is_none() && user_details.is_none() {
        return None;
    }
    if [role_details, user_details]
        .into_iter()
        .flatten()
        .all(Value::is_null)
    {
        return Some(Value::Null);
    }
    Some(Value::from(compose_intro(
        role_details.and_then(Value::as_str),
        user_details.and_then(Value::as_str),
    )))
}

/// Removes the first template's intro keys from a file the intro is saved to, so they can't come back behind it.
fn drop_legacy_intro(section: &mut Map<String, Value>) {
    section.remove("user-details");
    if let Some(Value::Object(inputs)) = section.get_mut("inputs") {
        inputs.remove("role.details");
        inputs.remove("intro");
        if inputs.is_empty() {
            section.remove("inputs");
        }
    }
}

/// Saves one template input to a config file, as editing it in the Settings Hub would.
pub fn write(file: &Path, placeholder: &str, value: &str) -> Result<(), String> {
    ConfigDoc::edit(file, |document, _| {
        let root = document
            .as_object_mut()
            .ok_or("config is not a JSON object")?;
        let section = root
            .entry("agent")
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or("agent config must be an object")?;
        let value = Value::String(value.into());
        match NAMED.iter().find(|(_, key)| *key == placeholder) {
            Some((name, _)) => {
                if *name == "intro" {
                    drop_legacy_intro(section);
                }
                section.insert((*name).into(), value);
            }
            None => {
                section
                    .entry("inputs")
                    .or_insert_with(|| Value::Object(Map::new()))
                    .as_object_mut()
                    .ok_or("agent.inputs must be an object")?
                    .insert(placeholder.into(), value);
            }
        }
        Ok(())
    })
}

/// Replaces a config file's `agent.template-file` with `agent.template` naming `template` (Template v2's migration);
/// nothing when the file has no template file.
pub fn replace_template_file(file: &Path, template: &str) -> Result<(), String> {
    let Some(section) = section(file)? else {
        return Ok(());
    };
    if !section.contains_key("template-file") {
        return Ok(());
    }
    ConfigDoc::edit(file, |document, _| {
        let Some(section) = document.get_mut("agent").and_then(Value::as_object_mut) else {
            return Ok(());
        };
        section.remove("template-file");
        section.insert("template".into(), Value::String(template.into()));
        Ok(())
    })
}

/// What a config file's own `agent.template` says, not what it resolves to with the others.
pub fn template_of(file: &Path) -> Result<Option<String>, String> {
    Ok(section(file)?.and_then(|section| section.get("template")?.as_str().map(str::to_owned)))
}

/// Rewrites a config file's `agent.template` to what `renamed` gives for it (a template's rename); nothing when the file
/// names no template or `renamed` gives none.
pub fn rename_template(
    file: &Path,
    renamed: impl Fn(&str) -> Option<String>,
) -> Result<(), String> {
    let Some(section) = section(file)? else {
        return Ok(());
    };
    if section
        .get("template")
        .and_then(Value::as_str)
        .and_then(&renamed)
        .is_none()
    {
        return Ok(());
    }
    ConfigDoc::edit(file, |document, _| {
        let Some(section) = document.get_mut("agent").and_then(Value::as_object_mut) else {
            return Ok(());
        };
        if let Some(to) = section
            .get("template")
            .and_then(Value::as_str)
            .and_then(&renamed)
        {
            section.insert("template".into(), Value::String(to));
        }
        Ok(())
    })
}

/// Removes the intro and the custom sections from a config file, once they are inventory entries (`sections`); a file
/// without them is left as it is. The first template's role and user details stay, since a custom template may still
/// name `user.details`.
pub fn remove_intro_and_sections(file: &Path) -> Result<(), String> {
    let Some(section) = section(file)? else {
        return Ok(());
    };
    let inputs = section.get("inputs").and_then(Value::as_object);
    let has = |key: &str| section.contains_key(key);
    let has_input = |key: &str| inputs.is_some_and(|inputs| inputs.contains_key(key));
    if !(has("intro")
        || has("custom-sections")
        || has_input("intro")
        || has_input("custom.sections"))
    {
        return Ok(());
    }
    ConfigDoc::edit(file, |document, _| {
        let Some(section) = document.get_mut("agent").and_then(Value::as_object_mut) else {
            return Ok(());
        };
        section.remove("intro");
        section.remove("custom-sections");
        if let Some(Value::Object(inputs)) = section.get_mut("inputs") {
            inputs.remove("intro");
            inputs.remove("custom.sections");
            if inputs.is_empty() {
                section.remove("inputs");
            }
        }
        Ok(())
    })
}

/// Removes the role an agent no longer has from a config file, with an input named `agent.role`, which the role kept
/// from being read. One without the role isn't written: this runs at every start, and there such an input is one the
/// user defined since.
pub fn remove_role(file: &Path) -> Result<(), String> {
    if !section(file)?.is_some_and(|section| section.contains_key("role")) {
        return Ok(());
    }
    ConfigDoc::edit(file, |document, _| {
        if let Some(section) = document.get_mut("agent").and_then(Value::as_object_mut) {
            section.remove("role");
            if let Some(Value::Object(inputs)) = section.get_mut("inputs") {
                if inputs.remove("agent.role").is_some() && inputs.is_empty() {
                    section.remove("inputs");
                }
            }
            if section.is_empty() {
                document.as_object_mut().map(|root| root.remove("agent"));
            }
        }
        Ok(())
    })
}

fn section(file: &Path) -> Result<Option<Map<String, Value>>, String> {
    if !file.exists() {
        return Ok(None);
    }
    match read_json_file(file)?.get("agent") {
        None => Ok(None),
        Some(Value::Object(section)) => Ok(Some(section.clone())),
        Some(_) => Err("agent config must be an object".into()),
    }
}

/// A string sets the input and a JSON `null` clears what a lower scope set.
fn set(
    inputs: &mut BTreeMap<String, (String, Scope)>,
    key: &str,
    value: &Value,
    scope: Scope,
) -> Result<(), String> {
    match value {
        Value::Null => {
            inputs.remove(key);
        }
        Value::String(text) => {
            inputs.insert(key.into(), (text.clone(), scope));
        }
        _ => return Err("must be a string".into()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn profile_wins_per_key_null_clears_and_saving_targets_the_named_key_or_inputs() {
        let root = tempfile::tempdir().unwrap();
        let global = root.path().join("global.json");
        let profile = root.path().join("profile");
        std::fs::create_dir(&profile).unwrap();
        std::fs::write(
            &global,
            json!({"agent":{"custom-sections":"global sections","user-details":"global user","inputs":{"team":"core","custom.sections":"ignored"}}}).to_string(),
        )
        .unwrap();
        std::fs::write(
            profile.join("config.json"),
            json!({"agent":{"user-details":null,"inputs":{"team":"apps"}}}).to_string(),
        )
        .unwrap();
        let config = read(&global, &profile).unwrap();
        assert_eq!(
            config.inputs,
            BTreeMap::from([
                (
                    "custom.sections".into(),
                    ("global sections".into(), Scope::Global)
                ),
                ("team".into(), ("apps".into(), Scope::Profile)),
            ])
        );

        write(
            &profile.join("config.json"),
            "custom.sections",
            "profile sections",
        )
        .unwrap();
        write(&profile.join("config.json"), "repo.notes", "notes").unwrap();
        let saved = read_json_file(&profile.join("config.json")).unwrap();
        assert_eq!(saved["agent"]["custom-sections"], "profile sections");
        assert_eq!(saved["agent"]["inputs"]["repo.notes"], "notes");
        assert_eq!(saved["agent"]["inputs"]["team"], "apps");
        let config = read(&global, &profile).unwrap();
        assert_eq!(
            config.inputs["custom.sections"],
            ("profile sections".into(), Scope::Profile)
        );
    }

    #[test]
    fn removing_the_role_keeps_the_rest_and_writes_no_file_without_one() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("config.json");
        remove_role(&file).unwrap();
        assert!(!file.exists());

        std::fs::write(
            &file,
            json!({"other": 1, "agent": {"role": "a reviewer", "intro": "Hi.", "inputs": {"agent.role": "ignored", "team": "core"}}}).to_string(),
        )
        .unwrap();
        remove_role(&file).unwrap();
        assert_eq!(
            read_json_file(&file).unwrap(),
            json!({"other": 1, "agent": {"intro": "Hi.", "inputs": {"team": "core"}}})
        );

        write(&file, "agent.role", "a tester").unwrap();
        remove_role(&file).unwrap();
        assert_eq!(
            read_global(&file).unwrap().inputs["agent.role"],
            ("a tester".into(), Scope::Global),
            "one defined since stays at every later start"
        );

        std::fs::write(
            &file,
            json!({"agent": {"role": null, "inputs": {"agent.role": "ignored"}}}).to_string(),
        )
        .unwrap();
        remove_role(&file).unwrap();
        assert_eq!(read_json_file(&file).unwrap(), json!({}));

        for untouched in [r#"{"agent":{"intro":"x"}}"#, "{ broken"] {
            std::fs::write(&file, untouched).unwrap();
            assert_eq!(remove_role(&file).is_ok(), untouched != "{ broken");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), untouched);
        }
    }

    #[test]
    fn each_file_sets_the_intro_its_first_template_keys_compose_and_saving_it_removes_them() {
        let root = tempfile::tempdir().unwrap();
        let global = root.path().join("global.json");
        let profile = root.path().join("profile");
        std::fs::create_dir(&profile).unwrap();
        let profile_config = profile.join("config.json");
        let intro = |global_agent: Value, profile_agent: Value| {
            std::fs::write(&global, json!({ "agent": global_agent }).to_string()).unwrap();
            std::fs::write(
                &profile_config,
                json!({ "agent": profile_agent }).to_string(),
            )
            .unwrap();
            read(&global, &profile)
                .unwrap()
                .inputs
                .get("intro")
                .cloned()
        };
        assert_eq!(
            intro(
                json!({"user-details": "Tal"}),
                json!({"inputs": {"role.details": "Reviews PRs.", "team": "core"}, "user-details": " "})
            ),
            Some(("Reviews PRs.".into(), Scope::Profile)),
            "a file composes from its own keys, an empty one skipped"
        );
        assert_eq!(
            intro(
                json!({"intro": "Global intro."}),
                json!({"inputs": {"role.details": "Reviews PRs."}, "user-details": "Tal"})
            ),
            Some(("Reviews PRs.\n\nTal".into(), Scope::Profile)),
            "a profile's first-template keys win over a global intro"
        );
        assert_eq!(
            intro(
                json!({"user-details": "Tal"}),
                json!({"intro": "Profile intro.", "user-details": "ignored"})
            ),
            Some(("Profile intro.".into(), Scope::Profile)),
            "a file's intro wins over its own first-template keys"
        );
        assert_eq!(
            intro(
                json!({"user-details": "Tal"}),
                json!({"inputs": {"intro": "Template intro."}, "user-details": "Tal"})
            ),
            Some(("Template intro.".into(), Scope::Profile)),
            "an intro a custom template had as an input isn't composed over"
        );
        assert_eq!(
            intro(
                json!({"user-details": "Tal"}),
                json!({"user-details": null})
            ),
            None
        );
        let legacy = json!({"inputs": {"role.details": "Reviews PRs.", "intro": "Template intro.", "team": "core"}, "user-details": "Tal"});
        intro(json!({}), legacy.clone());
        assert_eq!(
            read(&global, &profile).unwrap().inputs["user.details"],
            ("Tal".into(), Scope::Profile),
            "a custom template's user.details is still filled"
        );
        assert_eq!(
            read_json_file(&profile_config).unwrap()["agent"],
            legacy,
            "reading rewrites nothing"
        );
        write(&profile_config, "intro", "New intro.").unwrap();
        assert_eq!(
            read_json_file(&profile_config).unwrap()["agent"],
            json!({"intro": "New intro.", "inputs": {"team": "core"}})
        );
    }

    #[test]
    fn the_compact_threshold_is_a_percentage_the_profile_can_override() {
        let root = tempfile::tempdir().unwrap();
        let global = root.path().join("global.json");
        let profile = root.path().join("profile");
        std::fs::create_dir(&profile).unwrap();
        std::fs::write(
            &global,
            json!({"agent":{"compact-threshold":70}}).to_string(),
        )
        .unwrap();
        assert_eq!(read(&global, &profile).unwrap().compact_threshold, Some(70));
        let profile_config = profile.join("config.json");
        std::fs::write(
            &profile_config,
            json!({"agent":{"compact-threshold":90}}).to_string(),
        )
        .unwrap();
        assert_eq!(read(&global, &profile).unwrap().compact_threshold, Some(90));
        for invalid in [
            json!(0),
            json!(-5),
            json!(101),
            json!(500),
            json!(80.5),
            json!("80"),
        ] {
            std::fs::write(
                &profile_config,
                json!({"agent":{"compact-threshold":invalid}}).to_string(),
            )
            .unwrap();
            assert_eq!(
                read(&global, &profile).err().as_deref(),
                Some(COMPACT_THRESHOLD_REFUSED),
                "{invalid} was never a valid threshold"
            );
        }
    }

    #[test]
    fn a_threshold_stored_before_the_range_is_used_as_its_nearest_limit_without_rewriting_it() {
        let root = tempfile::tempdir().unwrap();
        let global = root.path().join("global.json");
        let profile = root.path().join("profile");
        std::fs::create_dir(&profile).unwrap();
        for (stored, used) in [(1, 10), (3, 10), (10, 10), (90, 90), (95, 90), (100, 90)] {
            let text = json!({"agent":{"compact-threshold":stored}}).to_string();
            std::fs::write(&global, &text).unwrap();
            assert_eq!(
                read(&global, &profile).unwrap().compact_threshold,
                Some(used),
                "{stored}"
            );
            assert_eq!(
                std::fs::read_to_string(&global).unwrap(),
                text,
                "reading rewrites nothing"
            );
        }
    }
}
