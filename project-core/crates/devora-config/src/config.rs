//! Devora's configuration: the global config file (`~/.config/devora/config.json`, or `DEVORA_CONFIG_PATH`), per-profile config, and the settings resolved from them (Claude settings, config fields, the prepare-command, git shortcuts).

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use crate::doc::ConfigDoc;

fn home_dir() -> Result<PathBuf, String> {
    std::env::var("HOME")
        .map(PathBuf::from)
        .map_err(|_| "HOME environment variable not set".to_string())
}

pub fn expand_tilde(path: &str) -> Result<String, String> {
    if path == "~" {
        return Ok(home_dir()?.to_string_lossy().into_owned());
    }
    if let Some(rest) = path.strip_prefix("~/") {
        let home = home_dir()?;
        Ok(home.join(rest).to_string_lossy().into_owned())
    } else {
        Ok(path.to_string())
    }
}

pub fn global_config_path() -> Result<PathBuf, String> {
    if let Ok(override_path) = std::env::var("DEVORA_CONFIG_PATH") {
        return Ok(PathBuf::from(override_path));
    }
    let home = home_dir()?;
    Ok(home.join(".config/devora/config.json"))
}

pub fn read_json_file(path: &Path) -> Result<Value, String> {
    let content =
        fs::read_to_string(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    serde_json::from_str(&content).map_err(|e| format!("failed to parse {}: {e}", path.display()))
}

/// Replaces `path` atomically with `value`, pretty-printed. A config file is written through `ConfigDoc::edit` instead, under
/// the write guard; this is for the other JSON files (a task's `task.json`, the pause state).
pub fn write_pretty_json(path: &Path, value: &Value) -> Result<(), String> {
    let mut buf = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(b"    ");
    let mut serializer = serde_json::Serializer::with_formatter(&mut buf, formatter);
    value
        .serialize(&mut serializer)
        .map_err(|e| format!("failed to serialize {}: {e}", path.display()))?;
    // Follow an existing config symlink, as fs::write did, then replace its target atomically.
    let target = if fs::symlink_metadata(path)
        .is_ok_and(|metadata| metadata.file_type().is_symlink())
    {
        fs::canonicalize(path).map_err(|e| format!("failed to resolve {}: {e}", path.display()))?
    } else {
        path.to_path_buf()
    };
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| format!("failed to write {}: {e}", path.display()))?;
    if let Ok(metadata) = fs::metadata(&target) {
        temp.as_file()
            .set_permissions(metadata.permissions())
            .map_err(|e| format!("failed to write {}: {e}", path.display()))?;
    }
    temp.write_all(&buf)
        .map_err(|e| format!("failed to write {}: {e}", path.display()))?;
    temp.persist(&target)
        .map_err(|e| format!("failed to write {}: {}", path.display(), e.error))?;
    Ok(())
}

fn get_value_by_dot_path<'a>(root: &'a Value, dot_path: &str) -> Option<&'a Value> {
    let mut current = root;
    for key in dot_path.split('.') {
        current = current.get(key)?;
    }
    Some(current)
}

pub fn get_config_value(key: &str) -> Result<Option<Value>, String> {
    let config_path = global_config_path()?;
    if !config_path.exists() {
        return Ok(None);
    }

    let config = read_json_file(&config_path)?;
    // The config uses kebab-case keys, so convert dots to navigate
    Ok(get_value_by_dot_path(&config, key).cloned())
}

/// Resolves the session terminal app command (`terminal.default-app`, profile → user).
/// Returns `None` when unset at both scopes, which the caller treats as a bare login shell.
/// Routes through the same resolver as the Settings Hub so the displayed and the launched value cannot disagree.
pub fn get_default_app(profile_path: &str) -> Result<Option<String>, String> {
    let user_cfg = read_config_opt(&global_config_path()?)?;
    let profile_cfg = read_config_opt(&profile_config_path(profile_path))?;
    let spec = config_field("terminal.default-app")
        .expect("terminal.default-app is a registered config field");
    Ok(
        resolve_config(profile_cfg.as_ref(), user_cfg.as_ref(), spec)
            .and_then(|v| v.as_str().map(str::to_string)),
    )
}

/// Resolves the configured prepare-command (`prepare-command`, profile → user).
/// Returns `None` when unset at both scopes.
/// A malformed/unreadable config degrades to `None` (prepare is skipped) rather than failing workspace creation.
pub fn get_prepare_command(profile_path: Option<&str>) -> Option<String> {
    let user_cfg = global_config_path()
        .ok()
        .and_then(|p| read_config_lenient(&p));
    let profile_cfg = profile_path.and_then(|p| read_config_lenient(&profile_config_path(p)));
    let spec = config_field("prepare-command")?;
    resolve_config(profile_cfg.as_ref(), user_cfg.as_ref(), spec)
        .and_then(|v| v.as_str().map(str::to_string))
}

/// Whether Devora watches claude.ai artifacts for comments (`devora-core`'s `artifact_watch`), in the User Defaults.
pub const ARTIFACT_WATCH_KEY: &str = "artifact-watch.enabled";

/// Whether artifacts are watched: the User Defaults' setting, on unless turned off; a config that can't be read
/// leaves it on, as its default.
pub fn artifact_watch_enabled(global_config: &Path) -> bool {
    let user_cfg = read_config_lenient(global_config);
    config_field(ARTIFACT_WATCH_KEY)
        .and_then(|spec| resolve_config(None, user_cfg.as_ref(), spec))
        .and_then(|value| value.as_bool())
        .unwrap_or(true)
}

/// Devora's built-in default for `terminal.git-shortcuts`.
/// Shared with the Settings Hub registry so the displayed default and the PTY consumer below cannot drift.
pub const DEFAULT_GIT_SHORTCUTS: bool = true;

/// Resolves whether Debi git-shortcut command shims should be placed on the PATH of session shells.
/// Profile-level `terminal.git-shortcuts` wins, then global config, then defaults to `true` (feature enabled).
/// A malformed or unreadable config degrades to the default rather than failing PTY creation.
pub fn get_git_shortcuts_enabled(profile_path: Option<&str>) -> bool {
    if let Some(profile_path) = profile_path {
        let profile_config_path = Path::new(profile_path).join("config.json");
        if profile_config_path.exists() {
            if let Ok(profile_config) = read_json_file(&profile_config_path) {
                if let Some(val) = get_value_by_dot_path(&profile_config, "terminal.git-shortcuts")
                {
                    if let Some(b) = val.as_bool() {
                        return b;
                    }
                }
            }
        }
    }

    match get_config_value("terminal.git-shortcuts") {
        Ok(Some(val)) => val.as_bool().unwrap_or(DEFAULT_GIT_SHORTCUTS),
        _ => DEFAULT_GIT_SHORTCUTS,
    }
}

// ── Claude Code launch configuration (default model, model tiers, etc.) ──
//
// `ccc` launches Claude Code with various configurations.
// Each is resolved per key with the precedence profile → user → Devora default, where a level may hold an explicit string (a value), JSON `null` (= "None": impose nothing, so Claude Code falls back to its own default), or omit the key (fall through to the next level).
// The resolved values (`ClaudeLaunchSettings`) are read at each launch: by an agent's launch directly, and by `ccc` (`devora-agent`, run by `debi`), which reads the config at each run so that a change reaches the next run in an open terminal.
// A terminal exports only the model settings, as the `ANTHROPIC_*` variables Claude Code reads itself ([`claude_model_env`]).

/// One configurable Claude launch setting: its kebab-case config key (under the top-level `claude` object) and the Devora default value.
/// The model tiers have no Devora default: unset at every scope, their variable isn't exported, and Claude Code picks the model.
/// `none_allowed` is false for a setting Devora always needs a value of (the command): None is refused when written, and
/// a stored `null` falls through as if absent.
struct ClaudeSettingSpec {
    key: &'static str,
    default: Option<&'static str>,
    none_allowed: bool,
}

/// The command Devora runs as Claude Code when no level sets one.
pub const DEFAULT_CLAUDE_COMMAND: &str = "claude";

/// The effort `ccc` runs at when no level sets one, and the one an agent from before efforts were chosen at creation
/// falls back to when its profile sets none.
pub const DEFAULT_CLAUDE_EFFORT: &str = "medium";

const CLAUDE_SETTINGS: [ClaudeSettingSpec; 7] = [
    ClaudeSettingSpec {
        key: "opus-model",
        default: None,
        none_allowed: true,
    },
    ClaudeSettingSpec {
        key: "sonnet-model",
        default: None,
        none_allowed: true,
    },
    ClaudeSettingSpec {
        key: "haiku-model",
        default: None,
        none_allowed: true,
    },
    ClaudeSettingSpec {
        key: "effort",
        default: Some(DEFAULT_CLAUDE_EFFORT),
        none_allowed: true,
    },
    ClaudeSettingSpec {
        key: "default-model",
        default: Some("opusplan"),
        none_allowed: true,
    },
    ClaudeSettingSpec {
        key: "permission-mode",
        default: Some("plan"),
        none_allowed: true,
    },
    ClaudeSettingSpec {
        key: "command",
        default: Some(DEFAULT_CLAUDE_COMMAND),
        none_allowed: false,
    },
];

/// Valid Claude Code effort levels (low → max).
/// Exported to both UI clients with the settings choices.
pub const CLAUDE_EFFORT_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// Suggestions only: launch settings accept any non-blank permission mode (and any model id).
pub const CLAUDE_PERMISSION_MODE_SUGGESTIONS: [&str; 3] = ["plan", "acceptEdits", "auto"];

#[derive(Serialize)]
pub struct ClaudeChoices {
    pub effort_levels: Vec<String>,
    pub permission_mode_suggestions: Vec<String>,
}

pub fn claude_setting_choices() -> ClaudeChoices {
    ClaudeChoices {
        effort_levels: CLAUDE_EFFORT_LEVELS.map(str::to_owned).into(),
        permission_mode_suggestions: CLAUDE_PERMISSION_MODE_SUGGESTIONS.map(str::to_owned).into(),
    }
}

/// One resolved setting: either a concrete value to apply, or None (impose nothing).
enum ResolvedSetting {
    Value(String),
    None,
}

/// Result of `read_claude_settings`: the raw values stored at one scope plus the effective values after full precedence resolution.
/// Both maps are keyed by the kebab config key.
#[derive(Serialize)]
pub struct ClaudeSettingsResponse {
    /// Rendering metadata shared by Ember and Sapphire; suggestions never constrain custom values.
    pub choices: ClaudeChoices,
    /// Per key: the raw stored value at this scope — a string, JSON `null`, or the key is omitted entirely (meaning "Default" / not set at this scope).
    pub stored: serde_json::Map<String, Value>,
    /// Per key (all settings always present): the effective resolved value — a string, or JSON `null` meaning None (no override; Claude Code uses its own default).
    pub resolved: serde_json::Map<String, Value>,
}

/// Reads a config file, returning `Ok(None)` when it does not exist.
pub(crate) fn read_config_opt(path: &Path) -> Result<Option<Value>, String> {
    if path.exists() {
        Ok(Some(read_json_file(path)?))
    } else {
        Ok(None)
    }
}

/// Best-effort read used on the PTY hot path: a missing or unreadable config degrades to `None` (treated as absent) rather than failing session creation.
fn read_config_lenient(path: &Path) -> Option<Value> {
    if path.exists() {
        read_json_file(path).ok()
    } else {
        None
    }
}

pub(crate) fn profile_config_path(profile_path: &str) -> PathBuf {
    Path::new(profile_path).join("config.json")
}

/// Resolves one setting across profile → user → Devora default.
fn resolve_one(
    profile_cfg: Option<&Value>,
    user_cfg: Option<&Value>,
    spec: &ClaudeSettingSpec,
) -> ResolvedSetting {
    resolve_stored(profile_cfg, user_cfg, spec).unwrap_or(match spec.default {
        Some(default) => ResolvedSetting::Value(default.to_string()),
        None => ResolvedSetting::None,
    })
}

/// Resolves one setting across profile → user, or `None` when neither sets it.
/// A present non-empty string wins as a value; a present JSON `null` wins as None and stops the chain; an absent key, an empty/whitespace string, an effort that isn't a level, or any other malformed type falls through to the next level.
fn resolve_stored(
    profile_cfg: Option<&Value>,
    user_cfg: Option<&Value>,
    spec: &ClaudeSettingSpec,
) -> Option<ResolvedSetting> {
    let dot_path = format!("claude.{}", spec.key);
    for cfg in [profile_cfg, user_cfg].into_iter().flatten() {
        match get_value_by_dot_path(cfg, &dot_path) {
            Some(Value::String(s))
                if !s.trim().is_empty()
                    && (spec.key != "effort" || CLAUDE_EFFORT_LEVELS.contains(&s.as_str())) =>
            {
                return Some(ResolvedSetting::Value(s.clone()));
            }
            Some(Value::Null) if spec.none_allowed => return Some(ResolvedSetting::None),
            _ => {} // absent / empty / malformed → fall through
        }
    }
    None
}

/// A Claude Code command is a command name (looked up on the login shell's PATH), an absolute path, or a path in the
/// home directory (`~/…`); the whole string is the program, with no arguments. Another path has no directory it could
/// be relative to.
pub fn check_claude_command(command: &str) -> Result<(), String> {
    if command.contains('/') && !command.starts_with('/') && !command.starts_with("~/") {
        return Err(format!(
            "The Claude Code command must be a command name or a full path (/… or ~/…), not “{command}”"
        ));
    }
    Ok(())
}

/// The command Devora runs as Claude Code for `profile` (profile → User Defaults → `claude`), as configured: a name, or a
/// path with `~/` still unexpanded. The one place that decides it, for agents (stored when each is created), the model
/// list and `ccc`.
pub fn claude_command(global_config: &Path, profile: Option<&str>) -> String {
    let user = read_config_lenient(global_config);
    let profile = profile.and_then(|p| read_config_lenient(&profile_config_path(p)));
    ClaudeLaunchSettings::resolve(profile.as_ref(), user.as_ref()).command
}

/// The name a profile goes by, from its own config; `None` for a directory that isn't a named profile.
pub fn profile_name(profile: &str) -> Option<String> {
    read_config_lenient(&profile_config_path(profile))?
        .get("name")?
        .as_str()
        .map(str::to_owned)
}

/// A resolved setting, with whether the user set it (in the profile or in User Defaults) rather than it being Devora's
/// default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved<T> {
    pub value: T,
    pub stored: bool,
}

/// The Claude Code launch settings a terminal's `ccc` and an agent's session share, each resolved profile → User
/// Defaults → Devora's default, where a stored `null` is None (impose nothing). Each launch resolves them when it runs:
/// `ccc` at each run ([`claude_launch_lenient`]), an agent's launch when the agent starts.
///
/// What each launch adds:
/// - `ccc` (`devora_agent::ccc`): the user's arguments, whose `--effort`, `--permission-mode` and `--model` win over
///   these; every bundled plugin; the environment defaults (`devora_agent::env_defaults`).
/// - An agent (`devora_agent_space`): the model and effort chosen at its creation, which win over these (and `opus`,
///   not [`ClaudeLaunchSettings::model`], is the model a new agent starts with); permission mode `auto`, since its
///   prompts go to Devora; the command stored at its creation; the plugins and settings its host chose; and the
///   session's own flags (`devora_agent::session`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeLaunchSettings {
    /// The Claude Code command, as configured ([`claude_command`]).
    pub command: String,
    pub effort: Resolved<Option<String>>,
    pub permission_mode: Option<String>,
    /// The default model (`ANTHROPIC_MODEL`).
    pub model: Option<String>,
    /// The model each alias stands for, by the variable Claude Code reads it from (`ANTHROPIC_DEFAULT_*_MODEL`); an
    /// alias that resolves to None is left out, so Claude Code picks the model.
    pub model_tiers: Vec<(&'static str, String)>,
}

/// The settings whose values are [`ClaudeLaunchSettings::model_tiers`], each with the variable Claude Code reads it from.
const MODEL_TIERS: [(&str, &str); 3] = [
    ("opus-model", "ANTHROPIC_DEFAULT_OPUS_MODEL"),
    ("sonnet-model", "ANTHROPIC_DEFAULT_SONNET_MODEL"),
    ("haiku-model", "ANTHROPIC_DEFAULT_HAIKU_MODEL"),
];

/// The variable Claude Code reads the default model from.
pub const DEFAULT_MODEL_VAR: &str = "ANTHROPIC_MODEL";

fn spec(key: &str) -> &'static ClaudeSettingSpec {
    CLAUDE_SETTINGS
        .iter()
        .find(|spec| spec.key == key)
        .expect("a Claude setting")
}

impl ClaudeLaunchSettings {
    fn resolve(profile_cfg: Option<&Value>, user_cfg: Option<&Value>) -> Self {
        let value = |key: &str| match resolve_one(profile_cfg, user_cfg, spec(key)) {
            ResolvedSetting::Value(value) => Some(value),
            ResolvedSetting::None => None,
        };
        Self {
            command: value("command").unwrap_or_else(|| DEFAULT_CLAUDE_COMMAND.to_owned()),
            effort: Resolved {
                value: value("effort"),
                stored: resolve_stored(profile_cfg, user_cfg, spec("effort")).is_some(),
            },
            permission_mode: value("permission-mode"),
            model: value("default-model"),
            model_tiers: MODEL_TIERS
                .iter()
                .filter_map(|(key, variable)| Some((*variable, value(key)?)))
                .collect(),
        }
    }

    /// The model settings by the variable Claude Code reads each from: the default model ([`DEFAULT_MODEL_VAR`]) and
    /// the three tiers. A None is a setting that resolves to None: Claude Code is left to pick its own.
    ///
    /// A terminal exports these for a `claude` started in it, when the terminal opens. `ccc` sets them afresh on the
    /// process it starts at each run, and removes the ones that are None, since the terminal's export of one may be
    /// stale.
    pub fn model_vars(&self) -> Vec<(&'static str, Option<&str>)> {
        let tier = |variable: &str| {
            self.model_tiers
                .iter()
                .find(|(name, _)| *name == variable)
                .map(|(_, value)| value.as_str())
        };
        std::iter::once((DEFAULT_MODEL_VAR, self.model.as_deref()))
            .chain(
                MODEL_TIERS
                    .iter()
                    .map(|(_, variable)| (*variable, tier(variable))),
            )
            .collect()
    }

    /// [`Self::model_vars`] without the Nones.
    pub fn model_env(&self) -> HashMap<String, String> {
        self.model_vars()
            .into_iter()
            .filter_map(|(variable, value)| Some((variable.to_owned(), value?.to_owned())))
            .collect()
    }
}

/// The launch settings of `profile`, or of User Defaults alone; a config that can't be read is an error.
pub fn claude_launch(
    global_config: &Path,
    profile: Option<&str>,
) -> Result<ClaudeLaunchSettings, String> {
    let user_cfg = read_config_opt(global_config)?;
    let profile_cfg = match profile {
        Some(p) => read_config_opt(&profile_config_path(p))?,
        None => None,
    };
    Ok(ClaudeLaunchSettings::resolve(
        profile_cfg.as_ref(),
        user_cfg.as_ref(),
    ))
}

/// [`claude_launch`] for a launch that must still start when a config can't be read, as a terminal's must: each
/// unreadable config counts as absent, and what couldn't be read is returned beside the settings for the launcher to
/// tell the user. `global_config` is `None` when there is no user config to look for (no home directory).
pub fn claude_launch_lenient(
    global_config: Option<&Path>,
    profile: Option<&str>,
) -> (ClaudeLaunchSettings, Option<String>) {
    let mut unreadable = Vec::new();
    let user_cfg = global_config.and_then(|path| {
        read_config_opt(path).unwrap_or_else(|error| {
            unreadable.push(error);
            None
        })
    });
    let profile_cfg = profile.and_then(|p| {
        read_config_opt(&profile_config_path(p)).unwrap_or_else(|error| {
            unreadable.push(error);
            None
        })
    });
    let settings = ClaudeLaunchSettings::resolve(profile_cfg.as_ref(), user_cfg.as_ref());
    let unreadable = (!unreadable.is_empty()).then(|| unreadable.join("; "));
    (settings, unreadable)
}

/// The model settings a session's terminal exports for the `claude` started in it ([`ClaudeLaunchSettings::model_env`]).
/// A terminal opens even when a config can't be read, as if that config were absent.
pub fn claude_model_env(profile_path: Option<&str>) -> HashMap<String, String> {
    claude_launch_lenient(global_config_path().ok().as_deref(), profile_path)
        .0
        .model_env()
}

/// Reads the Claude settings for the Settings Hub UI at the given scope (a profile path, or `None` for the user-level/global scope): the raw stored values at that scope plus the effective values after full resolution.
/// A corrupt config surfaces as an error.
pub fn read_claude_settings(profile_path: Option<&str>) -> Result<ClaudeSettingsResponse, String> {
    read_claude_settings_in(&global_config_path()?, profile_path)
}

/// Reads one scope against an explicit user config, without changing process-wide environment.
pub fn read_claude_settings_in(
    user_config: &Path,
    profile_path: Option<&str>,
) -> Result<ClaudeSettingsResponse, String> {
    let user_cfg = read_config_opt(user_config)?;
    let profile_cfg = match profile_path {
        Some(p) => read_config_opt(&profile_config_path(p))?,
        None => None,
    };

    // The scope's own config holds the raw "stored" values.
    let own_cfg = if profile_path.is_some() {
        profile_cfg.as_ref()
    } else {
        user_cfg.as_ref()
    };

    let mut stored = serde_json::Map::new();
    if let Some(claude) = own_cfg
        .and_then(|c| c.get("claude"))
        .and_then(|v| v.as_object())
    {
        for spec in &CLAUDE_SETTINGS {
            // Preserve string and null verbatim; ignore malformed types.
            if let Some(val) = claude
                .get(spec.key)
                .filter(|v| v.is_string() || v.is_null())
            {
                stored.insert(spec.key.to_string(), val.clone());
            }
        }
    }

    let mut resolved = serde_json::Map::new();
    for spec in &CLAUDE_SETTINGS {
        let value = match resolve_one(profile_cfg.as_ref(), user_cfg.as_ref(), spec) {
            ResolvedSetting::Value(s) => Value::String(s),
            ResolvedSetting::None => Value::Null,
        };
        resolved.insert(spec.key.to_string(), value);
    }

    Ok(ClaudeSettingsResponse {
        stored,
        resolved,
        choices: claude_setting_choices(),
    })
}

/// Writes one Claude setting at the given scope, preserving sibling keys.
/// `state`: `"value"` (store `value` as a string), `"none"` (store JSON null), `"default"` (remove the key so it falls through).
/// Empty/whitespace values are rejected; effort values are validated against `CLAUDE_EFFORT_LEVELS`.
pub fn write_claude_setting(
    profile_path: Option<&str>,
    key: &str,
    state: &str,
    value: Option<&str>,
) -> Result<(), String> {
    write_claude_setting_in(&global_config_path()?, profile_path, key, state, value)
}

/// Writes one scope against an explicit user config, preserving the same validation and resolution as Ember.
pub fn write_claude_setting_in(
    user_config: &Path,
    profile_path: Option<&str>,
    key: &str,
    state: &str,
    value: Option<&str>,
) -> Result<(), String> {
    let spec = CLAUDE_SETTINGS
        .iter()
        .find(|s| s.key == key)
        .ok_or_else(|| format!("unknown claude setting key: {key}"))?;

    let config_path = match profile_path {
        Some(p) => profile_config_path(p),
        None => user_config.to_path_buf(),
    };

    ConfigDoc::edit(&config_path, |config, _| {
        let obj = config
            .as_object_mut()
            .ok_or("config is not a JSON object")?;

        let claude_empty = {
            let claude = obj
                .entry("claude")
                .or_insert_with(|| Value::Object(serde_json::Map::new()));
            let claude_obj = claude
                .as_object_mut()
                .ok_or("\"claude\" is not an object in config")?;

            match state {
                "value" => {
                    let v = value
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| format!("a non-empty value is required to set {key}"))?;
                    if spec.key == "command" {
                        check_claude_command(v)?;
                    }
                    if spec.key == "effort" && !CLAUDE_EFFORT_LEVELS.contains(&v) {
                        return Err(format!(
                            "invalid effort level: {v} (expected one of {})",
                            CLAUDE_EFFORT_LEVELS.join(", ")
                        ));
                    }
                    claude_obj.insert(key.to_string(), Value::String(v.to_string()));
                }
                "none" if !spec.none_allowed => {
                    return Err(format!("{key} can't be None: use Default"));
                }
                "none" => {
                    claude_obj.insert(key.to_string(), Value::Null);
                }
                "default" => {
                    claude_obj.remove(key);
                }
                other => {
                    return Err(format!(
                        "unknown state: {other} (expected value, none, or default)"
                    ))
                }
            }

            claude_obj.is_empty()
        };

        // Keep configs tidy: drop the `claude` object once it holds no overrides.
        if claude_empty {
            obj.remove("claude");
        }
        Ok(())
    })
}

// ── Generic config settings (Settings Hub) ──
//
// The config keys (besides Claude) that the Settings Hub edits, resolved per key with the precedence profile → user → Devora built-in.
// Unlike Claude settings, these have no `null`/"None" state: a key is either stored at a scope or absent (inherit).
// Debi (Go) reads the same keys from the same files, so each value must keep its JSON type (a bool stays a bool, not the string "true").

/// A configurable field's value type, which drives validation and JSON encoding.
#[derive(Clone, Copy)]
enum ConfigFieldKind {
    Text,
    /// Text concatenated verbatim onto other text (e.g. a PR title prefix), so surrounding whitespace is significant and kept.
    Fragment,
    Bool,
    PositiveInteger,
    /// One of these, or `""` for an explicit "none"; any other stored string passes through.
    Enum(&'static [&'static str]),
    /// Exactly one of these: no "none", and a stored value outside the set reads as absent (a hand-edited or newer value falls back to the default).
    Choice(&'static [&'static str]),
}

/// Devora's built-in default for a field, shown as the resolved "Default" hint when nothing is stored at any scope.
/// `None` for keys whose real default lives in Debi (Go) - advertising a value here would duplicate Go's default and risk drift, so the UI shows a generic label instead.
enum BuiltinDefault {
    None,
    Bool(bool),
    Integer(u32),
}

struct ConfigFieldSpec {
    /// Dot-path under the config root (e.g. `terminal.default-app`, `task-tracker.asana.project-id`).
    key: &'static str,
    kind: ConfigFieldKind,
    builtin_default: BuiltinDefault,
    /// The app's, not a profile's: stored only in the User Defaults, and not listed for a profile.
    user_defaults_only: bool,
}

const CONFIG_FIELDS: &[ConfigFieldSpec] = &[
    ConfigFieldSpec {
        key: crate::terminal_palette::KEY,
        kind: ConfigFieldKind::Choice(&["catppuccin", "gruvbox"]),
        builtin_default: BuiltinDefault::None, // absent = Selenized
        user_defaults_only: true,
    },
    ConfigFieldSpec {
        key: crate::appearance::KEY,
        kind: ConfigFieldKind::Choice(&["light", "dark"]),
        builtin_default: BuiltinDefault::None, // absent = Automatic, the system's
        user_defaults_only: true,
    },
    ConfigFieldSpec {
        key: "repo-update.enabled",
        kind: ConfigFieldKind::Bool,
        builtin_default: BuiltinDefault::None,
        user_defaults_only: true,
    },
    ConfigFieldSpec {
        key: "repo-update.interval-minutes",
        kind: ConfigFieldKind::PositiveInteger,
        builtin_default: BuiltinDefault::Integer(crate::repo_update::INTERVAL_MINUTES),
        user_defaults_only: true,
    },
    ConfigFieldSpec {
        key: ARTIFACT_WATCH_KEY,
        kind: ConfigFieldKind::Bool,
        builtin_default: BuiltinDefault::Bool(true),
        user_defaults_only: true,
    },
    ConfigFieldSpec {
        key: "agent.enter-sends",
        kind: ConfigFieldKind::Bool,
        builtin_default: BuiltinDefault::Bool(false),
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: "agent.prompt-editor",
        // Both, so a profile can keep the plain editor when the global setting is Neovim.
        kind: ConfigFieldKind::Choice(&["plain", "neovim"]),
        builtin_default: BuiltinDefault::None, // absent = plain
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: crate::prompt_editor::SPELL_FILE_KEY,
        kind: ConfigFieldKind::Text,
        builtin_default: BuiltinDefault::None, // empty = Devora's own word list
        // Both, as `agent.prompt-editor`: the agent chat reads its profile's settings.
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: "agent.worktree-tools",
        kind: ConfigFieldKind::Bool,
        builtin_default: BuiltinDefault::Bool(false),
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: "agent.scheduled-prompts",
        kind: ConfigFieldKind::Bool,
        builtin_default: BuiltinDefault::Bool(false),
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: "agent.other-sessions",
        kind: ConfigFieldKind::Bool,
        builtin_default: BuiltinDefault::Bool(false),
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: "agent.remote-triggers",
        kind: ConfigFieldKind::Bool,
        builtin_default: BuiltinDefault::Bool(false),
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: "agent.workflows",
        kind: ConfigFieldKind::Bool,
        builtin_default: BuiltinDefault::Bool(false),
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: "agent.review-findings",
        kind: ConfigFieldKind::Bool,
        builtin_default: BuiltinDefault::Bool(false),
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: "agent.plan-mode",
        kind: ConfigFieldKind::Bool,
        builtin_default: BuiltinDefault::Bool(false),
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: "agent.monitor",
        kind: ConfigFieldKind::Bool,
        builtin_default: BuiltinDefault::Bool(false),
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: "agent.notebook-editing",
        kind: ConfigFieldKind::Bool,
        builtin_default: BuiltinDefault::Bool(false),
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: "agent.design-sync",
        kind: ConfigFieldKind::Bool,
        builtin_default: BuiltinDefault::Bool(false),
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: "agent.inline-widgets",
        kind: ConfigFieldKind::Bool,
        builtin_default: BuiltinDefault::Bool(false),
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: "agent.fewer-permission-prompts",
        kind: ConfigFieldKind::Bool,
        builtin_default: BuiltinDefault::Bool(false),
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: "agent.helper-messages",
        kind: ConfigFieldKind::Bool,
        builtin_default: BuiltinDefault::Bool(true),
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: "agent.task-tools",
        kind: ConfigFieldKind::Bool,
        builtin_default: BuiltinDefault::Bool(true),
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: "terminal.default-app",
        kind: ConfigFieldKind::Text,
        builtin_default: BuiltinDefault::None, // unset = bare login shell
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: "terminal.git-shortcuts",
        kind: ConfigFieldKind::Bool,
        builtin_default: BuiltinDefault::Bool(DEFAULT_GIT_SHORTCUTS),
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: "prepare-command",
        kind: ConfigFieldKind::Text,
        builtin_default: BuiltinDefault::None,
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: "pr.auto-merge",
        kind: ConfigFieldKind::Bool,
        builtin_default: BuiltinDefault::None, // Debi owns the default (and a per-repo tier exists)
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: "pr.title-prefix",
        kind: ConfigFieldKind::Fragment,
        builtin_default: BuiltinDefault::None, // Debi owns the default (no prefix)
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: "feature.branch-prefix",
        kind: ConfigFieldKind::Text,
        builtin_default: BuiltinDefault::None,
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: "task-tracker.provider",
        kind: ConfigFieldKind::Enum(&["asana"]),
        builtin_default: BuiltinDefault::None,
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: "task-tracker.asana.workspace-id",
        kind: ConfigFieldKind::Text,
        builtin_default: BuiltinDefault::None,
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: "task-tracker.asana.project-id",
        kind: ConfigFieldKind::Text,
        builtin_default: BuiltinDefault::None,
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: "task-tracker.asana.cli-tag",
        kind: ConfigFieldKind::Text,
        builtin_default: BuiltinDefault::None,
        user_defaults_only: false,
    },
    ConfigFieldSpec {
        key: "task-tracker.asana.section-id",
        kind: ConfigFieldKind::Text,
        builtin_default: BuiltinDefault::None,
        user_defaults_only: false,
    },
];

fn config_field(key: &str) -> Option<&'static ConfigFieldSpec> {
    CONFIG_FIELDS.iter().find(|s| s.key == key)
}

fn builtin_default_value(d: &BuiltinDefault) -> Option<Value> {
    match d {
        BuiltinDefault::None => None,
        BuiltinDefault::Bool(b) => Some(Value::Bool(*b)),
        BuiltinDefault::Integer(n) => Some(Value::from(*n)),
    }
}

/// The raw value of `spec.key` stored in one scope's config, coerced to the field's expected JSON type.
/// Returns `None` when the key is absent or stored with a mismatched type.
fn stored_config_value(cfg: Option<&Value>, spec: &ConfigFieldSpec) -> Option<Value> {
    let val = get_value_by_dot_path(cfg?, spec.key)?;
    match spec.kind {
        ConfigFieldKind::Bool => val.as_bool().map(Value::Bool),
        ConfigFieldKind::PositiveInteger => val
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0)
            .map(Value::from),
        ConfigFieldKind::Text | ConfigFieldKind::Fragment | ConfigFieldKind::Enum(_) => {
            val.as_str().map(|s| Value::String(s.to_string()))
        }
        ConfigFieldKind::Choice(allowed) => val
            .as_str()
            .filter(|s| allowed.contains(s))
            .map(|s| Value::String(s.to_string())),
    }
}

/// Resolves `spec.key` across profile → user → Devora built-in.
/// Returns `None` only when the key is unset everywhere and there is no built-in default (a Debi-owned key).
fn resolve_config(
    profile_cfg: Option<&Value>,
    user_cfg: Option<&Value>,
    spec: &ConfigFieldSpec,
) -> Option<Value> {
    stored_config_value(profile_cfg, spec)
        .or_else(|| stored_config_value(user_cfg, spec))
        .or_else(|| builtin_default_value(&spec.builtin_default))
}

/// Result of `read_config_settings`: the raw values stored at one scope plus the effective values after full precedence resolution.
/// Both maps are keyed by the dot-path config key.
#[derive(Serialize)]
pub struct ConfigSettingsResponse {
    /// Per key present at this scope: the raw stored value (a string or bool). Absent keys are omitted, which the UI reads as "Default" (inherit) for that scope.
    pub stored: serde_json::Map<String, Value>,
    /// Per key (all present): the effective value after profile → user → built-in, or JSON `null` when nothing is set and Devora has no built-in to advertise (a Debi-owned default).
    pub resolved: serde_json::Map<String, Value>,
}

/// Reads the generic config settings for the Settings Hub at the given scope (a profile path, or `None` for the user-level/global scope): the raw stored values at that scope plus the effective values after full resolution. A corrupt config surfaces as an error.
pub fn read_config_settings(profile_path: Option<&str>) -> Result<ConfigSettingsResponse, String> {
    read_config_settings_in(&global_config_path()?, profile_path)
}

/// `read_config_settings` over the global config at `global_config`.
pub fn read_config_settings_in(
    global_config: &Path,
    profile_path: Option<&str>,
) -> Result<ConfigSettingsResponse, String> {
    let user_cfg = read_config_opt(global_config)?;
    let profile_cfg = match profile_path {
        Some(p) => read_config_opt(&profile_config_path(p))?,
        None => None,
    };
    let own_cfg = if profile_path.is_some() {
        profile_cfg.as_ref()
    } else {
        user_cfg.as_ref()
    };

    let mut stored = serde_json::Map::new();
    let mut resolved = serde_json::Map::new();
    for spec in CONFIG_FIELDS {
        if profile_path.is_some() && spec.user_defaults_only {
            continue;
        }
        if let Some(v) = stored_config_value(own_cfg, spec) {
            stored.insert(spec.key.to_string(), v);
        }
        let effective =
            resolve_config(profile_cfg.as_ref(), user_cfg.as_ref(), spec).unwrap_or(Value::Null);
        resolved.insert(spec.key.to_string(), effective);
    }

    Ok(ConfigSettingsResponse { stored, resolved })
}

/// The bool settings `keys` as they resolve for `profile_path`, against the global config at `global_config`.
/// A key that isn't a bool setting is an error.
pub fn bool_settings_in(
    global_config: &Path,
    profile_path: &str,
    keys: &[&str],
) -> Result<Vec<bool>, String> {
    let profile_cfg = read_config_opt(&profile_config_path(profile_path))?;
    let user_cfg = read_config_opt(global_config)?;
    keys.iter()
        .map(|key| {
            config_field(key)
                .filter(|spec| matches!(spec.kind, ConfigFieldKind::Bool))
                .ok_or_else(|| format!("{key} is not a bool setting"))
                .map(|spec| {
                    resolve_config(profile_cfg.as_ref(), user_cfg.as_ref(), spec)
                        .and_then(|value| value.as_bool())
                        .unwrap_or(false)
                })
        })
        .collect()
}

/// Coerces a UI-supplied string into the field's JSON value, validating the field kind.
/// An empty (or whitespace-only) value is rejected for `Text` and `Fragment` (clear via the `default` state instead) but accepted for `Enum` as the explicit "none" choice (e.g. disabling a tracker inherited from a higher scope).
fn coerce_config_value(spec: &ConfigFieldSpec, value: Option<&str>) -> Result<Value, String> {
    let raw = value.unwrap_or("");
    match spec.kind {
        ConfigFieldKind::PositiveInteger => raw
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .map(Value::from)
            .ok_or_else(|| format!("{} must be a positive integer number of minutes", spec.key)),
        ConfigFieldKind::Bool => match raw {
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            other => Err(format!("invalid boolean for {}: {other}", spec.key)),
        },
        ConfigFieldKind::Text | ConfigFieldKind::Fragment => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(format!("a non-empty value is required to set {}", spec.key));
            }
            let stored = match spec.kind {
                ConfigFieldKind::Fragment => raw,
                _ => trimmed,
            };
            Ok(Value::String(stored.to_string()))
        }
        ConfigFieldKind::Enum(allowed) => {
            if raw.is_empty() {
                return Ok(Value::String(String::new()));
            }
            if !allowed.contains(&raw) {
                return Err(format!(
                    "invalid value for {}: {raw} (expected one of {})",
                    spec.key,
                    allowed.join(", ")
                ));
            }
            Ok(Value::String(raw.to_string()))
        }
        ConfigFieldKind::Choice(allowed) => {
            if !allowed.contains(&raw) {
                return Err(format!(
                    "invalid value for {}: {raw} (expected one of {})",
                    spec.key,
                    allowed.join(", ")
                ));
            }
            Ok(Value::String(raw.to_string()))
        }
    }
}

/// Writes one generic config setting at the given scope, preserving sibling keys.
/// `state`: `"value"` (store the coerced `value`), `"default"` (remove the key so it falls through).
pub fn write_config_setting(
    profile_path: Option<&str>,
    key: &str,
    state: &str,
    value: Option<&str>,
) -> Result<(), String> {
    write_config_setting_in(&global_config_path()?, profile_path, key, state, value)
}

/// `write_config_setting` over the global config at `global_config`.
pub fn write_config_setting_in(
    global_config: &Path,
    profile_path: Option<&str>,
    key: &str,
    state: &str,
    value: Option<&str>,
) -> Result<(), String> {
    let spec = config_field(key).ok_or_else(|| format!("unknown config key: {key}"))?;
    if profile_path.is_some() && spec.user_defaults_only {
        return Err(format!("{key} belongs to User Defaults"));
    }

    let config_path = match profile_path {
        Some(p) => profile_config_path(p),
        None => global_config.to_path_buf(),
    };
    ConfigDoc::edit(&config_path, |config, _| {
        if !config.is_object() {
            return Err("config is not a JSON object".to_string());
        }

        let new_value = match state {
            "value" => Some(coerce_config_value(spec, value)?),
            "default" => None,
            other => {
                return Err(format!(
                    "unknown state: {other} (expected value or default)"
                ))
            }
        };
        write_dot_path(config, key, new_value)
    })
}

/// Sets (`Some`) or removes (`None`) a dot-path key in a JSON object, creating intermediate objects on set and pruning intermediate objects left empty after a remove.
fn write_dot_path(root: &mut Value, dot_path: &str, value: Option<Value>) -> Result<(), String> {
    let keys: Vec<&str> = dot_path.split('.').collect();
    set_or_remove_path(root, &keys, value)
}

fn set_or_remove_path(node: &mut Value, keys: &[&str], value: Option<Value>) -> Result<(), String> {
    let obj = node.as_object_mut().ok_or("config is not a JSON object")?;
    let (first, rest) = keys
        .split_first()
        .expect("a dot-path always has at least one segment");

    if rest.is_empty() {
        match value {
            Some(v) => {
                obj.insert(first.to_string(), v);
            }
            None => {
                obj.remove(*first);
            }
        }
        return Ok(());
    }

    match value {
        Some(v) => {
            let child = obj
                .entry(first.to_string())
                .or_insert_with(|| Value::Object(serde_json::Map::new()));
            if !child.is_object() {
                return Err(format!("\"{first}\" is not an object in config"));
            }
            set_or_remove_path(child, rest, Some(v))
        }
        None => {
            // Remove: descend only if the intermediate exists and is an object, then prune it if empty.
            if let Some(child) = obj.get_mut(*first) {
                if child.is_object() {
                    set_or_remove_path(child, rest, None)?;
                    if child.as_object().is_some_and(serde_json::Map::is_empty) {
                        obj.remove(*first);
                    }
                }
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    // Serializes tests that mutate process-global env vars (HOME / DEVORA_CONFIG_PATH) read by `global_config_path`; concurrent mutation would make config reads non-deterministic.
    // `into_inner` recovers from a poisoned lock so one failing test doesn't cascade.
    static ENV_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn artifacts_are_watched_unless_the_user_defaults_turn_it_off() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.json");
        assert!(artifact_watch_enabled(&path));
        write_config_setting_in(&path, None, ARTIFACT_WATCH_KEY, "value", Some("false")).unwrap();
        assert!(!artifact_watch_enabled(&path));
        fs::write(&path, "not json").unwrap();
        assert!(
            artifact_watch_enabled(&path),
            "an unreadable config leaves the default"
        );
    }

    #[test]
    fn atomic_write_replaces_config_without_leaving_temporary_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, "{}").unwrap();
        write_pretty_json(&path, &serde_json::json!({"name": "updated"})).unwrap();
        assert_eq!(read_json_file(&path).unwrap()["name"], "updated");
        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["config.json"]);
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_preserves_existing_permissions_and_symlink() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("actual.json");
        let link = dir.path().join("config.json");
        fs::write(&target, "{}").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o640)).unwrap();
        symlink("actual.json", &link).unwrap();
        write_pretty_json(&link, &serde_json::json!({"name": "updated"})).unwrap();
        assert!(fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o640
        );
        assert_eq!(read_json_file(&target).unwrap()["name"], "updated");
    }

    #[test]
    fn test_expand_tilde_with_home() {
        let result = expand_tilde("~/some/path").unwrap();
        let home = std::env::var("HOME").unwrap();
        assert_eq!(result, format!("{home}/some/path"));
    }

    #[test]
    fn test_expand_tilde_without_tilde() {
        let result = expand_tilde("/absolute/path").unwrap();
        assert_eq!(result, "/absolute/path");
    }

    #[test]
    fn test_expand_tilde_bare() {
        let result = expand_tilde("~").unwrap();
        let home = std::env::var("HOME").unwrap();
        assert_eq!(result, home);
    }

    #[test]
    fn test_get_value_by_dot_path() {
        let json: Value = serde_json::json!({
            "terminal": {
                "default-app": "nvim"
            }
        });
        let val = get_value_by_dot_path(&json, "terminal.default-app");
        assert_eq!(val.unwrap().as_str().unwrap(), "nvim");
    }

    #[test]
    fn test_get_value_by_dot_path_missing() {
        let json: Value = serde_json::json!({"a": 1});
        let val = get_value_by_dot_path(&json, "b.c");
        assert!(val.is_none());
    }

    #[test]
    fn test_global_config_path_override() {
        // Serialize with other tests that read/write DEVORA_CONFIG_PATH - this test mutates that shared env var, so without the lock it can clobber a concurrent test's config path.
        let _guard = ENV_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
        let original = std::env::var("DEVORA_CONFIG_PATH").ok();
        std::env::set_var("DEVORA_CONFIG_PATH", "/tmp/test-config.json");
        let path = global_config_path().unwrap();
        assert_eq!(path, PathBuf::from("/tmp/test-config.json"));
        match original {
            Some(v) => std::env::set_var("DEVORA_CONFIG_PATH", v),
            None => std::env::remove_var("DEVORA_CONFIG_PATH"),
        }
    }

    #[test]
    fn test_get_git_shortcuts_enabled() {
        let _guard = ENV_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
        let original = std::env::var("DEVORA_CONFIG_PATH").ok();

        // Point the global config at a guaranteed-absent file so global resolution is deterministic (returns None -> default true).
        let tmp = tempfile::tempdir().unwrap();
        let global_config = tmp.path().join("global-config.json");
        std::env::set_var("DEVORA_CONFIG_PATH", &global_config);

        // No profile, no global config file -> default true.
        assert!(get_git_shortcuts_enabled(None));

        // Global config disables it (no profile override present).
        fs::write(&global_config, r#"{"terminal":{"git-shortcuts":false}}"#).unwrap();
        assert!(!get_git_shortcuts_enabled(None));

        // Profile override wins over global.
        let profile_dir = tmp.path().join("profile");
        fs::create_dir_all(&profile_dir).unwrap();
        fs::write(
            profile_dir.join("config.json"),
            r#"{"terminal":{"git-shortcuts":true}}"#,
        )
        .unwrap();
        let profile_path = profile_dir.to_string_lossy().to_string();
        assert!(get_git_shortcuts_enabled(Some(&profile_path)));

        // Profile with the key absent falls through to global (false here).
        fs::write(profile_dir.join("config.json"), r#"{"name":"p"}"#).unwrap();
        assert!(!get_git_shortcuts_enabled(Some(&profile_path)));

        match original {
            Some(v) => std::env::set_var("DEVORA_CONFIG_PATH", v),
            None => std::env::remove_var("DEVORA_CONFIG_PATH"),
        }
    }

    #[test]
    fn test_claude_effort_levels_are_canonical() {
        assert_eq!(
            CLAUDE_EFFORT_LEVELS,
            ["low", "medium", "high", "xhigh", "max"]
        );
    }

    #[test]
    fn the_claude_code_command_is_the_profiles_then_the_users_then_claude_and_never_none() {
        let _guard = ENV_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
        let original = std::env::var("DEVORA_CONFIG_PATH").ok();
        let tmp = tempfile::tempdir().unwrap();
        let global = tmp.path().join("global-config.json");
        std::env::set_var("DEVORA_CONFIG_PATH", &global);
        let profile_dir = tmp.path().join("profile");
        fs::create_dir_all(&profile_dir).unwrap();
        let profile = profile_dir.to_str().unwrap();
        let command = |profile| claude_command(&global, profile);

        assert_eq!(command(Some(profile)), "claude");
        write_claude_setting_in(&global, None, "command", "value", Some("~/bin/gateway")).unwrap();
        assert_eq!(command(Some(profile)), "~/bin/gateway");
        write_claude_setting_in(
            &global,
            Some(profile),
            "command",
            "value",
            Some("claude-work"),
        )
        .unwrap();
        assert_eq!(command(Some(profile)), "claude-work");
        assert_eq!(command(None), "~/bin/gateway");
        // `ccc` resolves the same command at each of its runs.
        assert_eq!(
            claude_launch(&global, Some(profile)).unwrap().command,
            "claude-work"
        );
        write_claude_setting_in(&global, Some(profile), "command", "default", None).unwrap();
        assert_eq!(command(Some(profile)), "~/bin/gateway");

        // Devora always needs a command: None is refused, and a null written by hand reads as if absent.
        assert_eq!(
            write_claude_setting_in(&global, Some(profile), "command", "none", None).unwrap_err(),
            "command can't be None: use Default"
        );
        fs::write(
            profile_dir.join("config.json"),
            r#"{"claude":{"command":null}}"#,
        )
        .unwrap();
        assert_eq!(command(Some(profile)), "~/bin/gateway");
        assert_eq!(
            read_claude_settings_in(&global, Some(profile))
                .unwrap()
                .resolved["command"],
            "~/bin/gateway"
        );

        // A name, an absolute path or a path in the home directory; a space is part of the name.
        for accepted in ["claude gateway", "/opt/gateway/claude", "~/bin/claude"] {
            write_claude_setting_in(&global, None, "command", "value", Some(accepted)).unwrap();
            assert_eq!(command(None), accepted);
        }
        for relative in ["bin/claude", "./claude", "../claude"] {
            assert_eq!(
                write_claude_setting_in(&global, None, "command", "value", Some(relative))
                    .unwrap_err(),
                format!(
                    "The Claude Code command must be a command name or a full path (/… or ~/…), not “{relative}”"
                )
            );
        }

        match original {
            Some(path) => std::env::set_var("DEVORA_CONFIG_PATH", path),
            None => std::env::remove_var("DEVORA_CONFIG_PATH"),
        }
    }

    #[test]
    fn test_claude_settings_resolution_and_write() {
        let _guard = ENV_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
        let original = std::env::var("DEVORA_CONFIG_PATH").ok();
        let tmp = tempfile::tempdir().unwrap();
        let global_config = tmp.path().join("global-config.json");
        std::env::set_var("DEVORA_CONFIG_PATH", &global_config);

        let opus = "ANTHROPIC_DEFAULT_OPUS_MODEL";
        let sonnet = "ANTHROPIC_DEFAULT_SONNET_MODEL";
        let haiku = "ANTHROPIC_DEFAULT_HAIKU_MODEL";
        let default_model = "ANTHROPIC_MODEL";
        let get = |env: &HashMap<String, String>, k: &str| env.get(k).cloned();
        // What a launch reads at each run, and what a terminal exports of it for Claude Code itself.
        let launch = |profile: Option<&str>| claude_launch(&global_config, profile).unwrap();
        let exported = |profile: Option<&str>| launch(profile).model_env();

        // 1. No config anywhere -> Devora's defaults are set; the model tiers have none, so Claude Code picks them.
        let env = exported(None);
        assert!(!env.contains_key(opus));
        assert!(!env.contains_key(sonnet));
        assert!(!env.contains_key(haiku));
        assert_eq!(get(&env, default_model).as_deref(), Some("opusplan"));
        let settings = launch(None);
        assert_eq!(settings.effort.value.as_deref(), Some("medium"));
        assert!(
            !settings.effort.stored,
            "the default isn't the user's choice"
        );
        assert_eq!(settings.permission_mode.as_deref(), Some("plan"));
        assert_eq!(settings.command, "claude");
        // Only what Claude Code reads itself is exported: the rest reaches it as `ccc`'s flags.
        assert_eq!(env.keys().collect::<Vec<_>>(), vec![default_model]);

        // 1b. The default model (None -> omitted) and permission mode (any free-text value, unvalidated) resolve like the other keys.
        fs::write(
            &global_config,
            r#"{"claude":{"default-model":null,"permission-mode":"acceptEdits"}}"#,
        )
        .unwrap();
        assert!(!exported(None).contains_key(default_model)); // null -> None -> omitted
        assert_eq!(launch(None).permission_mode.as_deref(), Some("acceptEdits"));

        // 2. User-level: a value wins; null = None (variable omitted); absent = default.
        fs::write(
            &global_config,
            r#"{"claude":{"opus-model":"claude-fable-5","haiku-model":null}}"#,
        )
        .unwrap();
        let env = exported(None);
        assert_eq!(get(&env, opus).as_deref(), Some("claude-fable-5")); // a value set by the user is exported
        assert!(!env.contains_key(sonnet)); // absent everywhere -> no default -> omitted
        assert!(!env.contains_key(haiku)); // null -> None -> omitted
        assert_eq!(launch(None).effort.value.as_deref(), Some("medium"));

        // 3. Profile overrides user per key; profile-absent keys fall through to user.
        let profile_dir = tmp.path().join("profile");
        fs::create_dir_all(&profile_dir).unwrap();
        let profile_path = profile_dir.to_string_lossy().to_string();
        fs::write(
            profile_dir.join("config.json"),
            r#"{"name":"p","claude":{"opus-model":null,"effort":"max"}}"#,
        )
        .unwrap();
        let env = exported(Some(&profile_path));
        assert!(!env.contains_key(opus)); // profile null wins -> None
        let settings = launch(Some(&profile_path));
        assert_eq!(settings.effort.value.as_deref(), Some("max"));
        assert!(settings.effort.stored);
        assert!(!env.contains_key(haiku)); // profile absent -> user null -> None
        assert!(!env.contains_key(sonnet)); // both absent -> no default -> omitted

        // 4. Malformed values (wrong type, blank string) fall through to the default.
        fs::write(
            &global_config,
            r#"{"claude":{"opus-model":42,"effort":"   "}}"#,
        )
        .unwrap();
        assert!(!exported(None).contains_key(opus));
        assert_eq!(launch(None).effort.value.as_deref(), Some("medium"));

        // 4b. An effort that isn't a level (a hand edit) is malformed too: it falls through to the next level, then to the default, rather than reaching Claude Code.
        fs::write(&global_config, r#"{"claude":{"effort":"turbo"}}"#).unwrap();
        assert_eq!(launch(None).effort.value.as_deref(), Some("medium"));
        fs::write(&global_config, r#"{"claude":{"effort":"high"}}"#).unwrap();
        fs::write(
            profile_dir.join("config.json"),
            r#"{"name":"p","claude":{"effort":"Max"}}"#,
        )
        .unwrap();
        assert_eq!(
            launch(Some(&profile_path)).effort.value.as_deref(),
            Some("high")
        );

        // 4c. A config that can't be read is an error for a launch that resolves strictly, and counts as absent for
        // one that reads leniently, which is told what it couldn't read.
        fs::write(&global_config, "{not json").unwrap();
        assert!(claude_launch(&global_config, None).is_err());
        let (settings, unreadable) = claude_launch_lenient(Some(&global_config), None);
        assert_eq!(
            settings,
            claude_launch(&tmp.path().join("absent"), None).unwrap()
        );
        assert!(unreadable
            .unwrap()
            .contains(&global_config.display().to_string()));
        assert_eq!(claude_launch_lenient(None, None).1, None);

        // 5. read_claude_settings: `stored` distinguishes value / null / absent; `resolved` gives the effective value (string or null=None).
        fs::write(
            &global_config,
            r#"{"profiles":[],"claude":{"opus-model":"claude-fable-5","haiku-model":null}}"#,
        )
        .unwrap();
        let settings = read_claude_settings(None).unwrap();
        assert_eq!(
            settings.stored.get("opus-model"),
            Some(&Value::String("claude-fable-5".into()))
        );
        assert_eq!(settings.stored.get("haiku-model"), Some(&Value::Null));
        assert!(!settings.stored.contains_key("sonnet-model")); // absent
        assert_eq!(
            settings.resolved.get("opus-model"),
            Some(&Value::String("claude-fable-5".into()))
        );
        assert_eq!(settings.resolved.get("sonnet-model"), Some(&Value::Null)); // no default: Claude Code's choice
        assert_eq!(settings.resolved.get("haiku-model"), Some(&Value::Null)); // None

        // 6. write_claude_setting round-trips value/none/default and preserves siblings.
        write_claude_setting(None, "sonnet-model", "value", Some("claude-opus-4-7")).unwrap();
        let cfg = read_json_file(&global_config).unwrap();
        assert_eq!(
            cfg["claude"]["sonnet-model"],
            Value::String("claude-opus-4-7".into())
        );
        assert_eq!(
            cfg["claude"]["opus-model"],
            Value::String("claude-fable-5".into())
        ); // sibling kept
        assert_eq!(cfg["profiles"], serde_json::json!([])); // unrelated key kept

        write_claude_setting(None, "opus-model", "none", None).unwrap();
        assert_eq!(
            read_json_file(&global_config).unwrap()["claude"]["opus-model"],
            Value::Null
        );

        write_claude_setting(None, "sonnet-model", "default", None).unwrap();
        assert!(read_json_file(&global_config).unwrap()["claude"]
            .get("sonnet-model")
            .is_none());

        // 7. Validation: blank value, bad effort, and unknown key are rejected.
        assert!(write_claude_setting(None, "opus-model", "value", Some("   ")).is_err());
        assert!(write_claude_setting(None, "effort", "value", Some("turbo")).is_err());
        assert!(write_claude_setting(None, "effort", "value", Some("max")).is_ok());
        assert!(write_claude_setting(None, "unknown-key", "value", Some("x")).is_err());

        // 8. Permission mode and default model are free-text (only effort is a closed set): any non-blank value is accepted, and `none` round-trips.
        write_claude_setting(None, "permission-mode", "value", Some("bypassPermissions")).unwrap();
        assert_eq!(
            read_json_file(&global_config).unwrap()["claude"]["permission-mode"],
            Value::String("bypassPermissions".into())
        );
        write_claude_setting(None, "default-model", "none", None).unwrap();
        assert_eq!(
            read_json_file(&global_config).unwrap()["claude"]["default-model"],
            Value::Null
        );

        match original {
            Some(v) => std::env::set_var("DEVORA_CONFIG_PATH", v),
            None => std::env::remove_var("DEVORA_CONFIG_PATH"),
        }
    }

    #[test]
    fn test_write_dot_path_set_remove_prune() {
        let mut cfg = serde_json::json!({ "name": "p" });

        // Set a deeply-nested leaf, creating intermediate objects; siblings untouched.
        write_dot_path(
            &mut cfg,
            "task-tracker.asana.project-id",
            Some(Value::String("99".into())),
        )
        .unwrap();
        assert_eq!(
            cfg["task-tracker"]["asana"]["project-id"],
            Value::String("99".into())
        );
        assert_eq!(cfg["name"], Value::String("p".into()));

        // A second leaf under the same branch + a top-level bool branch.
        write_dot_path(
            &mut cfg,
            "task-tracker.provider",
            Some(Value::String("asana".into())),
        )
        .unwrap();
        write_dot_path(&mut cfg, "pr.auto-merge", Some(Value::Bool(false))).unwrap();
        assert_eq!(cfg["pr"]["auto-merge"], Value::Bool(false));

        // Removing the deep leaf prunes the now-empty `asana` object but keeps `task-tracker` (still has provider).
        write_dot_path(&mut cfg, "task-tracker.asana.project-id", None).unwrap();
        assert!(cfg["task-tracker"].get("asana").is_none());
        assert_eq!(
            cfg["task-tracker"]["provider"],
            Value::String("asana".into())
        );

        // Removing the last leaf prunes the whole branch.
        write_dot_path(&mut cfg, "task-tracker.provider", None).unwrap();
        assert!(cfg.get("task-tracker").is_none());

        // Removing an absent key is a no-op (no empty branch created).
        write_dot_path(&mut cfg, "feature.branch-prefix", None).unwrap();
        assert!(cfg.get("feature").is_none());
    }

    #[test]
    fn test_config_settings_resolution_and_write() {
        let _guard = ENV_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
        let original = std::env::var("DEVORA_CONFIG_PATH").ok();
        let tmp = tempfile::tempdir().unwrap();
        let global_config = tmp.path().join("global-config.json");
        std::env::set_var("DEVORA_CONFIG_PATH", &global_config);

        // 1. Nothing stored: resolved uses built-ins (git-shortcuts true), null for Debi-owned keys.
        let s = read_config_settings(None).unwrap();
        assert!(s.stored.is_empty());
        assert_eq!(
            s.resolved.get("terminal.git-shortcuts"),
            Some(&Value::Bool(true))
        );
        assert_eq!(s.resolved.get("terminal.default-app"), Some(&Value::Null));
        assert_eq!(s.resolved.get("pr.auto-merge"), Some(&Value::Null));
        assert_eq!(s.resolved.get("feature.branch-prefix"), Some(&Value::Null));

        // 2. Write at the user scope: a bool stays a JSON bool, a string stays a string.
        write_config_setting(None, "terminal.git-shortcuts", "value", Some("false")).unwrap();
        write_config_setting(None, "feature.branch-prefix", "value", Some("feat")).unwrap();
        write_config_setting(None, "terminal.default-app", "value", Some("nvim")).unwrap();
        let cfg = read_json_file(&global_config).unwrap();
        assert_eq!(cfg["terminal"]["git-shortcuts"], Value::Bool(false));
        assert_eq!(
            cfg["feature"]["branch-prefix"],
            Value::String("feat".into())
        );
        assert_eq!(cfg["terminal"]["default-app"], Value::String("nvim".into()));
        let s = read_config_settings(None).unwrap();
        assert_eq!(
            s.stored.get("terminal.git-shortcuts"),
            Some(&Value::Bool(false))
        );
        assert_eq!(
            s.resolved.get("terminal.git-shortcuts"),
            Some(&Value::Bool(false))
        );

        // A text value is trimmed; a fragment keeps its whitespace.
        write_config_setting(None, "terminal.default-app", "value", Some(" nvim ")).unwrap();
        write_config_setting(None, "pr.title-prefix", "value", Some("[ENG] ")).unwrap();
        let cfg = read_json_file(&global_config).unwrap();
        assert_eq!(cfg["terminal"]["default-app"], Value::String("nvim".into()));
        assert_eq!(cfg["pr"]["title-prefix"], Value::String("[ENG] ".into()));

        // 3. Profile overrides user per key; profile-absent keys fall through to user.
        let profile_dir = tmp.path().join("profile");
        fs::create_dir_all(&profile_dir).unwrap();
        let profile_path = profile_dir.to_string_lossy().to_string();
        fs::write(profile_dir.join("config.json"), r#"{"name":"p"}"#).unwrap();
        write_config_setting(
            Some(&profile_path),
            "feature.branch-prefix",
            "value",
            Some("hotfix"),
        )
        .unwrap();
        let s = read_config_settings(Some(&profile_path)).unwrap();
        assert_eq!(
            s.stored.get("feature.branch-prefix"),
            Some(&Value::String("hotfix".into()))
        );
        assert_eq!(
            s.resolved.get("feature.branch-prefix"),
            Some(&Value::String("hotfix".into()))
        );
        assert!(!s.stored.contains_key("terminal.git-shortcuts")); // absent at profile
        assert_eq!(
            s.resolved.get("terminal.git-shortcuts"),
            Some(&Value::Bool(false))
        ); // from user
           // get_default_app routes through the same resolver: profile unset → user "nvim".
        assert_eq!(
            get_default_app(&profile_path).unwrap().as_deref(),
            Some("nvim")
        );

        // 4. Enum: empty value = explicit "none"; a valid value accepted; an invalid one rejected.
        write_config_setting(
            Some(&profile_path),
            "task-tracker.provider",
            "value",
            Some("asana"),
        )
        .unwrap();
        assert_eq!(
            read_json_file(&profile_dir.join("config.json")).unwrap()["task-tracker"]["provider"],
            Value::String("asana".into())
        );
        write_config_setting(
            Some(&profile_path),
            "task-tracker.provider",
            "value",
            Some(""),
        )
        .unwrap();
        assert_eq!(
            read_json_file(&profile_dir.join("config.json")).unwrap()["task-tracker"]["provider"],
            Value::String(String::new())
        );
        assert!(write_config_setting(
            Some(&profile_path),
            "task-tracker.provider",
            "value",
            Some("jira")
        )
        .is_err());

        // 5. `default` removes the key and prunes empties; bad inputs are rejected.
        write_config_setting(
            Some(&profile_path),
            "task-tracker.provider",
            "default",
            None,
        )
        .unwrap();
        assert!(read_json_file(&profile_dir.join("config.json"))
            .unwrap()
            .get("task-tracker")
            .is_none());
        assert!(write_config_setting(None, "feature.branch-prefix", "value", Some("   ")).is_err());
        assert!(write_config_setting(None, "pr.title-prefix", "value", Some("   ")).is_err());
        assert!(write_config_setting(None, "unknown.key", "value", Some("x")).is_err());
        assert!(write_config_setting(None, "pr.auto-merge", "bogus", None).is_err());
        assert!(write_config_setting(None, "pr.auto-merge", "value", Some("yes")).is_err());

        // 6. Bool write round-trips and reads back typed.
        write_config_setting(None, "pr.auto-merge", "value", Some("true")).unwrap();
        assert_eq!(
            read_config_settings(None)
                .unwrap()
                .resolved
                .get("pr.auto-merge"),
            Some(&Value::Bool(true))
        );

        match original {
            Some(v) => std::env::set_var("DEVORA_CONFIG_PATH", v),
            None => std::env::remove_var("DEVORA_CONFIG_PATH"),
        }
    }
}
