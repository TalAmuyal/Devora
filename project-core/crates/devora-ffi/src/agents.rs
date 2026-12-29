//! Agent Space exports. Every async operation runs on the facade-owned agent
//! loop. Subscriptions are observations and never own the running process.
use crate::{CoreError, DevoraCore};
use devora_core::agents::{
    self, CommandRefusal, CreationForm, Field, LaunchContext, ModelChoice, PermissionAnswer, Scope,
    Source,
};
use devora_core::state::{
    AgentActivity, AgentPause, Chat, ChatClaudeCommand, ChatContext, ChatEffort, ChatEvent,
    ChatInstructions, ChatMissingSection, ChatModel, ChatPhase, ChatPlan, ChatPlanOverage,
    ChatPlanWindow, ChatSpend, ChatSpendAmount, ChatStep, ChatUpdate, CompactionProgress, Delivery,
    ItemState, PauseView, PermissionQuestion, RunningAgent, RunningAgents, SpendBasis,
    StepActivity, Subscription, SystemKind, ToolResult, ToolVerdict, TranscriptChange,
    TranscriptContent, TranscriptItem,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(uniffi::Record)]
pub struct AgentCreationForm {
    pub name: String,
    pub repos: Vec<String>,
    pub inputs: HashMap<String, String>,
    pub keep_coding_instructions: bool,
    /// The model and effort for every launch; `None` follows the profile's Claude settings.
    pub model: Option<AgentModelChoice>,
    /// Who the agent acts as on GitHub; `None`: as the user.
    pub github_identity: Option<AgentGitHubIdentity>,
    /// Its intro entry; none: its own intro (`inputs["intro"]`), or none.
    pub intro_entry: Option<crate::prompt_sections::PromptSectionLink>,
    /// Its prompt sections, in order.
    pub sections: Vec<crate::prompt_sections::PromptSectionLink>,
    /// The template its instructions are made of (Template v2): then it alone says what the sections are, and
    /// `intro_entry` and `sections` are ignored. None is the profile's default template (`agent.template`), unless
    /// `intro_entry` or `sections` is set, or the profile's template file is still read (its migration hasn't
    /// finished), which make a form of the first version (kept until it's removed).
    pub template: Option<crate::prompt_templates::PromptTemplateRef>,
}

/// Who an agent acts as on GitHub (`devora_agent_space::github_identity`), set by the user only.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum AgentGitHubIdentity {
    /// A personal access token.
    Token { secret: AgentSecret },
    /// A GitHub App, by its ID; its secret is its private key (PEM).
    App { app_id: u64, secret: AgentSecret },
}

/// Where a secret is: a file of the user's alone (absolute or `~/…`), or a keychain item.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum AgentSecret {
    File { path: String },
    Keychain { service: String, account: String },
}

/// The keychain service a secret pasted into Devora is stored under (`store_github_secret`).
pub const GITHUB_SECRET_SERVICE: &str = agents::PASTED_SERVICE;

impl From<AgentSecret> for agents::Secret {
    fn from(secret: AgentSecret) -> Self {
        match secret {
            AgentSecret::File { path } => agents::Secret::File(path),
            AgentSecret::Keychain { service, account } => {
                agents::Secret::Keychain { service, account }
            }
        }
    }
}

impl From<AgentGitHubIdentity> for agents::GitHubIdentity {
    fn from(identity: AgentGitHubIdentity) -> Self {
        let secret = agents::Secret::from;
        match identity {
            AgentGitHubIdentity::Token { secret: given } => Self::Token {
                secret: secret(given),
            },
            AgentGitHubIdentity::App {
                app_id,
                secret: given,
            } => Self::App {
                app_id,
                secret: secret(given),
            },
        }
    }
}

impl From<agents::Secret> for AgentSecret {
    fn from(secret: agents::Secret) -> Self {
        match secret {
            agents::Secret::File(path) => AgentSecret::File { path },
            agents::Secret::Keychain { service, account } => {
                AgentSecret::Keychain { service, account }
            }
        }
    }
}

impl From<agents::GitHubIdentity> for AgentGitHubIdentity {
    fn from(identity: agents::GitHubIdentity) -> Self {
        let secret = AgentSecret::from;
        match identity {
            agents::GitHubIdentity::Token { secret: given } => Self::Token {
                secret: secret(given),
            },
            agents::GitHubIdentity::App {
                app_id,
                secret: given,
            } => Self::App {
                app_id,
                secret: secret(given),
            },
        }
    }
}

/// One completion: `word` replaces the typed text after the trigger.
#[derive(uniffi::Record)]
pub struct AgentCompletion {
    pub word: String,
    /// What a command does; empty for a path.
    pub description: String,
    /// What a command takes after its name; empty for a path.
    pub hint: String,
}

impl From<devora_core::agents::Completion> for AgentCompletion {
    fn from(completion: devora_core::agents::Completion) -> Self {
        Self {
            word: completion.word,
            description: completion.description,
            hint: completion.hint,
        }
    }
}

/// An agent's model, and its effort; no effort leaves it to Claude Code.
#[derive(uniffi::Record)]
pub struct AgentModelChoice {
    pub model: String,
    pub effort: Option<String>,
}

/// What the New Agent form's model and effort start with, and the efforts it offers (low → max).
#[derive(uniffi::Record)]
pub struct AgentModelDefaults {
    pub choice: AgentModelChoice,
    pub effort_levels: Vec<String>,
}

#[derive(uniffi::Record)]
pub struct AgentPlugin {
    pub name: String,
    pub directory: String,
}

/// Explicit host launch inputs. Tool settings belong in settings_json.env.
/// Environment holds scrubbed platform/auth/proxy transport and stays out of argv.
#[derive(uniffi::Record)]
pub struct AgentLaunch {
    pub plugins: Vec<AgentPlugin>,
    pub settings_json: String,
    pub environment: HashMap<String, String>,
    /// The app's version (its bundle's `VERSION`), for what Devora reports of itself.
    pub app_version: String,
}

impl AgentCreationForm {
    /// The core's form; `default` is the template one that picks none uses, none while the profile's template file is
    /// still read (`creation_default`).
    fn core(self, default: Option<crate::prompt_templates::PromptTemplateRef>) -> CreationForm {
        let first_version = self.template.is_none()
            && (default.is_none() || self.intro_entry.is_some() || !self.sections.is_empty());
        CreationForm {
            name: self.name,
            repos: self.repos,
            inputs: self.inputs.into_iter().collect(),
            keep_coding_instructions: self.keep_coding_instructions,
            model: self.model.map(|choice| ModelChoice {
                model: choice.model,
                effort: choice.effort,
            }),
            command: None,
            github_identity: self.github_identity.map(Into::into),
            sections: match (self.template, first_version) {
                (Some(template), _) => devora_core::agents::Sections {
                    template: Some(template.into()),
                    ..devora_core::agents::Sections::new()
                },
                (None, false) => devora_core::agents::Sections {
                    template: default.map(Into::into),
                    ..devora_core::agents::Sections::new()
                },
                (None, true) => devora_core::agents::Sections {
                    intro: self.intro_entry.map(Into::into),
                    list: self.sections.into_iter().map(Into::into).collect(),
                    ..devora_core::agents::Sections::new()
                },
            },
        }
    }
}

/// One row of a model field (`devora_agent::models::ModelRow`): `value` is what picking it stores (an alias for a tier, a
/// full ID for a model), `model_id` the model it runs today.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ModelRow {
    pub value: String,
    pub label: String,
    pub model_id: String,
}

/// The models Claude Code offers, as every model field shows them (`ModelList::sections`), with the version of the CLI
/// that listed them: the tiers its aliases name, then every model by its version.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AgentModelList {
    pub cli_version: Option<String>,
    pub aliases: Vec<ModelRow>,
    pub model_ids: Vec<ModelRow>,
}

/// The rows of `list` that match what's `typed` into a model field, by the core's one rule for every field
/// (`ModelSections::narrowed`): a tier by its own name, a model by its name or ID; every row while the field holds exactly
/// a value one of them stores.
#[uniffi::export]
pub fn narrow_models(list: AgentModelList, typed: String) -> Result<AgentModelList, CoreError> {
    let back = |rows: Vec<devora_core::agents::ModelRow>| -> Vec<ModelRow> {
        rows.into_iter()
            .map(|row| ModelRow {
                value: row.value,
                label: row.label,
                model_id: row.model_id,
            })
            .collect()
    };
    let narrowed = sections(list.aliases, list.model_ids).narrowed(&typed);
    Ok(AgentModelList {
        cli_version: list.cli_version,
        aliases: back(narrowed.aliases),
        model_ids: back(narrowed.model_ids),
    })
}

/// The value of the row in `list` that stores exactly what's `typed` into a model field, by the same comparison that makes
/// `narrow_models` show every row (`ModelSections::exact`), so a picker highlights that row. None when it names no row.
#[uniffi::export]
pub fn exact_model(list: AgentModelList, typed: String) -> Result<Option<String>, CoreError> {
    Ok(sections(list.aliases, list.model_ids)
        .exact(&typed)
        .map(|row| row.value.clone()))
}

/// The percentages a compaction threshold takes, inclusive (`agent_config::COMPACT_THRESHOLD_RANGE`), for
/// the controls that set one, so no UI keeps a copy of the range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct PercentRange {
    pub min: u8,
    pub max: u8,
}

#[uniffi::export]
pub fn compact_threshold_range() -> Result<PercentRange, CoreError> {
    let range = devora_core::agent_config::COMPACT_THRESHOLD_RANGE;
    Ok(PercentRange {
        min: *range.start(),
        max: *range.end(),
    })
}

/// What a change of an agent's command did.
#[derive(Debug, uniffi::Enum)]
pub enum AgentCommandChange {
    /// Stored, for the agent's next launch.
    Applied,
    /// Not applied: the command doesn't offer the agent's model `model`. `offered` is what it does offer, and
    /// `keeps_effort` the values among them that take the agent's `effort` (none: Claude Code's default); a switch to
    /// any other leaves the effort to Claude Code's default.
    ModelNotOffered {
        model: String,
        effort: Option<String>,
        offered: AgentModelList,
        keeps_effort: Vec<String>,
    },
}

/// A model list as every model field shows it (`ModelList::sections`).
fn model_list(list: &devora_core::agents::ModelList) -> AgentModelList {
    let sections = list.sections();
    let rows = |rows: Vec<devora_core::agents::ModelRow>| {
        rows.into_iter()
            .map(|row| ModelRow {
                value: row.value,
                label: row.label,
                model_id: row.model_id,
            })
            .collect()
    };
    AgentModelList {
        cli_version: list.cli_version.clone(),
        aliases: rows(sections.aliases),
        model_ids: rows(sections.model_ids),
    }
}

fn sections(
    aliases: Vec<ModelRow>,
    model_ids: Vec<ModelRow>,
) -> devora_core::agents::ModelSections {
    let core = |rows: Vec<ModelRow>| -> Vec<devora_core::agents::ModelRow> {
        rows.into_iter()
            .map(|row| devora_core::agents::ModelRow {
                value: row.value,
                label: row.label,
                model_id: row.model_id,
            })
            .collect()
    };
    devora_core::agents::ModelSections {
        aliases: core(aliases),
        model_ids: core(model_ids),
    }
}

/// The name of the model `id` among `models` (a list's `model_ids`, each model once), by the core's rule for model IDs:
/// a dated snapshot is its undated model (`claude-sonnet-4-5-20250929` is `claude-sonnet-4-5`). None when it isn't listed.
#[uniffi::export]
pub fn model_name(models: Vec<ModelRow>, id: String) -> Result<Option<String>, CoreError> {
    Ok(models
        .into_iter()
        .find(|model| devora_core::agents::same_model(&model.model_id, &id))
        .map(|model| model.label))
}

fn app_version(resources: Option<&Path>) -> String {
    devora_core::bundle::AppVersion::read(resources, env!("CARGO_PKG_VERSION")).version
}

impl AgentLaunch {
    fn context(
        self,
        global_config: PathBuf,
        keychain: Arc<dyn devora_core::credentials::Keychain>,
        user_messages: Arc<dyn devora_core::agents::UserMessages>,
        artifacts: Arc<dyn devora_core::agents::Artifacts>,
    ) -> Result<LaunchContext, CoreError> {
        let settings = serde_json::from_str(&self.settings_json)
            .map_err(|e| format!("invalid agent settings: {e}"))?;
        Ok(LaunchContext {
            global_config,
            keychain,
            user_messages,
            artifacts,
            app_version: self.app_version,
            settings,
            plugins: self
                .plugins
                .into_iter()
                .map(|p| agents::Plugin {
                    name: p.name,
                    directory: p.directory.into(),
                })
                .collect(),
            environment: self.environment.into_iter().collect(),
        })
    }
}

#[uniffi::remote(Enum)]
#[uniffi(name = "AgentFieldSource")]
pub enum Source {
    Default,
    Global,
    Profile,
    Derived,
}

/// One placeholder of the agent template, for the creation form.
#[uniffi::remote(Record)]
#[uniffi(name = "AgentField")]
pub struct Field {
    pub key: String,
    pub value: Option<String>,
    pub source: Option<Source>,
}

#[uniffi::remote(Enum)]
#[uniffi(name = "AgentConfigScope")]
pub enum Scope {
    Global,
    Profile,
}

#[derive(uniffi::Record)]
pub struct AgentSpace {
    pub name: String,
    pub path: String,
    pub error: Option<String>,
}

#[uniffi::remote(Enum)]
#[uniffi(name = "AgentCreationEvent")]
pub enum CreationEvent {
    Step { label: String },
    Log { line: String },
    Done { name: String, path: String },
    Failed { message: String },
    Cancelled,
}
use agents::CreationEvent;

subscription! {
    AgentCreationSubscription(Subscription<CreationEvent>) -> CreationEvent;
    next_batch: ;
    close: ;
}

#[derive(uniffi::Record)]
pub struct AgentCreation {
    pub id: u64,
    pub events: Arc<AgentCreationSubscription>,
}

#[uniffi::remote(Enum)]
pub enum ChatPhase {
    Opening,
    Running,
    Pausing,
    Paused,
    Failed,
}
#[uniffi::remote(Enum)]
pub enum ItemState {
    Pending,
    Streaming,
    Complete,
    Interrupted,
    Failed,
}
#[uniffi::remote(Enum)]
pub enum SystemKind {
    Resume,
    Compaction,
    Interruption,
    Exit,
    Failure,
    Warning,
    PermissionRequested,
    PermissionAnswer,
    PermissionCancelled,
    Judgement,
    Result,
    UnfinishedFirstPrompt,
    RestartNotice,
    ModelChanged,
    Notifications,
    CliText,
    SessionRefresh,
    SessionRestarted,
    ProtocolDrift,
}
#[uniffi::remote(Record)]
pub struct ToolVerdict {
    pub kind: String,
    pub rule: Option<String>,
    pub detail: String,
}
#[uniffi::remote(Record)]
pub struct ToolResult {
    pub text: String,
    pub content_json: String,
    pub is_error: bool,
}
#[uniffi::remote(Enum)]
pub enum Delivery {
    Waiting,
    NotDelivered,
}
#[uniffi::remote(Enum)]
pub enum TranscriptContent {
    User {
        text: String,
        error: Option<String>,
        delivery: Option<Delivery>,
    },
    Assistant {
        text: String,
        model: Option<String>,
    },
    Thinking {
        text: String,
        signature: String,
    },
    Tool {
        tool_use_id: String,
        name: String,
        input_json: String,
        verdict: Option<ToolVerdict>,
        result: Option<ToolResult>,
    },
    System {
        kind: SystemKind,
        text: String,
        detail_json: String,
    },
    Unknown {
        json: String,
    },
}
#[uniffi::remote(Record)]
pub struct TranscriptItem {
    pub sequence: u64,
    pub cli_session: String,
    pub parent_tool_use_id: Option<String>,
    pub state: ItemState,
    pub content: TranscriptContent,
    pub created_at_ms: Option<u64>,
}
#[uniffi::remote(Enum)]
pub enum TranscriptChange {
    Upsert { item: Box<TranscriptItem> },
    AppendText { sequence: u64, text: String },
    AppendThinking { sequence: u64, text: String },
    AppendSignature { sequence: u64, signature: String },
    AppendToolInput { sequence: u64, json: String },
}
#[uniffi::remote(Record)]
pub struct PermissionQuestion {
    pub request_id: String,
    pub tool_name: String,
    pub tool_use_id: String,
    pub input_json: String,
    pub decision_reason: Option<String>,
    pub can_always_allow: bool,
    pub suggested_rules_json: Option<String>,
}
#[uniffi::remote(Record)]
pub struct Chat {
    pub tab: u64,
    pub generation: u64,
    pub phase: ChatPhase,
    pub turn_running: bool,
    pub agent_turn: bool,
    pub pause: AgentPause,
    pub session_id: Option<String>,
    pub items: Vec<TranscriptItem>,
    pub error: Option<String>,
    pub questions: Vec<PermissionQuestion>,
    pub usage_json: Option<String>,
    pub context: Option<ChatContext>,
    pub plan: ChatPlan,
    pub model: Option<ChatModel>,
    pub effort: Option<ChatEffort>,
    pub step: Option<ChatStep>,
    pub command: Option<ChatClaudeCommand>,
    pub instructions: ChatInstructions,
}
#[uniffi::remote(Record)]
pub struct ChatInstructions {
    pub pending: bool,
    pub failure: Option<String>,
    pub missing: Vec<ChatMissingSection>,
}
#[uniffi::remote(Record)]
pub struct ChatMissingSection {
    pub name: String,
    pub global: bool,
    pub why: String,
    pub kept_from: Option<u64>,
}
#[uniffi::remote(Record)]
pub struct ChatClaudeCommand {
    pub set_to: String,
    pub runs: Option<String>,
    pub profile: String,
    pub resume_failed_from: Option<String>,
}
#[uniffi::remote(Enum)]
pub enum AgentPause {
    None,
    ByUser,
    PausedAtOpen,
    Held { keep_paused: bool, released: bool },
}
#[uniffi::remote(Record)]
pub struct PauseView {
    pub pause_requested: bool,
    pub globally_held: bool,
    pub keep_paused: bool,
}
/// The pause widget's view of an agent's pause (`devora_state::pause_view`).
#[uniffi::export]
pub fn pause_view(pause: AgentPause, phase: ChatPhase) -> PauseView {
    devora_core::state::pause_view(&pause, &phase)
}
#[uniffi::remote(Record)]
pub struct ChatStep {
    pub activity: StepActivity,
    pub since_ms: u64,
}
#[uniffi::remote(Enum)]
pub enum StepActivity {
    Waiting {
        tool: String,
        request_id: String,
    },
    Running {
        tool: String,
        tool_use_id: String,
        subagent: bool,
    },
    Thinking {
        subagent: bool,
    },
    Writing {
        subagent: bool,
    },
    Working,
}
#[uniffi::remote(Record)]
pub struct ChatContext {
    pub used_tokens: u64,
    pub window_tokens: u64,
    pub threshold_percent: u8,
    pub default_threshold_percent: u8,
    pub own_threshold_percent: Option<u8>,
    pub compaction: CompactionProgress,
}
#[uniffi::remote(Record)]
pub struct ChatPlan {
    pub subscription: Option<String>,
    pub windows: Vec<ChatPlanWindow>,
    pub overage: Option<ChatPlanOverage>,
    pub spend: Option<ChatSpend>,
}
#[uniffi::remote(Record)]
pub struct ChatSpend {
    pub day: String,
    pub agent_today: ChatSpendAmount,
    pub agent_month: ChatSpendAmount,
    pub agents_today: ChatSpendAmount,
    pub agents_month: ChatSpendAmount,
}
#[uniffi::remote(Record)]
pub struct ChatSpendAmount {
    pub micros: u64,
    pub basis: SpendBasis,
}
#[uniffi::remote(Enum)]
pub enum SpendBasis {
    ListPrices,
    OrganizationPrices,
    Estimated,
}
#[uniffi::remote(Record)]
pub struct ChatPlanWindow {
    pub key: String,
    pub label: String,
    pub percent: u8,
    pub resets_at: Option<u64>,
    pub limited: bool,
}
#[uniffi::remote(Record)]
pub struct ChatPlanOverage {
    pub status: String,
    pub resets_at: Option<u64>,
    pub in_use: bool,
}
#[uniffi::remote(Record)]
pub struct ChatEffort {
    pub set_to: Option<String>,
    pub levels: Option<Vec<String>>,
    pub model_unknown: bool,
    pub runs_as: Option<String>,
    pub pending: bool,
    pub not_taken: Option<String>,
}
#[uniffi::remote(Record)]
pub struct ChatModel {
    pub latest: Option<String>,
    pub label: Option<String>,
    pub set_to: String,
    pub set_to_resolved: Option<String>,
    pub differs: bool,
    pub fallback: Option<String>,
    pub awaiting_change: bool,
    pub change_not_taken: Option<String>,
}
#[uniffi::remote(Enum)]
pub enum CompactionProgress {
    Idle,
    Requested,
    Underway,
}
#[uniffi::remote(Enum)]
pub enum ChatUpdate {
    Pause { pause: AgentPause },
    Turn { running: bool, by_agent: bool },
    Generation { generation: u64 },
    Phase { phase: ChatPhase },
    Ready { session_id: String },
    Restore { items: Vec<TranscriptItem> },
    Transcript { change: TranscriptChange },
    Failure { message: String },
    PermissionRequested { question: PermissionQuestion },
    PermissionRemoved { request_id: String },
    Usage { payload_json: String },
    Context { context: ChatContext },
    Plan { plan: ChatPlan },
    Effort { effort: ChatEffort },
    Model { model: ChatModel },
    ClaudeCommand { command: ChatClaudeCommand },
    Instructions { instructions: ChatInstructions },
    Step { step: Option<ChatStep> },
}
#[uniffi::remote(Enum)]
pub enum AgentActivity {
    Turn,
    Question,
    Idle,
    Stopping,
}
#[uniffi::remote(Record)]
pub struct RunningAgent {
    pub profile_path: String,
    pub name: String,
    pub tab: Option<u64>,
    pub activity: AgentActivity,
}
#[uniffi::remote(Record)]
pub struct RunningAgents {
    pub total: u32,
    pub running: Vec<RunningAgent>,
}
#[uniffi::remote(Enum)]
pub enum ChatEvent {
    Snapshot {
        chats: Vec<Chat>,
        running: RunningAgents,
        inboxes: Vec<devora_core::state::AgentInbox>,
    },
    Started {
        chat: Chat,
    },
    Updated {
        tab: u64,
        generation: u64,
        update: ChatUpdate,
    },
    Closed {
        tab: u64,
    },
    Running {
        running: RunningAgents,
    },
    Inbox {
        inbox: devora_core::state::AgentInbox,
    },
}
#[uniffi::remote(Enum)]
pub enum PermissionAnswer {
    Allow,
    Deny { message: String },
    AllowWithSuggestedRule,
}

subscription! {
    ChatSubscription(Subscription<ChatEvent>) -> ChatEvent;
    next_batch: ;
    close: ;
}

#[uniffi::export]
impl DevoraCore {
    pub fn create_agent_space(
        &self,
        profile_path: String,
        form: AgentCreationForm,
    ) -> Result<AgentCreation, CoreError> {
        let creation = self.agents.create(
            profile_path.clone().into(),
            form.core(self.default_prompt_template(profile_path.clone())?),
            self.config_path.clone(),
        )?;
        Ok(AgentCreation {
            id: creation.id,
            events: Arc::new(AgentCreationSubscription {
                inner: creation.events,
            }),
        })
    }
    pub fn cancel_agent_creation(&self, id: u64) -> Result<(), CoreError> {
        self.agents.cancel_creation(id);
        Ok(())
    }
    /// The template's fields as `form` would render them: the ones only the form
    /// fills first, then the pre-filled ones, then the derived ones.
    pub fn agent_creation_fields(
        &self,
        profile_path: String,
        form: AgentCreationForm,
    ) -> Result<Vec<Field>, CoreError> {
        Ok(self.agents.creation_fields(
            Path::new(&profile_path),
            &self.config_path,
            &form.core(self.default_prompt_template(profile_path.clone())?),
        )?)
    }
    /// The instructions `form` would create, rendered as creation renders them;
    /// an error says why creation would fail (a missing value, a bad template).
    pub fn agent_creation_preview(
        &self,
        profile_path: String,
        form: AgentCreationForm,
    ) -> Result<String, CoreError> {
        Ok(self.agents.creation_preview(
            Path::new(&profile_path),
            &self.config_path,
            &form.core(self.default_prompt_template(profile_path.clone())?),
        )?)
    }
    /// The model and effort the New Agent form starts with: `opus`, and the
    /// effort set for the profile or in User Defaults, if any.
    pub fn agent_model_defaults(
        &self,
        profile_path: String,
    ) -> Result<AgentModelDefaults, CoreError> {
        let choice = self
            .agents
            .model_defaults(Path::new(&profile_path), &self.config_path)?;
        Ok(AgentModelDefaults {
            choice: AgentModelChoice {
                model: choice.model,
                effort: choice.effort,
            },
            effort_levels: devora_core::config::CLAUDE_EFFORT_LEVELS
                .map(str::to_owned)
                .into(),
        })
    }
    /// Saves a creation-form value to its config, as the Settings Hub would.
    pub fn save_agent_field(
        &self,
        profile_path: String,
        scope: Scope,
        key: String,
        value: String,
    ) -> Result<(), CoreError> {
        self.agents.save_field(
            Path::new(&profile_path),
            &self.config_path,
            scope,
            &key,
            &value,
        )?;
        self.agents.instructions_changed(match scope {
            Scope::Global => None,
            Scope::Profile => Some(Path::new(&profile_path)),
        });
        Ok(())
    }
    pub fn list_agent_spaces(&self, profile_path: String) -> Result<Vec<AgentSpace>, CoreError> {
        Ok(self
            .agents
            .list(Path::new(&profile_path))?
            .into_iter()
            .map(|e| AgentSpace {
                name: e.name,
                path: e.path.to_string_lossy().into_owned(),
                error: e.error,
            })
            .collect())
    }
    /// The launch Devora resolves itself: Claude and the environment from the
    /// user's login shell, with `resources_dir`'s tools and plugins.
    pub async fn resolve_agent_launch(
        &self,
        resources_dir: Option<String>,
    ) -> Result<AgentLaunch, CoreError> {
        let app_version = app_version(resources_dir.as_deref().map(Path::new));
        let context = self
            .agents
            .resolve_launch(self.config_path.clone(), resources_dir.map(PathBuf::from))
            .await?;
        Ok(AgentLaunch {
            plugins: context
                .plugins
                .into_iter()
                .map(|p| AgentPlugin {
                    name: p.name,
                    directory: p.directory.to_string_lossy().into_owned(),
                })
                .collect(),
            settings_json: context.settings.to_string(),
            environment: context.environment.into_iter().collect(),
            app_version,
        })
    }
    /// Opens the agent's tab, or activates the one it has, at once: the agent launches there once the user's login shell
    /// has answered (`resolve_agent_launch`), and a failure shows there.
    pub async fn open_agent_space(
        &self,
        profile_path: String,
        name: String,
        resources_dir: Option<String>,
    ) -> Result<u64, CoreError> {
        Ok(self
            .agents
            .open(
                Path::new(&profile_path),
                &name,
                self.read_launch(resources_dir),
            )
            .await?)
    }
    pub fn pause_agent_after_turn(&self, tab: u64, generation: u64) -> Result<(), CoreError> {
        self.agents.pause_after_turn(tab, generation)?;
        Ok(())
    }
    /// During a global hold: whether the agent stays paused when Devora resumes. Unticking it on an agent
    /// paused before the hold reopens it, held, so that it resumes with the others.
    pub async fn set_agent_keep_paused(
        &self,
        tab: u64,
        generation: u64,
        keep_paused: bool,
    ) -> Result<(), CoreError> {
        self.agents
            .set_keep_paused(tab, generation, keep_paused)
            .await?;
        Ok(())
    }
    pub async fn delete_agent_space(
        &self,
        profile_path: String,
        name: String,
    ) -> Result<(), CoreError> {
        self.agents.delete(Path::new(&profile_path), &name).await?;
        Ok(())
    }
    pub async fn send_agent_turn(
        &self,
        tab: u64,
        generation: u64,
        text: String,
    ) -> Result<(), CoreError> {
        self.agents.send_turn(tab, generation, text).await?;
        Ok(())
    }
    /// Queues a notification for the agent `name` of the profile, whatever it is doing and without opening it
    /// (`Agents::notify`): what it is about, one line saying what happened, and where the full text is, if anywhere.
    pub async fn notify_agent(
        &self,
        profile_path: String,
        name: String,
        subject: String,
        line: String,
        pointer: Option<String>,
    ) -> Result<(), CoreError> {
        let event = devora_core::agents::Notification::new(&subject, &line, pointer.as_deref())?;
        self.agents
            .notify(Path::new(&profile_path), &name, event)
            .await?;
        Ok(())
    }
    /// The GitHub identity of the agent `name` of `profile_path`; nil when it acts as the user.
    pub async fn agent_github_identity(
        &self,
        profile_path: String,
        name: String,
    ) -> Result<Option<AgentGitHubIdentity>, CoreError> {
        let identity = self
            .agents
            .github_identity(Path::new(&profile_path), &name)
            .await?;
        Ok(identity.map(Into::into))
    }
    /// Sets who the agent `name` of `profile_path` acts as on GitHub (nil: as the user), whatever it is doing: its
    /// polls use it from the next one, its own `gh` from its next call, and its pushes from its next launch.
    pub async fn set_agent_github_identity(
        &self,
        profile_path: String,
        name: String,
        identity: Option<AgentGitHubIdentity>,
    ) -> Result<(), CoreError> {
        self.agents
            .set_github_identity(Path::new(&profile_path), &name, identity.map(Into::into))
            .await?;
        Ok(())
    }
    /// Who `identity` acts as on GitHub (its login, a bot's `name[bot]`), asked as an agent launched with `launch`
    /// would; with `repo` (`owner/name`), an App's installation there is checked too. The error says why it can't act.
    pub async fn check_github_identity(
        &self,
        identity: AgentGitHubIdentity,
        repo: Option<String>,
        launch: AgentLaunch,
    ) -> Result<String, CoreError> {
        let context = launch.context(
            self.config_path.clone(),
            self.keychain.clone(),
            self.agent_messages(),
            self.agent_artifacts(),
        )?;
        Ok(self
            .agents
            .check_github_identity(identity.into(), repo, context)
            .await?)
    }
    /// Stores `secret` (a token, or an App's private key) in a keychain item of its own for the agent named `agent`, so
    /// the user needs no file, and answers where it is: a new account each time, never one in use
    /// (`Secret::store_pasted`).
    pub fn store_github_secret(
        &self,
        agent: String,
        secret: String,
    ) -> Result<AgentSecret, CoreError> {
        Ok(agents::Secret::store_pasted(self.keychain.as_ref(), &agent, &secret)?.into())
    }
    /// Why `secret` can't be read as the agent's polls will read it (a file that isn't the user's alone, a keychain
    /// item that isn't there), asking GitHub nothing; Save refuses an identity with that reason.
    pub async fn check_github_secret(&self, secret: AgentSecret) -> Result<(), CoreError> {
        Ok(self
            .agents
            .check_github_secret(secret.into(), self.keychain.clone())
            .await?)
    }
    /// Removes the keychain item `store_github_secret` made as `account`, which no agent uses (the sheet cancelled, or
    /// the agent never created); only Devora's own service, so nothing else of the user's can be removed through it.
    pub fn remove_github_secret(&self, account: String) -> Result<(), CoreError> {
        let item = devora_core::credentials::Item {
            service: GITHUB_SECRET_SERVICE.into(),
            account,
        };
        Ok(self.keychain.clear(&item)?)
    }
    /// The slash commands of the profile's agent `name` whose name starts with `typed`: from the CLI launched with
    /// `launch` in the agent's space, the cached list refreshed behind it once a minute; at most 50.
    pub async fn agent_command_completions(
        &self,
        profile_path: String,
        name: String,
        typed: String,
        launch: AgentLaunch,
    ) -> Result<Vec<AgentCompletion>, CoreError> {
        let context = launch.context(
            self.config_path.clone(),
            self.keychain.clone(),
            self.agent_messages(),
            self.agent_artifacts(),
        )?;
        let completions = self
            .agents
            .complete_command(Path::new(&profile_path), &name, typed, context)
            .await?;
        Ok(completions.into_iter().map(AgentCompletion::from).collect())
    }
    /// The paths in the space of the profile's agent `name` that `typed` completes to, listed at most every few
    /// seconds; at most 50.
    pub async fn agent_path_completions(
        &self,
        profile_path: String,
        name: String,
        typed: String,
    ) -> Result<Vec<AgentCompletion>, CoreError> {
        let completions = self
            .agents
            .complete_path(Path::new(&profile_path), &name, typed)
            .await?;
        Ok(completions.into_iter().map(AgentCompletion::from).collect())
    }
    /// The models an agent of the profile is offered, from the CLI launched with `launch` (cached per profile and CLI
    /// version, and refreshed daily): its aliases with what each resolves to, then any other models its login offers, with
    /// the CLI's version.
    pub async fn agent_model_options(
        &self,
        profile_path: String,
        launch: AgentLaunch,
    ) -> Result<AgentModelList, CoreError> {
        let context = launch.context(
            self.config_path.clone(),
            self.keychain.clone(),
            self.agent_messages(),
            self.agent_artifacts(),
        )?;
        let list = self
            .agents
            .model_options(Path::new(&profile_path), context)
            .await?;
        Ok(model_list(&list))
    }
    pub async fn interrupt_agent(&self, tab: u64, generation: u64) -> Result<(), CoreError> {
        self.agents.interrupt(tab, generation).await?;
        Ok(())
    }
    /// The agent's own compaction threshold (1 to 100), or nil to follow its profile's.
    pub async fn set_agent_compact_threshold(
        &self,
        tab: u64,
        generation: u64,
        percent: Option<u8>,
    ) -> Result<(), CoreError> {
        self.agents
            .set_compact_threshold(tab, generation, percent)
            .await?;
        Ok(())
    }
    /// Sets the Claude Code command the agent runs from its next launch on; refused, saying why, for a command that
    /// isn't found or isn't Claude Code. One that doesn't offer the agent's model isn't applied, and answers with the
    /// models it does (`switch_agent_command`). A running agent keeps its CLI until it's restarted (`restart_agent`).
    pub async fn set_agent_command(
        &self,
        tab: u64,
        generation: u64,
        command: String,
    ) -> Result<AgentCommandChange, CoreError> {
        match self.agents.set_command(tab, generation, command).await {
            Ok(()) => Ok(AgentCommandChange::Applied),
            Err(CommandRefusal::Refused(message)) => Err(message.into()),
            Err(CommandRefusal::ModelNotOffered {
                model,
                effort,
                offered,
            }) => {
                let list = model_list(&offered);
                let keeps_effort = effort.as_ref().map_or_else(Vec::new, |effort| {
                    list.aliases
                        .iter()
                        .chain(&list.model_ids)
                        .filter(|row| {
                            offered
                                .effort_levels(&row.value)
                                .is_some_and(|levels| levels.contains(effort))
                        })
                        .map(|row| row.value.clone())
                        .collect()
                });
                Ok(AgentCommandChange::ModelNotOffered {
                    model,
                    effort,
                    offered: list,
                    keeps_effort,
                })
            }
        }
    }
    /// Switches the agent to `command` with `model`, one the command offers, where `set_agent_command` answered that it
    /// doesn't offer the agent's model: both in one write, with the agent's effort when the model takes it. A running
    /// agent ends its turn first and launches again with both.
    pub async fn switch_agent_command(
        &self,
        tab: u64,
        generation: u64,
        command: String,
        model: String,
    ) -> Result<(), CoreError> {
        self.agents
            .switch_command(tab, generation, command, model)
            .await?;
        Ok(())
    }
    /// Restarts the agent, once its running turn has ended, so that it runs the command it's set to.
    pub async fn restart_agent(&self, tab: u64, generation: u64) -> Result<(), CoreError> {
        self.agents.restart(tab, generation).await?;
        Ok(())
    }
    /// After a launch that couldn't resume the conversation through a changed command: goes back to the command that
    /// last ran, and launches the agent.
    pub async fn use_previous_agent_command(&self, tab: u64) -> Result<(), CoreError> {
        self.agents.use_previous_command(tab).await?;
        Ok(())
    }
    /// After a launch that couldn't resume the conversation through a changed command: gives the conversation up, and
    /// launches the agent anew through that command. Its history stays in the transcript.
    pub async fn clear_agent_conversation(&self, tab: u64) -> Result<(), CoreError> {
        self.agents.clear_conversation(tab).await?;
        Ok(())
    }
    /// Sets the agent's effort (none is Claude Code's default) to a level its model takes; a running agent's CLI takes it
    /// between turns.
    pub async fn set_agent_effort(
        &self,
        tab: u64,
        generation: u64,
        effort: Option<String>,
    ) -> Result<(), CoreError> {
        self.agents.set_effort(tab, generation, effort).await?;
        Ok(())
    }
    /// Sets the agent's model to one its latest launch was offered; a running agent's CLI takes it between turns.
    pub async fn set_agent_model(
        &self,
        tab: u64,
        generation: u64,
        model: String,
    ) -> Result<(), CoreError> {
        self.agents.set_model(tab, generation, model).await?;
        Ok(())
    }
    pub async fn compact_agent_now(&self, tab: u64, generation: u64) -> Result<(), CoreError> {
        self.agents.compact_now(tab, generation).await?;
        Ok(())
    }
    pub async fn ask_agent_session_refresh(
        &self,
        tab: u64,
        generation: u64,
    ) -> Result<(), CoreError> {
        self.agents.ask_session_refresh(tab, generation).await?;
        Ok(())
    }
    pub async fn answer_agent_permission(
        &self,
        tab: u64,
        generation: u64,
        request_id: String,
        answer: PermissionAnswer,
    ) -> Result<(), CoreError> {
        self.agents
            .answer_permission(tab, generation, request_id, answer)
            .await?;
        Ok(())
    }
    pub async fn agent_history_before(
        &self,
        profile_path: String,
        name: String,
        before: Option<u64>,
        limit: u32,
    ) -> Result<Vec<TranscriptItem>, CoreError> {
        Ok(self
            .agents
            .history_before(Path::new(&profile_path), &name, before, limit)
            .await?)
    }
    pub fn subscribe_agent_chats(&self) -> Result<Arc<ChatSubscription>, CoreError> {
        Ok(Arc::new(ChatSubscription {
            inner: self.state.subscribe_chats(),
        }))
    }
    /// Stops every agent, interrupting live turns; fails with what went wrong, once every agent has stopped.
    pub async fn shutdown_agents(&self) -> Result<(), CoreError> {
        // The user's subscriptions stop too, so that no command of theirs outlives the app.
        if let Some(subscriptions) = &self.user_subscriptions {
            subscriptions.stop().await;
        }
        let problems = self.agents.shutdown().await;
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems.join("\n").into())
        }
    }
    /// Launches the agents of the tabs a relaunch restored, as `open_agent_space` does. Each failure shows on its tab.
    pub async fn restore_agent_spaces(
        &self,
        resources_dir: Option<String>,
    ) -> Result<(), CoreError> {
        self.restore_with(self.read_launch(resources_dir)).await
    }
}

impl DevoraCore {
    fn read_launch(&self, resources_dir: Option<String>) -> agents::Launch {
        let resources = resources_dir.map(PathBuf::from);
        let app_version = app_version(resources.as_deref());
        let read =
            agents::resolve_launch_context(self.config_path.clone(), resources, self.log.shared());
        let (keychain, user_messages, artifacts) = (
            self.keychain.clone(),
            self.agent_messages(),
            self.agent_artifacts(),
        );
        self.agents.launch(async move {
            Ok(LaunchContext {
                keychain,
                user_messages,
                artifacts,
                app_version,
                ..read.await?
            })
        })
    }

    async fn restore_with(&self, launch: agents::Launch) -> Result<(), CoreError> {
        // Before any agent launches, so each launches on its links.
        if let Err(error) = self.migrate_prompt_sections().await {
            self.log.report(&format!(
                "The intro and custom sections couldn't all become prompt sections: {error}"
            ));
        }
        // Then templates, which need every form's links.
        if let Err(error) = self.migrate_prompt_templates().await {
            self.log.report(&format!(
                "The agents couldn't all move to prompt templates: {error}"
            ));
        }
        if let Err(error) = self.remove_roles_from_config() {
            self.log.report(&format!(
                "The agent role couldn't be removed from the settings: {error}"
            ));
        }
        self.agents.restore(launch).await?;
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests;
