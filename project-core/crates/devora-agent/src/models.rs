//! The models Claude Code offers: the `models` list of its initialize reply, which every session receives, and which
//! [`discover`] asks for with an initialize-only launch when no session has.
//!
//! It's the CLI's aliases (`opus`, `sonnet`, ...) and what each resolves to today for this account and CLI version, not
//! every model ID the API accepts: older IDs stay free text. A real login's list has the aliases first, then full IDs
//! of other models, older ones included; an API-key-only setup gets just the aliases.
//!
//! Everything that reads an entry goes through [`variant`], since an entry may carry a suffix that asks for a variant
//! of its model (`opus[1m]`).

use crate::protocol::InitializeResponse;
use crate::session::SessionOptions;
use serde_json::{json, Value};
use std::cmp::Reverse;
use std::ffi::OsStr;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::time::timeout;

/// How long the probe waits for the initialize reply, and then for the CLI to exit.
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

/// One model the CLI offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelOption {
    /// What to pass as the model, and to store: an alias such as `opus`, which follows the CLI to newer models.
    pub value: String,
    /// The model ID the alias resolves to today, for showing beside it.
    pub resolved_model: Option<String>,
    pub display_name: String,
    pub description: Option<String>,
    /// The effort levels it supports, lowest first; empty when it takes none.
    pub effort_levels: Vec<String>,
}

/// The CLI's model list, with the CLI version that gave it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelList {
    pub cli_version: Option<String>,
    pub models: Vec<ModelOption>,
    /// What the user says of some of these models ([`Described`]), in their order. Claude Code's reply has none; whoever
    /// hands the list on adds the profile's as they are then, so the names follow the config without another lookup.
    pub described: Vec<Described>,
}

/// A model as the user describes it in their config, for an ID Claude Code lists that Devora wouldn't otherwise know:
/// another provider's model, or one of Claude's under a provider's own ID. It says nothing of an ID that isn't listed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Described {
    /// The ID as Claude Code lists it and as it's asked for, a variant's suffix included.
    pub id: String,
    pub name: String,
    /// With `version`, its place among the model IDs: as one of Claude's tiers (`sonnet`), with that tier's models; as
    /// any other family, before them.
    pub family: String,
    pub version: (u32, u32),
    /// The model names its replies may carry: a reply under one of them is from this model.
    pub answers_as: Vec<String>,
}

/// The models an initialize reply lists. An entry without a `value` is skipped; the other fields are optional.
pub fn decode(reply: &InitializeResponse) -> ModelList {
    let text = |model: &Value, key: &str| model.get(key).and_then(Value::as_str).map(str::to_owned);
    let models = reply
        .models
        .iter()
        .filter_map(|model| {
            let value = text(model, "value")?;
            let effort_levels =
                if model.get("supportsEffort").and_then(Value::as_bool) == Some(false) {
                    vec![]
                } else {
                    model
                        .get("supportedEffortLevels")
                        .and_then(Value::as_array)
                        .map(|levels| {
                            levels
                                .iter()
                                .filter_map(Value::as_str)
                                .map(str::to_owned)
                                .collect()
                        })
                        .unwrap_or_default()
                };
            Some(ModelOption {
                display_name: text(model, "displayName")
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| value.clone()),
                resolved_model: text(model, "resolvedModel"),
                description: text(model, "description"),
                effort_levels,
                value,
            })
        })
        .collect();
    ModelList {
        cli_version: reply
            .extra
            .get("claude_code_version")
            .and_then(Value::as_str)
            .map(str::to_owned),
        models,
        described: vec![],
    }
}

impl ModelOption {
    /// An alias names a model it resolves to (`opus` → `claude-opus-5-5`); every other entry is a full ID. A variant's
    /// suffix ([`variant`]) says nothing either way, since Claude Code keeps it in what an alias resolves to (`opus[1m]`
    /// → `….opus-5-5[1m]`) and drops it from what a full ID does (`claude-fable-5-2[1m]` → `claude-fable-5-2`).
    pub fn is_alias(&self) -> bool {
        self.resolved_model
            .as_ref()
            .is_some_and(|resolved| variant(resolved).0 != variant(&self.value).0)
    }

    /// The full ID it stands for: what an alias resolves to, or the entry itself, a variant's suffix included.
    pub fn model_id(&self) -> &str {
        match &self.resolved_model {
            Some(resolved) if self.is_alias() => resolved,
            _ => &self.value,
        }
    }
}

impl ModelList {
    /// Whether an agent may be set to `model`: what a row of its [`sections`](Self::sections) stores, a model ID dated or
    /// not, so never what [`IGNORED`] names.
    pub fn offers(&self, model: &str) -> bool {
        let sections = self.sections();
        sections
            .aliases
            .iter()
            .chain(&sections.model_ids)
            .any(|row| row.value == model || same_variant(&row.value, model))
    }

    /// What the user says of the model `id`, when Claude Code lists exactly that ID (as an entry, or as what an alias
    /// resolves to).
    fn described(&self, id: &str) -> Option<&Described> {
        self.described
            .iter()
            .find(|described| described.id == id)
            .filter(|_| {
                self.models
                    .iter()
                    .any(|model| model.value == id || model.model_id() == id)
            })
    }

    /// Whether a reply naming its model `reply` can be from the model `id`: its own name ([`same_model`]), or one the
    /// user says it answers as.
    fn answers(&self, id: &str, reply: &str) -> bool {
        same_model(id, reply)
            || self.described(id).is_some_and(|described| {
                described
                    .answers_as
                    .iter()
                    .any(|name| same_model(name, reply))
            })
    }

    /// The model a reply naming its model `reply` is from, for an agent set to `setting`. Several models may answer
    /// under one name (a provider's `[1m]` and plain IDs both as `claude-sonnet-5-5`, beside Claude's own), so, in this
    /// order: the model the agent is set to, if it answers under that name; else the listed model whose own ID that
    /// name is; else the first described model that claims it; else the name as it is.
    pub fn reply_model<'a>(&'a self, setting: &'a str, reply: &'a str) -> &'a str {
        if let Some(set_to) = self
            .resolve(setting)
            .filter(|set_to| self.answers(set_to, reply))
        {
            return set_to;
        }
        let own = self
            .models
            .iter()
            .filter(|model| model.value != "default")
            .map(ModelOption::model_id)
            .find(|id| same_model(id, reply));
        let claimed = || {
            self.described
                .iter()
                .map(|described| described.id.as_str())
                .find(|id| self.described(id).is_some() && self.answers(id, reply))
        };
        own.or_else(claimed).unwrap_or(reply)
    }

    /// The name of the model `id` (a full ID), if Claude Code lists that model: the user's name for it, else Claude
    /// Code's, from its plain entry, or a variant's when the CLI lists only that (`claude-fable-5-2[1m]`, named
    /// "Fable").
    pub fn name_of(&self, id: &str) -> Option<&str> {
        if let Some(described) = self.described(id) {
            return Some(&described.name);
        }
        let named = || {
            self.models
                .iter()
                .filter(|model| model.value != "default" && same_model(model.model_id(), id))
        };
        named()
            .find(|model| variant(&model.value).1.is_none())
            .or_else(|| named().next())
            .map(|model| model.display_name.as_str())
    }

    /// The full ID an agent set to `setting` runs: an alias through the entry the CLI lists for it (which follows the
    /// profile's model tiers), a full ID (one of Claude's, or one the user describes) as itself; none for an alias it
    /// doesn't list.
    pub fn resolve<'a>(&'a self, setting: &'a str) -> Option<&'a str> {
        match self.models.iter().find(|model| model.value == setting) {
            Some(model) => Some(model.resolved_model.as_deref().unwrap_or(&model.value)),
            None => (setting.starts_with("claude-") || self.described(setting).is_some())
                .then_some(setting),
        }
    }

    /// The full ID the `tier`'s alias runs: its plain alias's, or a variant's (`opus[1m]`) when the CLI lists only that.
    fn tier_model(&self, tier: &str) -> Option<&str> {
        self.models
            .iter()
            .find(|model| model.value == tier)
            .or_else(|| {
                self.models
                    .iter()
                    .find(|model| model.is_alias() && variant(&model.value).0 == tier)
            })
            .map(ModelOption::model_id)
    }

    /// The effort levels an agent set to `setting` takes, lowest first: its entry's (an alias, or a full ID with or
    /// without its date), else the entry of the model the setting resolves to; empty when it takes none. None when the
    /// list doesn't know the setting, so nothing is claimed about it.
    pub fn effort_levels(&self, setting: &str) -> Option<&[String]> {
        let resolved = self.resolve(setting).unwrap_or(setting);
        let entry = |same: fn(&str, &str) -> bool, of: fn(&ModelOption) -> &str, id| {
            self.models.iter().find(|model| same(of(model), id))
        };
        // A variant's levels are its own entry's, never the plain model's while the variant is listed.
        entry(same_variant, |model| &model.value, setting)
            .or_else(|| entry(same_variant, ModelOption::model_id, resolved))
            .or_else(|| entry(same_model, ModelOption::model_id, resolved))
            .map(|model| model.effort_levels.as_slice())
    }

    /// Whether a reply from `model` is what an agent set to `setting` runs: what the setting resolves to, or for
    /// `opusplan` its Opus or its Sonnet. A setting this list can't resolve expects anything, rather than a guess. A
    /// reply names its model without a variant's suffix, so one from the plain model is what a variant expects too:
    /// which variant answered can't be told. A model the user describes may answer under other names ([`Described`]).
    pub fn expects(&self, setting: &str, model: &str) -> bool {
        if same_model(setting, model) {
            return true;
        }
        if setting == "opusplan" {
            return ["opus", "sonnet"].iter().any(|tier| {
                self.tier_model(tier)
                    .is_some_and(|resolved| self.answers(resolved, model))
            });
        }
        self.resolve(setting)
            .is_none_or(|resolved| self.answers(resolved, model))
    }

    /// The list as every model field shows it: the tiers Claude Code's aliases name, then every model by its version.
    ///
    /// - **Aliases**, picking one stores the alias, which follows Claude Code to newer models: those Devora doesn't know as
    ///   a tier first, alphabetically (a new tier is shown, not hidden), then Fable, Opus, Sonnet and Haiku. Each reads
    ///   "Opus (currently 5.5)": the tier, then what it resolves to today, without repeating the tier's word ("Haiku
    ///   (currently Sonnet 5.5)" when the profile points Haiku at Sonnet; the ID when Claude Code gives no name). A
    ///   variant of a tier (`opus[1m]`, [`variant`]) is a row of that tier, after the plain alias, in Claude Code's order
    ///   and under Claude Code's own name for it ("Opus (1M context)").
    /// - **Model IDs**, picking one pins that version: each model once, the ones the aliases resolve to included, by major
    ///   version (newest first), then tier, then version (newest first); an ID that doesn't read as Claude's model naming
    ///   goes last, alphabetically.
    /// - A model the user describes ([`Described`]) goes by their name for it, here and in a tier's "currently …", and
    ///   by the family and version they give it: with Claude's models when the family is one of Claude's tiers, and
    ///   otherwise before them all, by family, then version (newest first).
    ///
    /// Neither shows what [`IGNORED`] names.
    pub fn sections(&self) -> ModelSections {
        let shown = self
            .models
            .iter()
            .filter(|model| !IGNORED.contains(&model.value.as_str()));
        let mut aliases: Vec<&ModelOption> =
            shown.clone().filter(|model| model.is_alias()).collect();
        // Stable, so a tier's variants keep the order Claude Code lists them in.
        aliases.sort_by(|a, b| alias_order(&a.value, &b.value));
        let mut model_ids: Vec<ModelRow> = Vec::new();
        // A model's own entry names it best; an alias's name stands in for a model Claude Code lists only by its alias.
        for model in shown
            .clone()
            .filter(|model| !model.is_alias())
            .chain(aliases.iter().copied())
        {
            let id = model.model_id();
            if model_ids.iter().any(|row| row.model_id == id) {
                continue;
            }
            let name = self.model_name(model);
            model_ids.push(ModelRow {
                value: id.to_owned(),
                label: name.unwrap_or(id).to_owned(),
                model_id: id.to_owned(),
            });
        }
        model_ids.sort_by(|a, b| {
            self.place(&a.model_id)
                .cmp(&self.place(&b.model_id))
                .then_with(|| a.model_id.cmp(&b.model_id))
        });
        ModelSections {
            aliases: aliases
                .into_iter()
                .map(|model| ModelRow {
                    value: model.value.clone(),
                    label: self.alias_label(model),
                    model_id: model.model_id().to_owned(),
                })
                .collect(),
            model_ids,
        }
    }

    /// The user's name for `model`, else the one Claude Code gives it, unless that's only the tier's word (an API-key
    /// login names `opus` just "Opus").
    fn model_name<'a>(&'a self, model: &'a ModelOption) -> Option<&'a str> {
        if let Some(described) = self.described(model.model_id()) {
            return Some(&described.name);
        }
        let name = model.display_name.trim();
        (!name.is_empty() && !name.eq_ignore_ascii_case(&model.value)).then_some(name)
    }

    /// "Opus (currently 5.5)": the alias as a tier's name, then what it resolves to, without the tier's word again. A
    /// variant (`opus[1m]`) is "Opus (1M context)", as Claude Code names it.
    fn alias_label(&self, model: &ModelOption) -> String {
        // Claude Code's name for a variant already says what the suffix means.
        if variant(&model.value).1.is_some() {
            return model.display_name.clone();
        }
        let tier = capitalized(&model.value);
        let current = match self.model_name(model) {
            Some(name) => name.strip_prefix(&format!("{tier} ")).unwrap_or(name),
            None => model.model_id(),
        };
        format!("{tier} (currently {current})")
    }

    /// Where the model `id` goes among the model IDs; a model comes before its variants there (`claude-fable-5-2`, then
    /// `claude-fable-5-2[1m]`), by their IDs.
    fn place<'a>(&'a self, id: &'a str) -> Place<'a> {
        let claude = |generation: Generation| {
            Place::Claude(
                Reverse(generation.version.0),
                generation.tier,
                Reverse(generation.version),
            )
        };
        match self.described(id) {
            Some(described) => match Generation::tier(&described.family) {
                Some(tier) => claude(Generation {
                    version: described.version,
                    tier,
                }),
                None => Place::Family(&described.family, Reverse(described.version)),
            },
            None => Generation::of(id).map_or(Place::Other, claude),
        }
    }

    /// The aliases Claude Code lists that Devora doesn't know as a tier (and doesn't ignore): a new tier, shown first.
    pub fn unknown_aliases(&self) -> Vec<&str> {
        self.models
            .iter()
            .filter(|model| model.is_alias() && !IGNORED.contains(&model.value.as_str()))
            .map(|model| model.value.as_str())
            .filter(|alias| !Generation::TIERS.contains(&variant(alias).0))
            .collect()
    }
}

/// What Claude Code lists that no model field shows: its own `default`, a choice rather than a model, and `opusplan`,
/// which Devora's agents don't offer (`ccc`'s Default model setting still stores it).
pub const IGNORED: [&str; 2] = ["default", "opusplan"];

/// One row of a model field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelRow {
    /// What picking it stores: an alias for a tier, a full ID for a model.
    pub value: String,
    pub label: String,
    /// The model it runs today, a full ID.
    pub model_id: String,
}

/// A model list as every model field shows it ([`ModelList::sections`]). An agent's model field is offered both
/// sections; a model tier's field only `model_ids`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelSections {
    pub aliases: Vec<ModelRow>,
    pub model_ids: Vec<ModelRow>,
}

impl ModelSections {
    /// The row storing exactly what's `typed` into a model field, ignoring case and surrounding spaces: what the field
    /// holds rather than searches for. A picker highlights it, since [`Self::narrowed`] then shows every row.
    pub fn exact(&self, typed: &str) -> Option<&ModelRow> {
        let typed = typed.trim().to_lowercase();
        self.aliases
            .iter()
            .chain(&self.model_ids)
            .find(|row| row.value.to_lowercase() == typed)
    }

    /// The rows that match what's `typed` into a model field, so every field narrows alike: a tier by its own name ("son"
    /// finds Sonnet, not "Haiku (currently Sonnet 5.5)"), a model by its name or ID, ignoring case. A field holding exactly
    /// a value one row stores (as the New Agent field opens with `opus`) has typed nothing yet, so every row shows.
    pub fn narrowed(&self, typed: &str) -> ModelSections {
        if self.exact(typed).is_some() {
            return self.clone();
        }
        let typed = typed.trim().to_lowercase();
        if typed.is_empty() {
            return self.clone();
        }
        let has = |text: &str| text.to_lowercase().contains(&typed);
        ModelSections {
            aliases: self
                .aliases
                .iter()
                .filter(|row| has(&row.value))
                .cloned()
                .collect(),
            model_ids: self
                .model_ids
                .iter()
                .filter(|row| has(&row.label) || has(&row.model_id))
                .cloned()
                .collect(),
        }
    }
}

fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// Aliases Devora doesn't know as a tier first, alphabetically, then the tiers in their order; within a tier, the plain
/// alias before its variants, which compare equal.
fn alias_order(first: &str, second: &str) -> std::cmp::Ordering {
    let ((first, first_suffix), (second, second_suffix)) = (variant(first), variant(second));
    let tier = |alias: &str| Generation::TIERS.iter().position(|tier| *tier == alias);
    match (tier(first), tier(second)) {
        (Some(a), Some(b)) => a.cmp(&b),
        (Some(_), None) => std::cmp::Ordering::Greater,
        (None, Some(_)) => std::cmp::Ordering::Less,
        (None, None) => first.cmp(second),
    }
    .then(first_suffix.is_some().cmp(&second_suffix.is_some()))
}

/// Where a model goes among the model IDs, first to last, and within each by what it holds.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Place<'a> {
    /// One the user describes in a family that isn't one of Claude's tiers: by family, then version, newest first.
    Family(&'a str, Reverse<(u32, u32)>),
    /// Claude's, or one described in one of Claude's tiers: by major version (newest first), then tier, then version
    /// (newest first).
    Claude(Reverse<u32>, usize, Reverse<(u32, u32)>),
    /// Any other ID.
    Other,
}

struct Generation {
    version: (u32, u32),
    tier: usize,
}

impl Generation {
    const TIERS: [&str; 4] = ["fable", "opus", "sonnet", "haiku"];

    /// The place of the tier `family` names, in any case, among Claude's tiers.
    fn tier(family: &str) -> Option<usize> {
        Self::TIERS
            .iter()
            .position(|tier| tier.eq_ignore_ascii_case(family))
    }

    /// A variant (`claude-fable-5-2[1m]`) is of its model's generation.
    fn of(id: &str) -> Option<Self> {
        let mut parts = variant(id).0.split('-');
        if parts.next()? != "claude" {
            return None;
        }
        let family = parts.next()?;
        let tier = Self::TIERS.iter().position(|tier| *tier == family)?;
        let major = parts.next()?.parse().ok()?;
        // A date suffix (`-20251001`) isn't a minor version.
        let minor = parts
            .next()
            .and_then(|part| part.parse().ok())
            .filter(|minor| *minor < 1000)
            .unwrap_or(0);
        Some(Self {
            version: (major, minor),
            tier,
        })
    }
}

/// Launches the CLI as `options` describe a session (its program, directory, environment and settings, so its login and
/// tier settings are the ones an agent would have), asks only for its initialize reply, and closes its input, after which
/// it exits by itself. The launch starts none of the user's MCP servers, plugins' servers or hooks
/// (`--strict-mcp-config`, `disableAllHooks`) and saves no session (`--no-session-persistence`); not `--bare`, which
/// ignores the OAuth login. The pinned-CLI suite proves all of that against a setup where a plain launch starts each
/// one.
pub async fn discover(options: &SessionOptions) -> Result<ModelList, String> {
    initialize(options, "list its models")
        .await
        .map(|reply| decode(&reply))
}

/// [`discover`]'s initialize-only launch, for the whole reply; `purpose` ("list its models") says in an error what it
/// was asked for. The launch's plugins are loaded (`--plugin-dir`, Judgess aside, as a session does), since their
/// commands are in the reply.
pub async fn initialize(
    options: &SessionOptions,
    purpose: &str,
) -> Result<InitializeResponse, String> {
    let mut settings = options
        .settings
        .as_object()
        .cloned()
        .ok_or("settings must be a JSON object")?;
    settings.insert("disableAllHooks".into(), json!(true));
    let settings = serde_json::to_string(&settings).map_err(|error| error.to_string())?;
    let mut child = tokio::process::Command::new(&options.program)
        .args([
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--strict-mcp-config",
            "--no-session-persistence",
            "--settings",
            &settings,
        ])
        .args(
            options
                .plugins
                .iter()
                .filter(|plugin| plugin.name != "judgess")
                .flat_map(|plugin| [OsStr::new("--plugin-dir"), plugin.directory.as_os_str()]),
        )
        .env_clear()
        .envs(&options.environment)
        .current_dir(&options.working_directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| format!("couldn't start Claude to {purpose}: {error}"))?;
    let mut input = child.stdin.take().ok_or("Claude's input isn't piped")?;
    let mut output =
        BufReader::new(child.stdout.take().ok_or("Claude's output isn't piped")?).lines();
    let request = json!({"type": "control_request", "request_id": "devora-models", "request": {"subtype": "initialize", "hooks": {}}});
    let reply = timeout(PROBE_TIMEOUT, async {
        input
            .write_all(format!("{request}\n").as_bytes())
            .await
            .map_err(|error| format!("couldn't ask Claude to {purpose}: {error}"))?;
        while let Some(line) = output
            .next_line()
            .await
            .map_err(|error| error.to_string())?
        {
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if message["type"] == "control_response"
                && message["response"]["request_id"] == "devora-models"
            {
                if message["response"]["subtype"] != "success" {
                    return Err(format!(
                        "Claude refused to {purpose}: {}",
                        message["response"]["error"]
                    ));
                }
                let reply: InitializeResponse =
                    serde_json::from_value(message["response"]["response"].clone())
                        .map_err(|error| format!("invalid initialize response: {error}"))?;
                return Ok(reply);
            }
        }
        Err(format!("Claude exited before it could {purpose}"))
    })
    .await
    .map_err(|_| format!("Claude took too long to {purpose}"))??;
    // Closing its input ends it, and it cleans up after itself.
    drop(input);
    if timeout(PROBE_TIMEOUT, child.wait()).await.is_err() {
        let _ = child.kill().await;
    }
    Ok(reply)
}

/// The version the CLI reports (`claude --version`, as in "2.1.326 (Claude Code)"), with the session's environment.
pub async fn cli_version(options: &SessionOptions) -> Result<String, String> {
    let output = timeout(
        PROBE_TIMEOUT,
        tokio::process::Command::new(&options.program)
            .arg("--version")
            .env_clear()
            .envs(&options.environment)
            .current_dir(&options.working_directory)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| "Claude took too long to report its version".to_owned())?
    .map_err(|error| format!("couldn't ask Claude for its version: {error}"))?;
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .next()
        .map(str::to_owned)
        .filter(|_| output.status.success())
        .ok_or_else(|| format!("Claude's --version exited with {}", output.status))
}

/// An entry of Claude Code's model list as its model and the bracketed suffix that asks for a variant of it:
/// `claude-fable-5-2[1m]` is `claude-fable-5-2` with `[1m]` (its 1M-token context window), and `opus[1m]` the Opus tier
/// with it. An entry that doesn't end in one whole `[…]` after a model (`opus[`, `[1m]`, `opus[]`) is left whole.
///
/// The suffix is what asks for the variant, so whatever is stored or passed to Claude Code keeps the entry as listed;
/// this only reads it.
///
/// To an API-key login the pinned CLI lists no entry with a suffix: only what an alias resolves to carries one, when
/// its tier points at another provider's `[1m]` model (the pinned-CLI suite asserts both). So a suffixed entry rests on
/// listings recorded from a subscription login (the fixtures' `claude-2.1.328/models-*.json`).
pub fn variant(entry: &str) -> (&str, Option<&str>) {
    let Some(open) = entry.find('[') else {
        return (entry, None);
    };
    let (model, suffix) = entry.split_at(open);
    let inside = &suffix[1..];
    let whole = inside.len() > 1
        && inside.ends_with(']')
        && !inside[..inside.len() - 1].contains(['[', ']']);
    if model.is_empty() || !whole {
        return (entry, None);
    }
    (model, Some(suffix))
}

/// Whether two model IDs name the same model: equal, or equal but for a snapshot date at the end, or for a variant's
/// suffix ([`variant`]). The API answers a request for an undated ID with its dated snapshot (`claude-sonnet-4-5` with
/// `claude-sonnet-4-5-20250929`), and a reply names its model without the suffix it was asked for with.
pub fn same_model(a: &str, b: &str) -> bool {
    a == b || undated(variant(a).0) == undated(variant(b).0)
}

/// Whether two model IDs ask for the same thing: the same model ([`same_model`]) and the same variant of it. What an
/// agent may be set to goes by this, since `claude-fable-5-2` asks for something `claude-fable-5-2[1m]` doesn't.
fn same_variant(a: &str, b: &str) -> bool {
    same_model(a, b) && variant(a).1 == variant(b).1
}

/// `id` without a snapshot date at its end (`-20250929`).
fn undated(id: &str) -> &str {
    match id.rsplit_once('-') {
        Some((base, date)) if date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) => base,
        _ => id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(models: Value) -> InitializeResponse {
        serde_json::from_value(
            json!({"commands": [], "models": models, "claude_code_version": "2.1.326"}),
        )
        .unwrap()
    }

    #[test]
    fn the_cli_2_1_326_reply_decodes_to_its_aliases_with_what_they_resolve_to() {
        let list = decode(&reply(json!([
            {"value": "default", "resolvedModel": "claude-opus-5-5", "displayName": "Default (recommended)", "supportsEffort": true, "supportedEffortLevels": ["low", "medium", "high", "xhigh", "max"]},
            {"value": "opus", "resolvedModel": "claude-opus-5-5", "displayName": "Opus", "description": "For complex work", "supportsEffort": true, "supportedEffortLevels": ["low", "medium", "high", "xhigh", "max"]},
            {"value": "haiku", "resolvedModel": "claude-haiku-5-5", "displayName": "Haiku", "supportsEffort": false, "supportedEffortLevels": ["low"]},
        ])));
        assert_eq!(list.cli_version.as_deref(), Some("2.1.326"));
        assert_eq!(
            list.models
                .iter()
                .map(|m| m.value.as_str())
                .collect::<Vec<_>>(),
            ["default", "opus", "haiku"]
        );
        let opus = &list.models[1];
        assert_eq!(opus.resolved_model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(opus.display_name, "Opus");
        assert_eq!(opus.description.as_deref(), Some("For complex work"));
        assert_eq!(
            opus.effort_levels,
            ["low", "medium", "high", "xhigh", "max"]
        );
        assert!(
            list.models[2].effort_levels.is_empty(),
            "no effort when it says it takes none"
        );
    }

    /// A real login's list (recorded with CLI 2.1.312): the aliases, then full IDs of other models, older ones included.
    #[test]
    fn a_recorded_session_lists_the_aliases_then_full_model_ids() {
        let line = include_str!("../tests/fixtures/claude-2.1.312/basic.jsonl")
            .lines()
            .nth(1)
            .unwrap();
        let message: Value = serde_json::from_str(line).unwrap();
        let reply: InitializeResponse =
            serde_json::from_value(message["msg"]["response"]["response"].clone()).unwrap();
        let list = decode(&reply);
        assert_eq!(list.cli_version.as_deref(), Some("2.1.312"));
        let values: Vec<_> = list.models.iter().map(|m| m.value.as_str()).collect();
        assert_eq!(
            &values[..5],
            ["default", "opus", "sonnet", "fable", "haiku"]
        );
        assert!(values.contains(&"claude-opus-4-8"), "{values:?}");
        let sonnet = &list.models[2];
        assert_eq!(
            (
                sonnet.resolved_model.as_deref(),
                sonnet.display_name.as_str()
            ),
            (Some("claude-sonnet-5-5"), "Sonnet 5.5")
        );
    }

    fn option(value: &str, resolved: &str, name: &str) -> ModelOption {
        ModelOption {
            value: value.into(),
            resolved_model: Some(resolved.into()),
            display_name: name.into(),
            description: None,
            effort_levels: vec![],
        }
    }

    fn tiers(opus: &str) -> ModelList {
        ModelList {
            cli_version: Some("2.1.326".into()),
            described: vec![],
            models: vec![
                option("default", opus, "Default (recommended)"),
                option("opus", opus, "Opus 5.5"),
                option("sonnet", "claude-sonnet-5-5", "Sonnet 5.5"),
                option("claude-opus-4-8", "claude-opus-4-8", "Opus 4.8"),
                option("claude-sonnet-4-5", "claude-sonnet-4-5", "Sonnet 4.5"),
            ],
        }
    }

    #[test]
    fn a_reply_is_expected_from_what_the_setting_resolves_to_under_the_profiles_tiers() {
        let list = tiers("claude-opus-5-5");
        assert!(list.expects("opus", "claude-opus-5-5"));
        assert!(!list.expects("opus", "claude-sonnet-5-5"), "a fallback");
        assert!(list.expects("claude-opus-4-8", "claude-opus-4-8"));
        assert!(!list.expects("claude-opus-4-8", "claude-opus-5-5"));
        // Asked for an undated ID, the API answers with its dated snapshot.
        assert!(list.expects("claude-sonnet-4-5", "claude-sonnet-4-5-20250929"));
        assert!(!list.expects("claude-sonnet-4-5", "claude-sonnet-5-5"));
        // The profile pins the Opus tier to an older model: a reply from it is what the agent runs.
        let pinned = tiers("claude-opus-4-8");
        assert!(pinned.expects("opus", "claude-opus-4-8"));
        assert!(!pinned.expects("opus", "claude-opus-5-5"));
    }

    #[test]
    fn opusplan_expects_its_opus_and_its_sonnet_and_an_unknown_alias_expects_anything() {
        let list = tiers("claude-opus-5-5");
        assert!(list.expects("opusplan", "claude-opus-5-5"));
        assert!(list.expects("opusplan", "claude-sonnet-5-5"));
        assert!(!list.expects("opusplan", "claude-haiku-5-5"));
        assert!(
            list.expects("some-future-alias", "claude-haiku-5-5"),
            "no guess"
        );
    }

    #[test]
    fn the_effort_levels_a_setting_takes_are_its_entrys_or_its_resolved_models() {
        let levels = |levels: &[&str]| levels.iter().map(|l| l.to_string()).collect::<Vec<_>>();
        let mut list = tiers("claude-opus-5-5");
        for model in &mut list.models {
            model.effort_levels = match model.value.as_str() {
                "claude-sonnet-4-5" => vec![],
                "claude-opus-4-8" => levels(&["low", "medium", "high", "max"]),
                _ => levels(&["low", "medium", "high", "xhigh", "max"]),
            };
        }
        assert_eq!(
            list.effort_levels("opus").unwrap(),
            levels(&["low", "medium", "high", "xhigh", "max"])
        );
        assert_eq!(
            list.effort_levels("claude-opus-4-8").unwrap(),
            levels(&["low", "medium", "high", "max"])
        );
        assert_eq!(
            list.effort_levels("claude-opus-5-5").unwrap(),
            levels(&["low", "medium", "high", "xhigh", "max"]),
            "a full ID an alias resolves to"
        );
        assert!(
            list.effort_levels("claude-sonnet-4-5-20250929")
                .unwrap()
                .is_empty(),
            "a dated ID, of a model that takes none"
        );
        assert_eq!(
            list.effort_levels("claude-made-up-9"),
            None,
            "nothing claimed"
        );
    }

    #[test]
    fn an_agent_may_be_set_only_to_what_the_model_fields_offer() {
        let mut list = tiers("claude-opus-5-5");
        list.models
            .push(option("opusplan", "claude-opus-5-5", "Opus Plan Mode"));
        for offered in [
            "opus",
            "claude-opus-5-5",
            "claude-opus-4-8",
            "claude-sonnet-4-5-20250929",
        ] {
            assert!(list.offers(offered), "{offered}");
        }
        for refused in ["default", "opusplan", "haiku", "claude-made-up-9"] {
            assert!(!list.offers(refused), "{refused}");
        }
    }

    #[test]
    fn a_model_is_named_as_the_cli_names_it_a_dated_snapshot_included() {
        let list = tiers("claude-opus-5-5");
        assert_eq!(
            list.name_of("claude-opus-5-5"),
            Some("Opus 5.5"),
            "not Claude Code's default"
        );
        assert_eq!(list.name_of("claude-opus-4-8"), Some("Opus 4.8"));
        assert_eq!(
            list.name_of("claude-sonnet-4-5-20250929"),
            Some("Sonnet 4.5"),
            "a dated snapshot is its undated model"
        );
        assert_eq!(list.name_of("claude-haiku-4-5-20251001"), None);
        assert!(same_model(
            "claude-sonnet-4-5",
            "claude-sonnet-4-5-20250929"
        ));
        assert!(!same_model("claude-opus-4-8", "claude-opus-4-7"));
    }

    /// A subscription's list, as Claude Code 2.1.312 gave it: its aliases, then other models' full IDs.
    fn subscription() -> ModelList {
        ModelList {
            cli_version: Some("2.1.312".into()),
            described: vec![],
            models: vec![
                option("default", "claude-opus-5-5", "Default (recommended)"),
                option("opus", "claude-opus-5-5", "Opus 5.5"),
                option("sonnet", "claude-sonnet-5-5", "Sonnet 5.5"),
                option("haiku", "claude-haiku-5-5", "Haiku 5.5"),
                option(
                    "claude-haiku-4-5-20251001",
                    "claude-haiku-4-5-20251001",
                    "Haiku 4.5",
                ),
                option("claude-opus-4-8", "claude-opus-4-8", "Opus 4.8"),
                option("claude-sonnet-4-6", "claude-sonnet-4-6", "Sonnet 4.6"),
            ],
        }
    }

    #[test]
    fn the_aliases_read_as_tiers_new_ones_first_and_the_ignored_values_appear_nowhere() {
        let list = ModelList {
            cli_version: Some("2.1.329".into()),
            described: vec![],
            models: vec![
                option("default", "claude-opus-5-5", "Default (recommended)"),
                option("opusplan", "claude-opus-5-5", "Opus Plan"),
                option("haiku", "claude-sonnet-5-5", "Sonnet 5.5"),
                option("sonnet", "claude-sonnet-5-5", "Sonnet 5.5"),
                option("opus", "claude-opus-5-5", "Opus"),
                option("fable", "claude-fable-5-2", "Fable 5.2"),
                option("zest", "claude-zest-1-9", "Zest 1.9"),
                option("ace", "claude-ace-2-2", "Ace 2.2"),
            ],
        };
        let sections = list.sections();
        let labels: Vec<&str> = sections
            .aliases
            .iter()
            .map(|row| row.label.as_str())
            .collect();
        assert_eq!(
            labels,
            [
                "Ace (currently 2.2)",
                "Zest (currently 1.9)",
                "Fable (currently 5.2)",
                "Opus (currently claude-opus-5-5)",
                "Sonnet (currently 5.5)",
                "Haiku (currently Sonnet 5.5)",
            ],
            "new tiers first; a name that's only the tier's word shows the ID"
        );
        assert_eq!(
            sections.aliases[5].value, "haiku",
            "picking a tier stores its alias"
        );
        let all: Vec<&str> = sections
            .aliases
            .iter()
            .chain(&sections.model_ids)
            .map(|row| row.value.as_str())
            .collect();
        assert!(
            !all.contains(&"default") && !all.contains(&"opusplan"),
            "{all:?}"
        );
        assert_eq!(list.unknown_aliases(), ["zest", "ace"]);
    }

    #[test]
    fn typing_narrows_a_tier_by_its_own_name_and_a_model_by_its_name_or_id() {
        let row = |value: &str, label: &str, id: &str| ModelRow {
            value: value.into(),
            label: label.into(),
            model_id: id.into(),
        };
        let sections = ModelSections {
            aliases: vec![
                row("sonnet", "Sonnet (currently 5.5)", "claude-sonnet-5-5"),
                row("haiku", "Haiku (currently Sonnet 5.5)", "claude-sonnet-5-5"),
            ],
            model_ids: vec![
                row("claude-sonnet-5-5", "Sonnet 5.5", "claude-sonnet-5-5"),
                row("claude-opus-4-8", "Opus 4.8", "claude-opus-4-8"),
            ],
        };
        let values = |narrowed: ModelSections| -> Vec<String> {
            narrowed
                .aliases
                .into_iter()
                .chain(narrowed.model_ids)
                .map(|row| row.value)
                .collect()
        };
        assert_eq!(
            values(sections.narrowed("SON")),
            ["sonnet", "claude-sonnet-5-5"],
            "not Haiku, whose tier is another's name"
        );
        assert_eq!(
            values(sections.narrowed("4.8")),
            ["claude-opus-4-8"],
            "by name"
        );
        assert_eq!(
            values(sections.narrowed("opus-4")),
            ["claude-opus-4-8"],
            "by ID"
        );
        assert_eq!(
            values(sections.narrowed("haiku")).len(),
            4,
            "a picked value shows every row"
        );
        assert!(values(sections.narrowed("nothing-like-it")).is_empty());
        let exact = |typed: &str| sections.exact(typed).map(|row| row.value.as_str());
        assert_eq!(exact("claude-sonnet-5-5"), Some("claude-sonnet-5-5"));
        assert_eq!(
            exact(" Claude-Sonnet-5-5 "),
            Some("claude-sonnet-5-5"),
            "ignoring case and surrounding spaces, as narrowing does"
        );
        assert_eq!(exact("HAIKU"), Some("haiku"));
        assert_eq!(exact("son"), None, "a search, not a value");
        assert_eq!(exact(""), None);
    }

    #[test]
    fn every_model_appears_once_by_its_version_by_major_then_tier_then_newest() {
        let mut list = subscription();
        list.models.extend([
            option("fable", "claude-fable-5-2", "Fable 5.2"),
            option("claude-fable-5-1", "claude-fable-5-1", "Fable 5.1"),
            option("claude-opus-5", "claude-opus-5", "Opus 5"),
            option("claude-sonnet-5", "claude-sonnet-5", "Sonnet 5"),
            option("claude-opus-4-7", "claude-opus-4-7", "Opus 4.7"),
            option("zeta-model", "zeta-model", "Zeta"),
            option("alpha-model", "alpha-model", ""),
        ]);
        let rows = list.sections().model_ids;
        let labels: Vec<&str> = rows.iter().map(|row| row.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Fable 5.2",
                "Fable 5.1",
                "Opus 5.5",
                "Opus 5",
                "Sonnet 5.5",
                "Sonnet 5",
                "Haiku 5.5",
                "Opus 4.8",
                "Opus 4.7",
                "Sonnet 4.6",
                "Haiku 4.5",
                "alpha-model",
                "Zeta",
            ],
            "the current models included, once; what doesn't read as Claude's naming last"
        );
        assert_eq!(
            rows[2].value, "claude-opus-5-5",
            "picking a model pins its version"
        );
    }

    #[test]
    fn an_entry_without_a_value_is_skipped_and_the_rest_are_optional() {
        let list = decode(&reply(
            json!([{"displayName": "Nameless"}, {"value": "fable"}, {"value": "claude-next", "displayName": ""}]),
        ));
        assert_eq!(list.models.len(), 2);
        assert_eq!(
            list.models[1].display_name, "claude-next",
            "an empty name is no name"
        );
        let fable = &list.models[0];
        assert_eq!(
            fable.display_name, "fable",
            "the value stands in for a missing display name"
        );
        assert_eq!(fable.resolved_model, None);
        assert!(fable.effort_levels.is_empty());
    }

    #[test]
    fn an_entry_is_its_model_and_the_bracketed_suffix_that_asks_for_a_variant() {
        assert_eq!(variant("opus[1m]"), ("opus", Some("[1m]")));
        assert_eq!(
            variant("claude-fable-5-2[1m]"),
            ("claude-fable-5-2", Some("[1m]"))
        );
        assert_eq!(variant("claude-fable-5-2"), ("claude-fable-5-2", None));
        // Not one whole suffix after a model: left whole, never half-read.
        for whole in [
            "opus[",
            "[1m]",
            "opus[]",
            "opus[1m",
            "opus[1m]x",
            "opus[1[m]]",
            "opus]1m[",
        ] {
            assert_eq!(variant(whole), (whole, None), "{whole}");
        }
    }

    /// A tier's variant beside its plain alias, as Claude Code lists `opus[1m]` when a `[1m]` model is behind the tier.
    fn with_variants() -> ModelList {
        let mut list = subscription();
        list.models.insert(
            1,
            option("opus[1m]", "claude-opus-5-5", "Opus (1M context)"),
        );
        list.models.insert(
            1,
            option("opus[2m]", "claude-opus-5-5", "Opus (2M context)"),
        );
        list
    }

    #[test]
    fn a_tiers_variant_is_a_row_of_that_tier_after_the_plain_alias_in_claude_codes_order() {
        let list = with_variants();
        let aliases: Vec<_> = list
            .sections()
            .aliases
            .into_iter()
            .map(|row| (row.value, row.label))
            .collect();
        assert_eq!(
            aliases,
            [
                ("opus", "Opus (currently 5.5)"),
                ("opus[2m]", "Opus (2M context)"),
                ("opus[1m]", "Opus (1M context)"),
                ("sonnet", "Sonnet (currently 5.5)"),
                ("haiku", "Haiku (currently 5.5)"),
            ]
            .map(|(value, label)| (value.to_owned(), label.to_owned()))
        );
        assert!(list.unknown_aliases().is_empty(), "no new tier");

        // With only the variant listed, it's still the Opus row, between Fable's and Sonnet's.
        let mut only = with_variants();
        only.models
            .retain(|model| !["opus", "opus[2m]"].contains(&model.value.as_str()));
        only.models
            .push(option("fable", "claude-fable-5-2", "Fable 5.2"));
        let values: Vec<_> = only
            .sections()
            .aliases
            .into_iter()
            .map(|row| row.value)
            .collect();
        assert_eq!(values, ["fable", "opus[1m]", "sonnet", "haiku"]);
    }

    #[test]
    fn a_models_variant_sorts_where_its_model_does_the_plain_one_first() {
        let mut list = subscription();
        for id in [
            "claude-fable-5-2[1m]",
            "claude-fable-5-2",
            "claude-fable-4-9",
        ] {
            list.models.push(option(id, id, "Fable"));
        }
        let ids: Vec<_> = list
            .sections()
            .model_ids
            .into_iter()
            .map(|row| row.value)
            .collect();
        assert_eq!(
            ids,
            [
                "claude-fable-5-2",
                "claude-fable-5-2[1m]",
                "claude-opus-5-5",
                "claude-sonnet-5-5",
                "claude-haiku-5-5",
                "claude-fable-4-9",
                "claude-opus-4-8",
                "claude-sonnet-4-6",
                "claude-haiku-4-5-20251001",
            ]
        );
    }

    #[test]
    fn a_reply_names_its_model_without_the_suffix_so_a_variant_expects_its_model() {
        let mut list = with_variants();
        list.models.push(option(
            "claude-fable-5-2[1m]",
            "claude-fable-5-2[1m]",
            "Fable",
        ));
        assert!(same_model("claude-fable-5-2[1m]", "claude-fable-5-2"));
        assert!(same_model(
            "claude-haiku-4-5[1m]",
            "claude-haiku-4-5-20251001"
        ));
        assert!(list.expects("claude-fable-5-2[1m]", "claude-fable-5-2"));
        assert!(
            !list.expects("claude-fable-5-2[1m]", "claude-opus-5-5"),
            "another model"
        );
        assert!(list.expects("opus[1m]", "claude-opus-5-5"));
        assert!(!list.expects("opus[1m]", "claude-sonnet-5-5"), "a fallback");
        // The reply's model is named from the only entry that lists it, a variant's.
        assert_eq!(list.name_of("claude-fable-5-2"), Some("Fable"));
        // And from the plain entry when both are listed, whichever comes first.
        assert_eq!(list.name_of("claude-opus-5-5"), Some("Opus 5.5"));

        // `opusplan` runs the Opus tier, which only a variant may list.
        list.models
            .retain(|model| !["opus", "opus[2m]"].contains(&model.value.as_str()));
        assert!(list.expects("opusplan", "claude-opus-5-5"));
        assert!(list.expects("opusplan", "claude-sonnet-5-5"));
        assert!(!list.expects("opusplan", "claude-haiku-5-5"));
    }

    #[test]
    fn a_variant_is_offered_and_takes_effort_as_itself_not_as_its_model() {
        let levels = |levels: &[&str]| levels.iter().map(|l| l.to_string()).collect::<Vec<_>>();
        let mut list = with_variants();
        for id in ["claude-fable-5-2[1m]", "claude-sonnet-4-6[1m]"] {
            list.models.push(option(id, id, "A variant"));
        }
        for model in &mut list.models {
            model.effort_levels = match variant(&model.value).1 {
                Some(_) => levels(&["low", "high"]),
                None => levels(&["low", "medium", "high", "max"]),
            };
        }
        assert!(list.offers("claude-fable-5-2[1m]"));
        assert!(list.offers("opus[1m]"));
        // The suffix asks for something the plain model isn't, so listing one offers only that one.
        assert!(
            !list.offers("claude-fable-5-2"),
            "only its variant is listed"
        );
        assert!(
            !list.offers("claude-opus-4-8[1m]"),
            "only the plain model is listed"
        );
        assert!(!list.offers("sonnet[1m]"));
        assert_eq!(list.sections().exact("claude-fable-5-2"), None);
        assert_eq!(
            list.sections()
                .narrowed("claude-fable-5-2")
                .model_ids
                .iter()
                .map(|row| row.value.as_str())
                .collect::<Vec<_>>(),
            ["claude-fable-5-2[1m]"],
            "a search result, not what the field holds"
        );

        assert_eq!(
            list.effort_levels("opus[1m]").unwrap(),
            levels(&["low", "high"])
        );
        assert_eq!(
            list.effort_levels("claude-sonnet-4-6[1m]").unwrap(),
            levels(&["low", "high"]),
            "its own entry's, with the plain model listed too"
        );
        assert_eq!(
            list.effort_levels("claude-sonnet-4-6").unwrap(),
            levels(&["low", "medium", "high", "max"])
        );
    }

    /// A listing recorded from a subscription login (the fixtures' `claude-2.1.328/models-*.json`).
    fn recorded(listing: &str) -> ModelList {
        decode(&reply(serde_json::from_str(listing).unwrap()))
    }

    fn row_values(rows: Vec<ModelRow>) -> Vec<(String, String)> {
        rows.into_iter().map(|row| (row.value, row.label)).collect()
    }

    fn owned(rows: &[(&str, &str)]) -> Vec<(String, String)> {
        rows.iter()
            .map(|(value, label)| (value.to_string(), label.to_string()))
            .collect()
    }

    // A plain login lists Fable only as its `[1m]` variant, with no `fable` alias.
    #[test]
    fn a_model_listed_only_as_its_variant_is_a_model_id_row_not_a_tier() {
        let list = recorded(include_str!(
            "../tests/fixtures/claude-2.1.328/models-plain-login.json"
        ));
        let sections = list.sections();
        assert_eq!(
            row_values(sections.aliases),
            owned(&[
                ("opus", "Opus (currently claude-opus-5-5)"),
                ("sonnet", "Sonnet (currently claude-sonnet-5-5)"),
                ("haiku", "Haiku (currently claude-haiku-5-5)"),
            ])
        );
        assert_eq!(
            row_values(sections.model_ids),
            owned(&[
                ("claude-fable-5-2[1m]", "Fable"),
                ("claude-opus-5-5", "claude-opus-5-5"),
                ("claude-sonnet-5-5", "claude-sonnet-5-5"),
                ("claude-haiku-5-5", "claude-haiku-5-5"),
            ])
        );
        assert!(list.unknown_aliases().is_empty());
        assert!(list.expects("claude-fable-5-2[1m]", "claude-fable-5-2"));
        assert_eq!(list.name_of("claude-fable-5-2"), Some("Fable"));
    }

    #[test]
    fn a_suffix_is_kept_in_what_an_alias_resolves_to_and_dropped_from_what_a_full_id_does() {
        // The tiers point at another provider's `[1m]` models: Claude Code adds the suffix to the Opus alias by itself,
        // and keeps Sonnet's and Haiku's plain while they resolve to a variant.
        let list = recorded(include_str!(
            "../tests/fixtures/claude-2.1.328/models-variants.json"
        ));
        let sections = list.sections();
        assert_eq!(
            row_values(sections.aliases),
            owned(&[
                ("opus[1m]", "Opus (1M context)"),
                ("sonnet", "Sonnet (currently example.models.sonnet-5-5[1m])"),
                ("haiku", "Haiku (currently example.models.haiku-5-5[1m])"),
            ])
        );
        // `claude-fable-5-2[1m]` is a model of its own row, stored as listed, not an alias of an unknown tier.
        assert_eq!(
            row_values(sections.model_ids),
            owned(&[
                ("claude-fable-5-2[1m]", "Fable"),
                (
                    "example.models.haiku-5-5[1m]",
                    "example.models.haiku-5-5[1m]"
                ),
                ("example.models.opus-5-5[1m]", "Opus (1M context)"),
                (
                    "example.models.sonnet-5-5[1m]",
                    "example.models.sonnet-5-5[1m]"
                ),
            ])
        );
        assert!(list.unknown_aliases().is_empty());

        assert!(list.offers("claude-fable-5-2[1m]"));
        assert!(!list.offers("claude-fable-5-2"));
        assert!(list.expects("claude-fable-5-2[1m]", "claude-fable-5-2"));
        assert_eq!(list.name_of("claude-fable-5-2"), Some("Fable"));
        assert_eq!(
            list.resolve("opus[1m]"),
            Some("example.models.opus-5-5[1m]")
        );
        assert!(list.expects("opus[1m]", "example.models.opus-5-5"));
        assert!(list.expects("opusplan", "example.models.opus-5-5"));
        // A plain alias whose model is a variant: a reply naming the plain model is what it runs.
        assert!(list.expects("sonnet", "example.models.sonnet-5-5"));
        assert!(!list.expects("sonnet", "example.models.haiku-5-5"));

        // Another provider's model, listed as a full ID with its suffix on both sides.
        let both = option(
            "example.models.zeta-2[1m]",
            "example.models.zeta-2[1m]",
            "Zeta 2",
        );
        assert!(!both.is_alias());
        assert_eq!(both.model_id(), "example.models.zeta-2[1m]");
    }

    fn describe(
        id: &str,
        name: &str,
        family: &str,
        version: (u32, u32),
        answers_as: &[&str],
    ) -> Described {
        Described {
            id: id.into(),
            name: name.into(),
            family: family.into(),
            version,
            answers_as: answers_as.iter().map(|name| (*name).to_owned()).collect(),
        }
    }

    /// A login through a gateway that offers models under its own IDs, with what the user says of them: Claude's own
    /// (its Opus, which the Opus tier points at, and its Sonnet with and without the 1M window, all answering under
    /// Claude's names) and two of other families. One description is of an ID the gateway doesn't list.
    fn gateway() -> ModelList {
        let own = |id: &str| option(id, id, id);
        ModelList {
            cli_version: Some("2.1.330".into()),
            models: vec![
                option("default", "example.opus-5-5[1m]", "Default (recommended)"),
                option("opus", "example.opus-5-5[1m]", "Opus"),
                option("sonnet", "claude-sonnet-5-5", "Sonnet 5.5"),
                own("example.sonnet-5-5[1m]"),
                own("example.sonnet-5-5"),
                own("example.zeta-2[1m]"),
                own("example.eta-1"),
                option("claude-opus-4-8", "claude-opus-4-8", "Opus 4.8"),
                own("other.unknown-3"),
            ],
            described: vec![
                describe(
                    "example.opus-5-5[1m]",
                    "Opus 5.5 (gateway)",
                    "opus",
                    (5, 5),
                    &["claude-opus-5-5"],
                ),
                describe(
                    "example.sonnet-5-5[1m]",
                    "Sonnet 5.5 1M (gateway)",
                    "sonnet",
                    (5, 5),
                    &["claude-sonnet-5-5"],
                ),
                describe(
                    "example.sonnet-5-5",
                    "Sonnet 5.5 (gateway)",
                    "Sonnet",
                    (5, 5),
                    &["claude-sonnet-5-5"],
                ),
                describe(
                    "example.zeta-2[1m]",
                    "Zeta 2",
                    "zeta",
                    (2, 0),
                    &["zeta-2-serving-v1"],
                ),
                describe("example.eta-1", "Eta 1", "eta", (1, 0), &[]),
                describe(
                    "example.unlisted-9",
                    "Unlisted",
                    "aardvark",
                    (9, 0),
                    &["claude-opus-4-8"],
                ),
            ],
        }
    }

    #[test]
    fn a_described_model_goes_by_the_users_name_in_the_model_ids_and_in_its_tiers_row() {
        let list = gateway();
        let sections = list.sections();
        assert_eq!(
            row_values(sections.aliases),
            owned(&[
                ("opus", "Opus (currently 5.5 (gateway))"),
                ("sonnet", "Sonnet (currently 5.5)"),
            ])
        );
        // What a row stores stays the ID as Claude Code lists it.
        let zeta = sections
            .model_ids
            .iter()
            .find(|row| row.label == "Zeta 2")
            .unwrap();
        assert_eq!(
            (zeta.value.as_str(), zeta.model_id.as_str()),
            ("example.zeta-2[1m]", "example.zeta-2[1m]")
        );
        assert_eq!(list.name_of("example.zeta-2[1m]"), Some("Zeta 2"));
        assert_eq!(
            list.name_of("example.opus-5-5[1m]"),
            Some("Opus 5.5 (gateway)")
        );
        assert_eq!(
            list.name_of("claude-opus-4-8"),
            Some("Opus 4.8"),
            "Claude Code's name, as before"
        );
        // An ID of its own is a full ID, as Claude's are.
        assert_eq!(
            list.resolve("example.zeta-2[1m]"),
            Some("example.zeta-2[1m]")
        );
    }

    #[test]
    fn a_described_model_sorts_with_its_claude_tier_and_another_family_before_them_all() {
        assert_eq!(
            row_values(gateway().sections().model_ids),
            owned(&[
                // Other families, by family, then version.
                ("example.eta-1", "Eta 1"),
                ("example.zeta-2[1m]", "Zeta 2"),
                // Claude's tiers, the described ones among them.
                ("example.opus-5-5[1m]", "Opus 5.5 (gateway)"),
                ("claude-sonnet-5-5", "Sonnet 5.5"),
                ("example.sonnet-5-5", "Sonnet 5.5 (gateway)"),
                ("example.sonnet-5-5[1m]", "Sonnet 5.5 1M (gateway)"),
                ("claude-opus-4-8", "Opus 4.8"),
                // Neither Claude's nor described.
                ("other.unknown-3", "other.unknown-3"),
            ])
        );
        // Within a family of its own, the newest version first.
        let mut list = gateway();
        list.models
            .push(option("example.zeta-3", "example.zeta-3", "example.zeta-3"));
        list.models.push(option(
            "example.zeta-2-5",
            "example.zeta-2-5",
            "example.zeta-2-5",
        ));
        list.described
            .push(describe("example.zeta-3", "Zeta 3", "zeta", (3, 0), &[]));
        list.described.push(describe(
            "example.zeta-2-5",
            "Zeta 2.5",
            "zeta",
            (2, 5),
            &[],
        ));
        let labels: Vec<String> = list
            .sections()
            .model_ids
            .into_iter()
            .map(|row| row.label)
            .filter(|label| label.starts_with("Zeta"))
            .collect();
        assert_eq!(labels, ["Zeta 3", "Zeta 2.5", "Zeta 2"]);
    }

    #[test]
    fn a_reply_under_a_name_a_described_model_answers_as_is_from_that_model() {
        let list = gateway();
        assert_eq!(
            list.reply_model("example.zeta-2[1m]", "zeta-2-serving-v1"),
            "example.zeta-2[1m]"
        );
        assert!(list.expects("example.zeta-2[1m]", "zeta-2-serving-v1"));
        // The Opus tier points at the gateway's Opus, which answers under Claude's name, dated or not.
        assert!(list.expects("opus", "claude-opus-5-5"));
        assert!(list.expects("opus", "claude-opus-5-5-20260301"));
        assert!(list.expects("opusplan", "claude-opus-5-5"));
        // Another model answered: a mismatch, and that model is named.
        assert!(!list.expects("example.zeta-2[1m]", "claude-opus-5-5"));
        assert!(!list.expects("opus", "zeta-2-serving-v1"));
        assert_eq!(
            list.reply_model("opus", "zeta-2-serving-v1"),
            "example.zeta-2[1m]"
        );
        assert_eq!(
            list.name_of(list.reply_model("opus", "zeta-2-serving-v1")),
            Some("Zeta 2")
        );
    }

    #[test]
    fn a_reply_under_a_name_several_models_answer_to_is_the_set_one_then_the_names_own_then_the_first_claim(
    ) {
        let list = gateway();
        // Three models answer as claude-sonnet-5-5: the gateway's two and Claude's own.
        // 1. The model the agent is set to, when it answers under that name: either of the gateway's, the second too.
        for set_to in ["example.sonnet-5-5[1m]", "example.sonnet-5-5"] {
            assert_eq!(list.reply_model(set_to, "claude-sonnet-5-5"), set_to);
            assert!(list.expects(set_to, "claude-sonnet-5-5"));
        }
        assert_eq!(
            list.reply_model("sonnet", "claude-sonnet-5-5"),
            "claude-sonnet-5-5"
        );
        // 2. Else the listed model whose own ID the name is.
        assert_eq!(
            list.reply_model("example.zeta-2[1m]", "claude-sonnet-5-5"),
            "claude-sonnet-5-5"
        );
        assert!(!list.expects("example.zeta-2[1m]", "claude-sonnet-5-5"));
        // 3. Else the first described model that claims it: with Claude's own Sonnet not listed, the gateway's first.
        let mut without_own = gateway();
        without_own.models.retain(|model| model.value != "sonnet");
        assert_eq!(
            without_own.reply_model("example.zeta-2[1m]", "claude-sonnet-5-5"),
            "example.sonnet-5-5[1m]"
        );
        assert_eq!(
            list.reply_model("example.zeta-2[1m]", "claude-opus-5-5"),
            "example.opus-5-5[1m]"
        );
        // A name nothing answers to is shown as it is.
        assert_eq!(
            list.reply_model("example.zeta-2[1m]", "mystery-1"),
            "mystery-1"
        );
    }

    #[test]
    fn a_description_of_an_id_claude_code_does_not_list_changes_nothing() {
        let list = gateway();
        let mut without = gateway();
        without
            .described
            .retain(|described| described.id != "example.unlisted-9");
        assert_eq!(list.sections(), without.sections());
        assert_eq!(list.name_of("example.unlisted-9"), None);
        assert_eq!(list.resolve("example.unlisted-9"), None);
        // It claims claude-opus-4-8's name, and gets no reply for it: not as the first claim, nor for an agent set to it.
        assert_eq!(
            list.reply_model("opus", "claude-opus-4-8"),
            "claude-opus-4-8"
        );
        let mut unlisted_only = gateway();
        unlisted_only
            .models
            .retain(|model| model.value != "claude-opus-4-8");
        assert_eq!(
            unlisted_only.reply_model("opus", "claude-opus-4-8"),
            "claude-opus-4-8"
        );
        assert!(
            list.expects("example.unlisted-9", "anything"),
            "a setting it can't resolve expects anything"
        );
    }
}
