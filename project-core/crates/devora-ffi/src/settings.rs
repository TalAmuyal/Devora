//! The Settings Hub's config settings (`devora_core::config`, `CONFIG_FIELDS`) across the boundary, at either scope: the User Defaults (the global config) or a profile's.

use std::collections::HashMap;

use devora_core::config;
use serde_json::Value;

use crate::{CoreError, DevoraCore};

/// Editable config values. Numeric fields use text here and typed JSON in config.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum ConfigValue {
    Text { value: String },
    Bool { value: bool },
}

impl ConfigValue {
    fn from_json(value: Value) -> Option<Self> {
        match value {
            Value::String(value) => Some(Self::Text { value }),
            Value::Bool(value) => Some(Self::Bool { value }),
            Value::Number(value) => Some(Self::Text {
                value: value.to_string(),
            }),
            _ => None,
        }
    }
}

/// One scope's config settings, by dot-path key (`terminal.default-app`, `task-tracker.asana.project-id`, …).
#[derive(Debug, PartialEq, uniffi::Record)]
pub struct ConfigSettings {
    /// The values this scope stores; a key it doesn't store inherits ("Default").
    pub stored: HashMap<String, ConfigValue>,
    /// Every key's effective value, profile → User Defaults → Devora's built-in; nil when none applies, as for a default Debi owns.
    pub resolved: HashMap<String, Option<ConfigValue>>,
}

/// The app's Appearance, from the User Defaults (`devora_core::appearance`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Appearance {
    /// The system's.
    Automatic,
    Light,
    Dark,
}

impl From<devora_core::appearance::Appearance> for Appearance {
    fn from(appearance: devora_core::appearance::Appearance) -> Self {
        use devora_core::appearance::Appearance as Stored;
        match appearance {
            Stored::Automatic => Self::Automatic,
            Stored::Light => Self::Light,
            Stored::Dark => Self::Dark,
        }
    }
}

/// The terminals' palette, from the User Defaults (`devora_core::terminal_palette`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TerminalPaletteName {
    Selenized,
    Catppuccin,
    Gruvbox,
}

impl From<devora_core::terminal_palette::TerminalPalette> for TerminalPaletteName {
    fn from(palette: devora_core::terminal_palette::TerminalPalette) -> Self {
        use devora_core::terminal_palette::TerminalPalette as Stored;
        match palette {
            Stored::Selenized => Self::Selenized,
            Stored::Catppuccin => Self::Catppuccin,
            Stored::Gruvbox => Self::Gruvbox,
        }
    }
}

#[uniffi::export]
impl DevoraCore {
    /// The terminals' palette; a value it doesn't know reads as Selenized.
    pub fn terminal_palette(&self) -> Result<TerminalPaletteName, CoreError> {
        Ok(devora_core::terminal_palette::TerminalPalette::read(&self.config_path)?.into())
    }

    /// The app's Appearance; a value it doesn't know reads as Automatic.
    pub fn appearance(&self) -> Result<Appearance, CoreError> {
        Ok(devora_core::appearance::Appearance::read(&self.config_path)?.into())
    }

    /// The config settings of a profile, or of the User Defaults without one.
    pub fn get_config_settings(
        &self,
        profile_path: Option<String>,
    ) -> Result<ConfigSettings, CoreError> {
        let mut response =
            config::read_config_settings_in(&self.config_path, profile_path.as_deref())?;
        if profile_path.is_none()
            && response
                .resolved
                .get("repo-update.enabled")
                .is_none_or(|v| v.is_null())
        {
            response.resolved.insert(
                "repo-update.enabled".into(),
                Value::Bool(
                    devora_core::repo_update_config::AppKind::Sapphire.enabled_by_default(),
                ),
            );
        }
        Ok(ConfigSettings {
            stored: response
                .stored
                .into_iter()
                .filter_map(|(key, value)| Some((key, ConfigValue::from_json(value)?)))
                .collect(),
            resolved: response
                .resolved
                .into_iter()
                .map(|(key, value)| (key, ConfigValue::from_json(value)))
                .collect(),
        })
    }

    /// Stores `value` for `key` in a profile's config, or in the User Defaults without one, keeping the other keys; a nil `value` removes the key, so that the scope inherits it.
    /// A boolean setting takes `"true"` or `"false"`; a text setting can't be blank, while the task tracker's provider takes `""` for none.
    pub fn set_config_setting(
        &self,
        profile_path: Option<String>,
        key: String,
        value: Option<String>,
    ) -> Result<(), CoreError> {
        let state = if value.is_some() { "value" } else { "default" };
        config::write_config_setting_in(
            &self.config_path,
            profile_path.as_deref(),
            &key,
            state,
            value.as_deref(),
        )?;
        if key == devora_core::config::ARTIFACT_WATCH_KEY {
            self.artifact_watch_woke()?;
        }
        if devora_core::repo_update_config::is_key(&key) {
            let settings = devora_core::repo_update_config::Settings::read(
                &self.config_path,
                devora_core::repo_update_config::AppKind::Sapphire,
            )?;
            if let Some(updater) = &*self.updater.lock().unwrap_or_else(|e| e.into_inner()) {
                updater.configure(settings);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;
    use std::sync::Arc;

    fn text(value: &str) -> ConfigValue {
        ConfigValue::Text {
            value: value.into(),
        }
    }

    /// A global config and a profile, `work`, under `root`.
    fn core(root: &Path) -> (Arc<DevoraCore>, String) {
        let config = root.join("config.json");
        fs::write(&config, r#"{"profiles": []}"#).unwrap();
        let profile = root.join("work");
        fs::create_dir(&profile).unwrap();
        fs::write(profile.join("config.json"), r#"{"name": "work"}"#).unwrap();
        let core = DevoraCore::new(
            Some(config.to_string_lossy().into_owned()),
            None,
            crate::log::test_log(),
        )
        .unwrap();
        (core, profile.to_string_lossy().into_owned())
    }

    fn read(path: &Path) -> Value {
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn a_profile_value_overrides_the_user_default_and_removing_it_inherits_again() {
        let tmp = tempfile::tempdir().unwrap();
        let (core, profile) = core(tmp.path());
        let key = "terminal.default-app".to_string();

        core.set_config_setting(None, key.clone(), Some("nvim".into()))
            .unwrap();
        core.set_config_setting(Some(profile.clone()), key.clone(), Some("hx".into()))
            .unwrap();
        let overridden = core.get_config_settings(Some(profile.clone())).unwrap();
        core.set_config_setting(Some(profile.clone()), key.clone(), None)
            .unwrap();
        let inherited = core.get_config_settings(Some(profile.clone())).unwrap();

        assert_eq!(overridden.stored.get(&key), Some(&text("hx")));
        assert_eq!(overridden.resolved.get(&key), Some(&Some(text("hx"))));
        assert_eq!(inherited.stored.get(&key), None);
        assert_eq!(inherited.resolved.get(&key), Some(&Some(text("nvim"))));
        assert_eq!(
            read(&tmp.path().join("work/config.json")),
            serde_json::json!({"name": "work"})
        );
        assert_eq!(
            read(&tmp.path().join("config.json")),
            serde_json::json!({"profiles": [], "terminal": {"default-app": "nvim"}})
        );
    }

    #[test]
    fn reads_booleans_built_in_defaults_and_unresolved_keys() {
        let tmp = tempfile::tempdir().unwrap();
        let (core, _) = core(tmp.path());

        core.set_config_setting(None, "pr.auto-merge".into(), Some("false".into()))
            .unwrap();
        let settings = core.get_config_settings(None).unwrap();

        assert_eq!(
            settings.stored.get("pr.auto-merge"),
            Some(&ConfigValue::Bool { value: false })
        );
        assert_eq!(
            settings.resolved.get("terminal.git-shortcuts"),
            Some(&Some(ConfigValue::Bool { value: true }))
        );
        assert_eq!(settings.resolved.get("prepare-command"), Some(&None));
    }

    #[test]
    fn a_fragment_keeps_its_whitespace_and_the_provider_takes_none() {
        let tmp = tempfile::tempdir().unwrap();
        let (core, profile) = core(tmp.path());

        core.set_config_setting(
            Some(profile.clone()),
            "pr.title-prefix".into(),
            Some("[ENG] ".into()),
        )
        .unwrap();
        core.set_config_setting(
            Some(profile.clone()),
            "task-tracker.provider".into(),
            Some(String::new()),
        )
        .unwrap();
        let settings = core.get_config_settings(Some(profile)).unwrap();

        assert_eq!(
            settings.stored.get("pr.title-prefix"),
            Some(&text("[ENG] "))
        );
        assert_eq!(
            settings.stored.get("task-tracker.provider"),
            Some(&text(""))
        );
    }

    #[test]
    fn rejects_a_blank_text_value_and_an_unknown_key() {
        let tmp = tempfile::tempdir().unwrap();
        let (core, _) = core(tmp.path());

        let blank = core.set_config_setting(None, "prepare-command".into(), Some("  ".into()));
        let unknown = core.set_config_setting(None, "no.such-key".into(), Some("x".into()));

        assert!(blank.is_err());
        assert_eq!(
            unknown.unwrap_err().to_string(),
            "unknown config key: no.such-key"
        );
    }
    #[test]
    fn updater_settings_keep_sapphire_defaults_global_scope_and_numeric_storage() {
        let root = tempfile::tempdir().unwrap();
        let (core, profile) = core(root.path());
        let settings = core.get_config_settings(None).unwrap();
        assert_eq!(
            settings.resolved.get("repo-update.enabled"),
            Some(&Some(ConfigValue::Bool { value: true }))
        );
        assert_eq!(
            settings.resolved.get("repo-update.interval-minutes"),
            Some(&Some(text("60")))
        );
        core.set_config_setting(None, "repo-update.enabled".into(), Some("false".into()))
            .unwrap();
        core.set_config_setting(
            None,
            "repo-update.interval-minutes".into(),
            Some("15".into()),
        )
        .unwrap();
        assert_eq!(
            read(&root.path().join("config.json"))["repo-update"]["interval-minutes"],
            15
        );
        assert!(core
            .set_config_setting(
                Some(profile),
                "repo-update.enabled".into(),
                Some("true".into())
            )
            .is_err());
        core.clone().start_repo_updates().unwrap();
        core.clone().start_repo_updates().unwrap();
        core.clone().run_repo_updates().unwrap();
        core.shutdown_repo_updates().unwrap();
    }
}
