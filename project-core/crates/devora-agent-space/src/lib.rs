//! Agent Space directories and their instructions, rendered at creation and again when what they're rendered from
//! changes (ADR-012, `refresh`).
//! Each open space holds a plain OS lock until its session has stopped. Incomplete
//! creations remain visible as invalid entries after a process crash. Ordinary
//! failures synchronously deregister worktrees and clean up the reserved path.
//! The blocking catalogue lock covers short reservation/removal sections. Listing
//! is read-only, and each space retains its own ownership lock while creating or open; opening one waits a moment
//! (`LOCK_WAIT`) for a holder that only writes to it, and fails for one that keeps it.
pub mod artifacts;
pub mod base_notice;
pub mod bases;
mod compaction;
mod db;
pub mod github;
pub mod github_identity;
pub mod inbox;
use github_identity::GitHubIdentity;
mod inputs;
pub mod memory_core;
mod notifications;
pub mod refresh;
mod restart_notice;
mod running;
pub mod sections;
pub mod session_refresh;
mod sources;
pub use sources::{check_github_identity, AGENT_KEY, SHIMS};
/// What runs subscriptions, for a subscriber other than an agent: the user's (`devora-core`'s `UserSubscriptions`), with the
/// rules an agent's follow (`subscriptions`) and a runner of its own (`Runner::for_user`).
pub mod watch {
    pub use crate::github::PullRequest;
    pub use crate::sources::{Clock, Report, Runner, WallClock, LINE_LIMIT};
    pub use crate::subscriptions::{
        Printed, Source, State, Subscription, BUDGET, FARTHEST, LIMIT, SHORTEST_WAIT, USUAL_WAIT,
    };
}
mod submit;
mod subscriptions;
pub mod template;
pub mod user_messages;
pub use compaction::{
    Context, Progress as CompactionProgress, DEFAULT_THRESHOLD as DEFAULT_COMPACT_THRESHOLD,
};
pub use inputs::{fields, preview, Field, Source};
pub use notifications::{one_line, Notification};
pub use restart_notice::AppRun;
pub use running::{
    actor_stopped, stopped_before_running, ActiveModel, ChosenEffort, ChosenModel,
    GlobalPauseCheck, RunningSpace, SpaceEvent, SpaceHandle, RELAUNCH_TO_COMPACT,
};

use db::{storage, Db};
use devora_agent::session::{Instructions, Plugin, Resume, SessionOptions, ToolGroup};
use devora_app::log::Log;
use devora_config::config;
use devora_platform::lock::FileLock;
use devora_workspace::{
    creation::{self, CreationHandle, EventSink},
    operation::{self, Ending, OnFailure},
    workspace,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const DATABASE: &str = ".agent-space.db";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    pub name: String,
    pub role: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreationForm {
    pub name: String,
    pub role: Option<String>,
    pub repos: Vec<String>,
    /// The template's inputs. Creation stores only the agent's own values, the ones that differ from its profile's
    /// (`inputs::own`), so every other input follows the profile when the instructions render again.
    pub inputs: BTreeMap<String, String>,
    /// Whether the instructions are appended to Claude Code's own system prompt,
    /// keeping its coding instructions, rather than replacing it.
    #[serde(default = "keep_by_default")]
    pub keep_coding_instructions: bool,
    /// The model and effort chosen at creation, used for every launch. Agents
    /// created before the choice existed have none and follow the profile's
    /// Claude settings.
    #[serde(default)]
    pub model: Option<ModelChoice>,
    /// The Claude Code command the agent runs, as its profile had it configured when the agent was created (a name or a
    /// path, `devora_config::config::claude_command`), which creation fills in. Every launch resolves it anew, so a
    /// changed `PATH` applies while a changed setting doesn't. Agents created before the setting existed have none and
    /// run `claude`.
    #[serde(default)]
    pub command: Option<String>,
    /// The GitHub identity the user chose for the agent (`github_identity`), stored with the agent rather than in its
    /// creation form, since the user may change it later.
    #[serde(skip)]
    pub github_identity: Option<GitHubIdentity>,
    /// The agent's intro and prompt sections, as links to inventory entries (`sections`).
    #[serde(default)]
    pub sections: sections::Sections,
}

fn keep_by_default() -> bool {
    true
}

/// The model an agent runs, with its effort; no effort leaves it to Claude Code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelChoice {
    pub model: String,
    pub effort: Option<String>,
}

/// The model the New Agent form starts with.
pub const DEFAULT_MODEL: &str = "opus";

/// What the New Agent form starts with: [`DEFAULT_MODEL`], and the effort the
/// user set for the profile or in User Defaults, or none when neither sets one
/// (the built-in default doesn't count), leaving the effort to Claude Code.
pub fn model_defaults(global_config: &Path, profile: &Path) -> Result<ModelChoice, String> {
    let profile = profile.to_str().ok_or("profile path is not UTF-8")?;
    let effort = config::claude_launch(global_config, Some(profile))?.effort;
    Ok(ModelChoice {
        model: DEFAULT_MODEL.into(),
        effort: if effort.stored { effort.value } else { None },
    })
}

fn validate_model(choice: &ModelChoice) -> Result<(), String> {
    if choice.model.trim().is_empty() {
        return Err("the agent's model must not be empty".into());
    }
    if let Some(effort) = &choice.effort {
        if !config::CLAUDE_EFFORT_LEVELS.contains(&effort.as_str()) {
            return Err(format!(
                "effort must be one of {}",
                config::CLAUDE_EFFORT_LEVELS.join(", ")
            ));
        }
    }
    Ok(())
}

/// Host-owned selected plugins, behavioral settings and scrubbed transport
/// environment, whose `PATH` and `HOME` are where a Claude Code command is looked
/// up ([`claude_program`]). Configured tool env belongs in settings.env. Credentials
/// stay in environment. The containing profile supplies alias values, and the model and
/// effort of agents created without a [`ModelChoice`].
#[derive(Clone)]
pub struct LaunchContext {
    pub global_config: PathBuf,
    pub plugins: Vec<Plugin>,
    pub settings: Value,
    pub environment: BTreeMap<String, String>,
    /// Where a GitHub identity's keychain item is read from: the host's, so that tests never reach the login keychain.
    pub keychain: Arc<dyn devora_platform::credentials::Keychain>,
    /// Where the agent's messages to the user go (`message_user`, `read_message`): the host's user inbox.
    pub user_messages: Arc<dyn user_messages::UserMessages>,
    /// Where `watch_artifact`, `reply_to_comment` and the artifacts the agent publishes go: the host's artifact watch.
    pub artifacts: Arc<dyn artifacts::Artifacts>,
    /// The app's version, for what Devora reports of itself.
    pub app_version: String,
}

#[derive(Debug)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub identity: Option<Identity>,
    /// Its prompt sections, read with its identity.
    pub sections: Option<sections::Sections>,
    pub error: Option<String>,
}

pub struct Space {
    path: PathBuf,
    profile: PathBuf,
    db: Db,
    _ownership: FileLock,
    identity: Identity,
    form: CreationForm,
    instructions: String,
    resume: Resume,
    /// The handoff a launch found and the first turn it makes of it (`session_refresh`), for the actor to send.
    handoff: Option<(String, String)>,
    /// What the last render couldn't read of the agent's prompt sections (`sections`).
    section_problems: Vec<sections::Problem>,
}

/// The transcript's row where a conversation was cleared (`Space::clear_conversation`).
pub const CONVERSATION_CLEARED: &str =
    "Conversation cleared: the agent starts a new one, and no longer has what's above.";

pub fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.trim() != name
        || name.starts_with('.')
        || name
            .chars()
            .any(|c| c.is_control() || c == '/' || c == '\\')
    {
        return Err(format!("invalid agent space name: {name:?}"));
    }
    Ok(())
}

fn open_lock_file(path: &Path) -> Result<File, String> {
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!("lock cannot be a symlink: {}", path.display()));
    }
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .map_err(storage)
}

/// How long opening a space waits for its lock: longer than a holder that only writes to it (a queued notification, a
/// paused agent's changed model) keeps it, so two such never fail each other, nor a launch that meets one.
const LOCK_WAIT: std::time::Duration = std::time::Duration::from_millis(250);

const IN_USE: &str = "agent space is in use";

/// Whether `error` is an open's refusal because another holder has the space (a running or launching agent, another
/// Devora), which a caller with another way to reach that holder acts on.
pub fn is_in_use(error: &str) -> bool {
    error.starts_with(IN_USE)
}

/// Tries `attempt` a moment apart for as long as it finds what it wants held (its inner error), up to `wait`, after
/// which the holder's refusal is the answer. An outer error is no holder's, and is returned at once.
fn waiting_out<T>(
    wait: std::time::Duration,
    mut attempt: impl FnMut() -> Result<Result<T, String>, String>,
) -> Result<T, String> {
    let started = std::time::Instant::now();
    loop {
        match attempt()? {
            Ok(got) => return Ok(got),
            Err(held) if started.elapsed() >= wait => return Err(held),
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(5)),
        }
    }
}

fn lock(path: &Path) -> Result<FileLock, String> {
    FileLock::try_exclusive(open_lock_file(path)?).map_err(|e| format!("{IN_USE}: {e}"))
}

/// The directory holding `profile`'s agent spaces, the one place its path is made: resolved, through a symlink too, so
/// that every path under it (a space's, the one its instructions name, the one `debi` finds itself in) is the same. It
/// may not exist yet: then it is where it will be made.
pub fn agent_spaces(profile: &Path) -> Result<PathBuf, String> {
    let catalogue = fs::canonicalize(profile)
        .map_err(storage)?
        .join("agent-spaces");
    match fs::canonicalize(&catalogue) {
        Ok(resolved) => Ok(resolved),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(catalogue),
        Err(error) => Err(storage(error)),
    }
}

fn catalogue_lock(root: &Path) -> Result<FileLock, String> {
    FileLock::exclusive(open_lock_file(&root.join(".lock"))?).map_err(storage)
}

fn reserve(root: &Path, path: &Path, name: &str) -> Result<FileLock, String> {
    let _catalogue = catalogue_lock(root)?;
    match fs::create_dir(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(format!("agent space '{name}' already exists"));
        }
        Err(error) => return Err(storage(error)),
    }
    match lock(&path.join(".agent-space.lock")) {
        Ok(ownership) => Ok(ownership),
        Err(error) => {
            if let Err(cleanup) = fs::remove_dir_all(path) {
                return Err(format!("{error}; cleanup failed: {cleanup}"));
            }
            Err(error)
        }
    }
}

fn checked_path(root: &Path, name: &str) -> Result<PathBuf, String> {
    validate_name(name)?;
    let path = root.join(name);
    let metadata = fs::symlink_metadata(&path).map_err(storage)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err("agent space path must be a real directory".into());
    }
    Ok(path)
}

fn remove_directory(root: &Path, path: &Path) -> Result<(), String> {
    // Spaces also contain memory and other agent-owned directories. Only linked
    // worktrees need Git deregistration before the whole space is removed.
    let repos = workspace::list_repo_subdirs(path)
        .into_iter()
        .filter(|name| path.join(name).join(".git").is_file())
        .collect();
    workspace::remove_worktrees(path, repos)?;
    let _catalogue = catalogue_lock(root)?;
    fs::remove_dir_all(path).map_err(storage)
}

impl Space {
    /// Blocking disk/git creation. Caller may run this on its existing operation
    /// thread and use the same cancellation/progress types as workspace creation.
    pub fn create(
        profile: &Path,
        form: CreationForm,
        global_config: &Path,
        handle: &CreationHandle,
        events: &EventSink,
        warnings: &mut Vec<String>,
    ) -> Ending<Self> {
        let prepared = (|| {
            validate_name(&form.name)?;
            if let Some(choice) = &form.model {
                validate_model(choice)?;
            }
            let profile = fs::canonicalize(profile).map_err(storage)?;
            let mut form = form;
            form.command = Some(config::claude_command(global_config, profile.to_str()));
            fs::create_dir_all(profile.join("agent-spaces")).map_err(storage)?;
            let root = agent_spaces(&profile)?;
            let path = root.join(&form.name);
            {
                let _catalogue = catalogue_lock(&root)?;
                if fs::symlink_metadata(&path).is_ok() {
                    return Err(format!("agent space '{}' already exists", form.name));
                }
            }
            let registered = workspace::get_registered_repos(
                profile.to_str().ok_or("profile path is not UTF-8")?,
            )?;
            let mut names = HashSet::from([
                "memory".to_owned(),
                DATABASE.to_owned(),
                ".agent-space.lock".to_owned(),
            ]);
            for source in &form.repos {
                let expanded = config::expand_tilde(source)?;
                let source_path = fs::canonicalize(&expanded).map_err(storage)?;
                if !registered
                    .iter()
                    .any(|repo| fs::canonicalize(&repo.path).is_ok_and(|p| p == source_path))
                {
                    return Err(format!("repo is not registered in this profile: {source}"));
                }
                let name = Path::new(&expanded)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or("invalid repo name")?;
                validate_name(name)?;
                if !names.insert(name.to_lowercase()) {
                    return Err(format!("duplicate or reserved repo name: {name}"));
                }
            }
            let prefilled = inputs::prefilled(&profile, global_config, &form.sections)?;
            let form = inputs::own(&prefilled, form)?;
            let linked = (form.sections.version >= sections::VERSION)
                .then(|| {
                    sections::render(&form.sections, &profile, global_config, &|_, _| Ok(None))
                })
                .transpose()?;
            let filled = linked
                .as_ref()
                .map_or_else(|| form.clone(), |rendered| rendered.fill(&form));
            let (role, instructions) = inputs::render(
                prefilled,
                &filled,
                &path,
                linked.as_ref().map_or(&[], |rendered| &rendered.texts),
            )?;
            let identity = Identity {
                name: form.name.clone(),
                role,
            };
            let ownership = reserve(&root, &path, &form.name)?;
            Ok((
                profile,
                form,
                root,
                path,
                identity,
                instructions,
                ownership,
                linked,
            ))
        })();
        let (profile, form, root, path, identity, instructions, ownership, linked) = match prepared
        {
            Ok(prepared) => prepared,
            Err(message) => return Ending::Failed(message),
        };
        // Past `reserve`, the directory is this creation's own, so rolling it back can never touch another's.
        operation::run(
            handle,
            || {
                let mut db = Db::create(&path.join(DATABASE), &identity, &form, &instructions)?;
                db.set_github_identity(form.github_identity.as_ref())?;
                if let Some(rendered) = &linked {
                    rendered.keep(&mut db)?;
                }
                fs::create_dir(path.join("memory")).map_err(storage)?;
                creation::create_worktrees(
                    handle,
                    profile.to_str().ok_or("profile path is not UTF-8")?,
                    &path,
                    &form.repos,
                    events,
                    warnings,
                )?;
                db.finish_creation()?;
                let (_, _, _, resume) = db.load()?;
                Ok((db, resume))
            },
            || remove_directory(&root, &path),
            OnFailure::RollBack,
        )
        .and_then(|(db, resume)| {
            Ok(Self {
                path,
                profile,
                db,
                _ownership: ownership,
                identity,
                form,
                instructions,
                resume,
                handoff: None,
                section_problems: vec![],
            })
        })
    }

    pub fn open(profile: &Path, name: &str) -> Result<Self, String> {
        let profile = fs::canonicalize(profile).map_err(storage)?;
        let root = agent_spaces(&profile)?;
        let (path, ownership) = waiting_out(LOCK_WAIT, || {
            // The catalogue's lock is held for one try only, so waiting here holds up no other space.
            let _catalogue = catalogue_lock(&root)?;
            let path = checked_path(&root, name)?;
            Ok(lock(&path.join(".agent-space.lock")).map(|ownership| (path, ownership)))
        })?;
        let db = Db::open(&path.join(DATABASE), false)?;
        let (identity, form, instructions, resume) = db.load()?;
        if identity.name != name {
            return Err("agent space database name disagrees with its directory".into());
        }
        Ok(Self {
            path,
            profile,
            db,
            _ownership: ownership,
            identity,
            form,
            instructions,
            resume,
            handoff: None,
            section_problems: vec![],
        })
    }

    /// An agent's creation form, read without taking its space, so a running agent's can be read too.
    /// The last notice Template v2's migration told the user of the agent `name` (`sections::Change::Told`).
    /// Read-only, so a running agent's space can be read.
    pub fn template_notice(profile: &Path, name: &str) -> Result<Option<String>, String> {
        let path = checked_path(&agent_spaces(profile)?, name)?;
        Db::open(&path.join(DATABASE), true)?.template_notice()
    }

    pub fn read_form(profile: &Path, name: &str) -> Result<CreationForm, String> {
        let path = checked_path(&agent_spaces(profile)?, name)?;
        let (_, form, _, _) = Db::open(&path.join(DATABASE), true)?.load()?;
        Ok(form)
    }

    /// The instructions the agent `name` would have with its role, own intro and links set as given (its instructions
    /// sheet's preview): its stored form with them applied as setting them does (`sections::set`), rendered as its next
    /// render would, a missing entry as its last text. Read-only, so a running agent's space can be previewed.
    pub fn instructions_preview(
        profile: &Path,
        global_config: &Path,
        name: &str,
        role: &Option<String>,
        intro: &Option<String>,
        links: &sections::Sections,
    ) -> Result<String, String> {
        let profile = fs::canonicalize(profile).map_err(storage)?;
        let path = checked_path(&agent_spaces(&profile)?, name)?;
        let db = Db::open(&path.join(DATABASE), true)?;
        let (_, form, _, _) = db.load()?;
        let form = sections::set(name, &form, role, intro, links, &profile, global_config)?;
        let rendered = sections::render(&form.sections, &profile, global_config, &|scope, key| {
            sections::kept(&db, scope, key)
        })?;
        let prefilled = inputs::prefilled(&profile, global_config, &form.sections)?;
        inputs::render(prefilled, &rendered.fill(&form), &path, &rendered.texts)
            .map(|(_, text)| text)
    }

    /// The agent's instructions as they render now, and as they would with `change` (a `Change::UseTemplate`) made,
    /// without making it: what Template v2's migration compares before moving an agent.
    pub fn template_preview(
        profile: &Path,
        global_config: &Path,
        name: &str,
        change: &sections::Change,
    ) -> Result<(String, String), String> {
        let profile = fs::canonicalize(profile).map_err(storage)?;
        let path = checked_path(&agent_spaces(&profile)?, name)?;
        let db = Db::open(&path.join(DATABASE), true)?;
        let (_, form, _, _) = db.load()?;
        let render = |form: &CreationForm| -> Result<String, String> {
            let kept = |scope, key: &str| sections::kept(&db, scope, key);
            let prefilled = inputs::prefilled(&profile, global_config, &form.sections)?;
            let form = inputs::own(&prefilled, form.clone())?;
            if form.sections.version < sections::VERSION {
                return inputs::render(prefilled, &form, &path, &[]).map(|(_, text)| text);
            }
            let rendered = sections::render(&form.sections, &profile, global_config, &kept)?;
            inputs::render(prefilled, &rendered.fill(&form), &path, &rendered.texts)
                .map(|(_, text)| text)
        };
        let before = render(&form)?;
        let after =
            render(&sections::with_template(&form, change).ok_or("not a change to a template")?)?;
        Ok((before, after))
    }

    pub fn list(profile: &Path) -> Result<Vec<Entry>, String> {
        let root = match agent_spaces(profile) {
            Ok(root) => root,
            // No profile, so no spaces either.
            Err(_) if !profile.exists() => return Ok(vec![]),
            Err(error) => return Err(error),
        };
        let directory = match fs::read_dir(root) {
            Ok(directory) => directory,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(error) => return Err(storage(error)),
        };
        let mut entries = vec![];
        for item in directory {
            let item = item.map_err(storage)?;
            let name = item.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let result = checked_path(item.path().parent().ok_or("space has no parent")?, &name)
                .and_then(|path| Db::open(&path.join(DATABASE), true))
                .and_then(|db| db.load())
                .and_then(|(identity, form, _, _)| {
                    if identity.name == name {
                        Ok((identity, form.sections))
                    } else {
                        Err("database name disagrees with directory".into())
                    }
                });
            let (identity, sections, error) = match result {
                Ok((identity, sections)) => (Some(identity), Some(sections), None),
                Err(error) => (None, None, Some(error)),
            };
            entries.push(Entry {
                name,
                path: item.path(),
                identity,
                sections,
                error,
            });
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(entries)
    }

    pub fn delete(profile: &Path, name: &str) -> Result<(), String> {
        let root = agent_spaces(profile)?;
        let (path, _ownership) = {
            let _catalogue = catalogue_lock(&root)?;
            validate_name(name)?;
            // A retry may follow successful directory removal but a failed
            // app-state cleanup. Keep deletion idempotent without following links.
            if matches!(fs::symlink_metadata(root.join(name)), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
            {
                return Ok(());
            }
            let path = checked_path(&root, name)?;
            let ownership = lock(&path.join(".agent-space.lock"))?;
            (path, ownership)
        };
        remove_directory(&root, &path)
    }

    /// The bounded startup tail. Read older items with history_before.
    pub fn history(&self) -> Result<Vec<devora_agent::transcript::TranscriptItem>, String> {
        self.db.history_before(None, 200)
    }

    /// The GitHub identity of the agent `name` of `profile`, read without holding its space, so also while it runs;
    /// none for one that acts as the user, or whose space is from before identities (version 10).
    pub fn read_github_identity(
        profile: &Path,
        name: &str,
    ) -> Result<Option<GitHubIdentity>, String> {
        let root = agent_spaces(profile)?;
        let path = checked_path(&root, name)?;
        let db = Db::open(&path.join(DATABASE), true)?;
        db.load()?;
        if db.version()? < 10 {
            return Ok(None);
        }
        db.github_identity()
    }

    /// Read an older page in chronological order. None selects the latest page.
    /// Works also while the process owner holds the space.
    pub fn history_before(
        profile: &Path,
        name: &str,
        before: Option<u64>,
        limit: u32,
    ) -> Result<Vec<devora_agent::transcript::TranscriptItem>, String> {
        let root = agent_spaces(profile)?;
        let path = checked_path(&root, name)?;
        let db = Db::open(&path.join(DATABASE), true)?;
        db.load()?;
        db.history_before(before, limit.clamp(1, 500))
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }
    pub fn form(&self) -> &CreationForm {
        &self.form
    }
    /// Sets the model the agent launches with from now on, keeping its effort; an agent created before the model was
    /// chosen at creation (no stored choice) gets Claude Code's default effort. A running agent's goes through
    /// `SpaceHandle::set_model`, which also tells its CLI.
    pub fn set_model(&mut self, model: &str) -> Result<(), String> {
        let choice = ModelChoice {
            model: model.to_owned(),
            effort: self
                .form
                .model
                .as_ref()
                .and_then(|choice| choice.effort.clone()),
        };
        self.db.set_model(&choice)?;
        self.form.model = Some(choice);
        Ok(())
    }
    /// Sets the effort the agent launches with from now on (none leaves it to Claude Code), keeping its model; an agent
    /// created before the model was chosen at creation (no stored choice) keeps `running_model`, the one it runs now. A
    /// running agent's goes through `SpaceHandle::set_effort`, which also tells its CLI.
    pub fn set_effort(&mut self, effort: Option<&str>, running_model: &str) -> Result<(), String> {
        let choice = ModelChoice {
            model: self
                .form
                .model
                .as_ref()
                .map_or(running_model, |choice| choice.model.as_str())
                .to_owned(),
            effort: effort.map(str::to_owned),
        };
        validate_model(&choice)?;
        self.db.set_model(&choice)?;
        self.form.model = Some(choice);
        Ok(())
    }
    /// Queues `event` for the agent (`notifications`), which gets it after its next launch. A running agent's goes
    /// through `SpaceHandle::notify`, which also starts its countdown.
    pub fn notify(&mut self, event: &Notification) -> Result<(), String> {
        self.db.queue_notification(event)
    }
    /// The agent's subscriptions and the notifications waiting for it, as the user sees them (`inbox`). A running
    /// agent's go through `SpaceHandle::inbox`.
    pub fn inbox(&self) -> Result<inbox::Inbox, String> {
        inbox::read(&self.db, &Default::default(), inbox::WARN_AFTER)
    }
    /// Removes the agent's subscription `id` for the user, telling the agent in its queue, with the user's `message`
    /// if they gave one. A running agent's goes through `SpaceHandle::remove_subscription`.
    pub fn remove_subscription(&mut self, id: i64, message: Option<&str>) -> Result<(), String> {
        inbox::remove(&mut self.db, id, message)
    }
    /// Drops the notification `id` queued for the agent, for the user (`inbox::drop_queued`). A running agent's goes
    /// through `SpaceHandle::drop_queued`.
    pub fn drop_queued(&mut self, id: i64, log: &Log) -> Result<(), String> {
        inbox::drop_queued(&mut self.db, id, &self.identity.name, log)
    }
    /// The events queued for the agent and not yet sent, oldest first.
    pub fn queued_notifications(&self) -> Result<Vec<Notification>, String> {
        Ok(self
            .db
            .queued_notifications()?
            .into_iter()
            .map(|queued| queued.event)
            .collect())
    }
    pub fn instructions(&self) -> &str {
        &self.instructions
    }

    /// The agent's role and instructions as they render now (ADR-012): the profile's current template, config inputs
    /// and knowledge bases, under the agent's own values. A space whose form is from before it kept only its own values
    /// is migrated first (`inputs::migrate`), and the log names the inputs it kept as its own, since nothing shows them
    /// yet and a later change to them in the profile won't reach the agent.
    pub fn current_instructions(
        &mut self,
        global_config: &Path,
        log: &Log,
    ) -> Result<(String, String), String> {
        let prefilled = inputs::prefilled(&self.profile, global_config, &self.form.sections)?;
        self.keep_own_inputs(&prefilled, log)?;
        if self.form.sections.version < sections::VERSION {
            self.section_problems.clear();
            return inputs::render(prefilled, &self.form, &self.path, &[]);
        }
        let db = &self.db;
        let rendered = sections::render(
            &self.form.sections,
            &self.profile,
            global_config,
            &|scope, key| sections::kept(db, scope, key),
        )?;
        rendered.keep(&mut self.db)?;
        let form = rendered.fill(&self.form);
        let texts = rendered.texts;
        self.section_problems = rendered.problems;
        inputs::render(prefilled, &form, &self.path, &texts)
    }

    /// Migrates a form from before it kept only its own values (`inputs::migrate`), against the config as it is now;
    /// the log names the inputs it kept as its own, since nothing shows them yet and a later change to them in the
    /// profile won't reach the agent.
    fn keep_own_inputs(&mut self, prefilled: &inputs::Inputs, log: &Log) -> Result<(), String> {
        if self.db.own_inputs()? {
            return Ok(());
        }
        let (form, kept) = inputs::migrate(prefilled, self.form.clone())?;
        self.db.set_own_form(&form, &self.form)?;
        self.form = form;
        log.write(
            devora_app::log::Level::Info,
            &format!(
                "{}: its creation form now keeps only its own values; kept as its own: {}",
                self.identity.name,
                if kept.is_empty() {
                    "none".into()
                } else {
                    kept.join(", ")
                }
            ),
        );
        Ok(())
    }

    /// Applies a change to the agent's prompt sections and stores its form; whether the form changed, so that its
    /// instructions need rendering again.
    pub fn change_sections(
        &mut self,
        change: &sections::Change,
        log: &Log,
    ) -> Result<bool, String> {
        if let sections::Change::SetTemplate {
            template,
            global_config,
        } = change
        {
            sections::may_use(
                &self.identity.name,
                &self.form,
                template,
                &self.profile,
                global_config,
            )?;
        }
        if let sections::Change::Migrate { global_config, .. }
        | sections::Change::UseTemplate { global_config, .. }
        | sections::Change::SetTemplate { global_config, .. } = change
        {
            // What is the agent's own is known only once its form keeps nothing else, which needs the config's intro
            // and custom sections, still there while this migration runs.
            let prefilled = inputs::prefilled(&self.profile, global_config, &self.form.sections)?;
            self.keep_own_inputs(&prefilled, log)?;
        }
        let mut form = self.form.clone();
        match change {
            sections::Change::Rename { scope, from, to } => {
                if !form.sections.rename(*scope, from, to) {
                    return Ok(false);
                }
                self.db.rename_section(&form, *scope, from, to)?;
                self.form = form;
                return Ok(true);
            }
            sections::Change::Set {
                role,
                intro,
                sections,
                global_config,
            } => {
                form = sections::set(
                    &self.identity.name,
                    &form,
                    role,
                    intro,
                    sections,
                    &self.profile,
                    global_config,
                )?;
            }
            sections::Change::Told { notice } => {
                self.db.set_template_notice(notice)?;
                return Ok(false);
            }
            sections::Change::SetTemplate { template, .. } => {
                if form.sections.template.as_ref() == Some(template) {
                    return Ok(false);
                }
                form.sections = sections::Sections {
                    version: sections::VERSION,
                    intro: None,
                    list: vec![],
                    template: Some(template.clone()),
                };
            }
            sections::Change::UseTemplate { .. } => {
                if form.sections.template.is_some() {
                    return Ok(false);
                }
                form = sections::with_template(&form, change).expect("a change to a template");
            }
            sections::Change::Migrate {
                intro,
                sections: followed,
                ..
            } => {
                if form.sections.version >= sections::VERSION {
                    return Ok(false);
                }
                let own_sections = form
                    .inputs
                    .remove("custom.sections")
                    .filter(|text| !text.trim().is_empty());
                let list = match own_sections {
                    Some(text) => {
                        let name = sections::keep_as_entry(
                            &devora_config::agent::sections::folder(&self.profile),
                            &format!("{}'s sections", self.identity.name),
                            &text,
                        )?;
                        vec![sections::Link {
                            scope: sections::Scope::Profile,
                            name,
                        }]
                    }
                    None => followed.iter().cloned().collect(),
                };
                // An intro of its own stays the agent's own; otherwise it links to the one it followed.
                let intro = if form.inputs.contains_key("intro") {
                    None
                } else {
                    intro.clone()
                };
                form.sections = sections::Sections {
                    version: sections::VERSION,
                    intro,
                    list,
                    template: None,
                };
            }
        }
        self.db.set_form(&form)?;
        self.form = form;
        Ok(true)
    }

    /// The linked entries the last render couldn't read, so they rendered as their last text.
    pub fn section_problems(&self) -> &[sections::Problem] {
        &self.section_problems
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn saved_session(&self) -> &Resume {
        &self.resume
    }
    /// The memory core's budget (`memory_core`), as the last compaction boundary left it.
    pub fn memory_budget(&self) -> Result<memory_core::Budget, String> {
        self.db.memory_budget()
    }

    /// The model and effort the agent launches with: the ones stored with it, or its profile's for an agent created
    /// before they were chosen at creation. It needs no Claude Code command, so it holds for an agent whose command
    /// can't be run.
    pub fn launch_model(
        &self,
        context: &LaunchContext,
    ) -> Result<(String, Option<String>), String> {
        match &self.form.model {
            Some(choice) => Ok((choice.model.clone(), choice.effort.clone())),
            None => self.launch_model_of(&self.claude_launch(context)?),
        }
    }

    fn launch_model_of(
        &self,
        launch: &config::ClaudeLaunchSettings,
    ) -> Result<(String, Option<String>), String> {
        if let Some(choice) = &self.form.model {
            return Ok((choice.model.clone(), choice.effort.clone()));
        }
        let required = |value: &Option<String>, key: &str| {
            value
                .clone()
                .ok_or_else(|| format!("agent session requires explicit {key}"))
        };
        // A profile whose effort is "none" leaves `ccc` to Claude Code's default, but an agent from before efforts were chosen at creation launches with one: Devora's default.
        let effort = launch
            .effort
            .value
            .clone()
            .unwrap_or_else(|| config::DEFAULT_CLAUDE_EFFORT.to_owned());
        Ok((required(&launch.model, "default-model")?, Some(effort)))
    }

    fn claude_launch(
        &self,
        context: &LaunchContext,
    ) -> Result<config::ClaudeLaunchSettings, String> {
        config::claude_launch(
            &context.global_config,
            Some(self.profile.to_str().ok_or("profile path is not UTF-8")?),
        )
    }

    pub fn session_options(&self, context: &LaunchContext) -> Result<SessionOptions, String> {
        let launch = self.claude_launch(context)?;
        let (model, effort) = self.launch_model_of(&launch)?;
        let mut behavior = launch_settings(context, &launch)?;
        // Only a launch the app can answer the hook for: one with the app's IPC port and the agent's key.
        if context.environment.contains_key(AGENT_KEY)
            && context.environment.contains_key("DEVORA_IPC_PORT")
        {
            with_memory_core_hook(&mut behavior)?;
        }
        Ok(SessionOptions {
            program: claude_program(self.command(), &self.profile, context)?,
            working_directory: self.path.clone(),
            instructions: if self.form.keep_coding_instructions {
                Instructions::Append(self.instructions.clone())
            } else {
                Instructions::Replace(self.instructions.clone())
            },
            model,
            effort,
            permission_mode: "auto".into(),
            plugins: context.plugins.clone(),
            settings: behavior,
            environment: {
                let mut environment = context.environment.clone();
                // debi finds the profile by the current directory only inside a workspace, so in a space it falls back to
                // the global config and misses the profile's settings: `submit_pr` then opened no tracker task.
                environment.insert(
                    "DEBI_PROFILE_PATH".into(),
                    self.profile
                        .to_str()
                        .ok_or("profile path is not UTF-8")?
                        .to_owned(),
                );
                if self.db.github_identity()?.is_some() {
                    github_identity::launch_as_identity(&mut environment);
                }
                environment
            },
            resume: Some(self.resume.clone()),
            tools: [
                subscriptions::tools(),
                user_messages::tools(),
                artifacts::tools(),
                vec![session_refresh::tool()],
            ]
            .concat(),
            tool_groups: tool_groups(&context.global_config, &self.profile)?,
        })
    }

    /// The Claude Code command the agent runs: the one stored when it was created, or `claude` for an agent from before.
    pub fn command(&self) -> &str {
        self.form
            .command
            .as_deref()
            .unwrap_or(config::DEFAULT_CLAUDE_COMMAND)
    }

    /// Sets the Claude Code command the agent runs from its next launch on: a name, or a full path (`/…` or `~/…`), as
    /// its profile's setting takes. A running agent's CLI keeps the command it was launched with.
    pub fn set_command(&mut self, command: &str) -> Result<(), String> {
        let command = command.trim();
        if command.is_empty() {
            return Err("the agent's Claude Code command must not be empty".into());
        }
        config::check_claude_command(command)?;
        self.db.set_command(command)?;
        self.form.command = Some(command.to_owned());
        Ok(())
    }

    /// Switches the agent to `command` with `choice` (a model `command` offers, where the agent's own isn't), both from
    /// its next launch on and in one write, so no launch sees one without the other. What it had before stays as what
    /// [`Space::use_previous_command`] restores, until a launch through the new command gets ready.
    pub fn switch_command(&mut self, command: &str, choice: ModelChoice) -> Result<(), String> {
        let command = command.trim();
        if command.is_empty() {
            return Err("the agent's Claude Code command must not be empty".into());
        }
        config::check_claude_command(command)?;
        self.db.switch_command(command, &choice, &self.form.model)?;
        self.form.command = Some(command.to_owned());
        self.form.model = Some(choice);
        Ok(())
    }

    /// After a launch that couldn't resume the conversation through a changed command: goes back to the command of the
    /// last launch that got ready ([`Space::changed_command`]), with the model and effort a switch had moved the agent
    /// off, which that command offers, in one write.
    pub fn use_previous_command(&mut self) -> Result<(), String> {
        let previous = self
            .changed_command()?
            .ok_or("This agent has no earlier command to go back to.")?;
        let model = self.db.previous_model()?;
        self.db.go_back(&previous, model.as_ref())?;
        self.form.command = Some(previous);
        if let Some(model) = model {
            self.form.model = model;
        }
        Ok(())
    }

    /// The agent's GitHub identity; none: it acts as the user.
    pub fn github_identity(&self) -> Result<Option<GitHubIdentity>, String> {
        self.db.github_identity()
    }

    /// Sets the GitHub identity of an agent that isn't running (`SpaceHandle::set_github_identity` for one that is).
    pub fn set_github_identity(&mut self, identity: Option<&GitHubIdentity>) -> Result<(), String> {
        self.db.set_github_identity(identity)
    }

    /// Records what an agent that isn't running posted through its `gh` (`SpaceHandle::posted` for one that is).
    pub fn posted(&mut self, posted: &github::Posted) -> Result<(), String> {
        self.db.record_posted(posted)
    }

    /// Gives up the agent's conversation in Claude Code, for a launch that can't resume it (through a command that keeps
    /// its sessions elsewhere): the next launch starts a new one. Devora's own record of the old one stays in the
    /// transcript, under a row saying the agent no longer has it; the agent's `memory/` is untouched.
    pub fn clear_conversation(&mut self) -> Result<(), String> {
        self.start_new_conversation(
            devora_agent::transcript::SystemKind::Warning,
            CONVERSATION_CLEARED,
        )
    }

    /// Gives the conversation up for a new one, the old one left in the transcript under a `kind` row saying `text`.
    pub(crate) fn start_new_conversation(
        &mut self,
        kind: devora_agent::transcript::SystemKind,
        text: &str,
    ) -> Result<(), String> {
        let fresh = Resume {
            session_id: uuid::Uuid::new_v4().to_string(),
            has_conversation: false,
        };
        let mut transcript = self.db.fold(&self.resume.session_id)?;
        let mut changes = transcript.interrupt(false);
        changes.push(transcript.system(
            kind,
            text,
            serde_json::json!({"cleared_session_id": self.resume.session_id}),
        ));
        self.db.clear_conversation(&fresh, &mut changes)?;
        self.resume = fresh;
        Ok(())
    }

    /// The command of the agent's last launch that got ready, when its next launch runs another: what a launch that
    /// can't resume the conversation through the new command can go back to. Changing the command again before any
    /// launch through a new one got ready leaves it the last that actually ran. None for an agent never launched, or
    /// launched only before commands were recorded.
    ///
    /// The pinned-CLI suite asserts what a changed command does to the conversation: a command that only runs Claude
    /// Code resumes it, and one under which Claude Code keeps its sessions elsewhere exits before it's ready, saying
    /// "No conversation found with session ID: …" (`clear_conversation` is the way out that keeps the new command).
    pub fn changed_command(&self) -> Result<Option<String>, String> {
        Ok(self
            .db
            .launched_command()?
            .filter(|launched| launched != self.command()))
    }

    /// How to launch the CLI as a new agent of `profile` would be, for asking it about itself rather than running a
    /// session (`devora_agent::models`): that profile's settings and Claude Code command, the host's environment, in the
    /// profile's directory.
    pub fn probe_options(
        context: &LaunchContext,
        profile: &Path,
    ) -> Result<SessionOptions, String> {
        let profile_path = profile.to_str().ok_or("profile path is not UTF-8")?;
        let command = config::claude_command(&context.global_config, Some(profile_path));
        probe_options(context, profile, &command)
    }

    /// [`Space::probe_options`] through `command`, for asking what an agent of `profile` would be offered if it ran it.
    pub fn command_probe_options(
        context: &LaunchContext,
        profile: &Path,
        command: &str,
    ) -> Result<SessionOptions, String> {
        probe_options(context, profile, command)
    }

    /// [`Space::probe_options`] for this agent, which runs its own command, whatever its profile's is now.
    pub fn own_probe_options(&self, context: &LaunchContext) -> Result<SessionOptions, String> {
        probe_options(context, &self.profile, self.command())
    }

    /// Launches the agent's CLI in `run`, the app process's identity, which
    /// decides whether the agent is owed a restart notice.
    pub async fn start(
        self,
        context: &LaunchContext,
        log: Arc<Log>,
        run: &AppRun,
    ) -> Result<RunningSpace, devora_agent::session::LaunchFailure> {
        self.start_with_global_pause(context, log, Arc::new(|| false), run)
            .await
    }

    pub async fn start_with_global_pause(
        mut self,
        context: &LaunchContext,
        log: Arc<Log>,
        globally_paused: GlobalPauseCheck,
        run: &AppRun,
    ) -> Result<RunningSpace, devora_agent::session::LaunchFailure> {
        self.handoff = self.start_refreshed_session()?;
        let refreshed = self.refresh_for_launch(&context.global_config, &log);
        let refresher =
            refresh::Refresher::launched(&self, context.global_config.clone(), refreshed);
        let options = self.session_options(context)?;
        let profile_threshold = devora_config::agent::read(&context.global_config, &self.profile)?
            .compact_threshold
            .unwrap_or(compaction::DEFAULT_THRESHOLD);
        let compaction =
            compaction::Compaction::new(self.db.compact_threshold()?, profile_threshold);
        running::start(
            self,
            options,
            compaction,
            refresher,
            context,
            log,
            globally_paused,
            run,
        )
        .await
    }
}

/// The setting that turns `group` of Claude Code's built-in tools on or off for a profile's agents.
fn tool_switch(group: ToolGroup) -> &'static str {
    match group {
        ToolGroup::Worktrees => "agent.worktree-tools",
        ToolGroup::ScheduledPrompts => "agent.scheduled-prompts",
        ToolGroup::OtherSessions => "agent.other-sessions",
        ToolGroup::RemoteTriggers => "agent.remote-triggers",
        ToolGroup::Workflows => "agent.workflows",
        ToolGroup::ReviewFindings => "agent.review-findings",
        ToolGroup::PlanMode => "agent.plan-mode",
        ToolGroup::Monitor => "agent.monitor",
        ToolGroup::NotebookEditing => "agent.notebook-editing",
        ToolGroup::DesignSync => "agent.design-sync",
        ToolGroup::InlineWidgets => "agent.inline-widgets",
        ToolGroup::FewerPermissionPrompts => "agent.fewer-permission-prompts",
        ToolGroup::HelperMessages => "agent.helper-messages",
        ToolGroup::Tasks => "agent.task-tools",
    }
}

/// The groups of Claude Code's built-in tools `profile`'s settings turn on.
fn tool_groups(global_config: &Path, profile: &Path) -> Result<BTreeSet<ToolGroup>, String> {
    let on = config::bool_settings_in(
        global_config,
        profile.to_str().ok_or("profile path is not UTF-8")?,
        &ToolGroup::ALL.map(tool_switch),
    )?;
    Ok(ToolGroup::ALL
        .into_iter()
        .zip(on)
        .filter_map(|(group, on)| on.then_some(group))
        .collect())
}

fn probe_options(
    context: &LaunchContext,
    profile: &Path,
    command: &str,
) -> Result<SessionOptions, String> {
    let launch = config::claude_launch(
        &context.global_config,
        Some(profile.to_str().ok_or("profile path is not UTF-8")?),
    )?;
    Ok(SessionOptions {
        program: claude_program(command, profile, context)?,
        working_directory: profile.to_path_buf(),
        instructions: Instructions::Append(String::new()),
        model: String::new(),
        effort: None,
        permission_mode: String::new(),
        plugins: vec![],
        settings: launch_settings(context, &launch)?,
        environment: context.environment.clone(),
        resume: None,
        tools: vec![],
        // A probe runs no tool.
        tool_groups: BTreeSet::new(),
    })
}

/// The file `command` runs for an agent of `profile` (`devora_agent::program`), looked up in the launch's environment;
/// or what to tell the user when there's none. In a test run that names a fake Claude CLI, the fake stands for `claude`
/// itself, so that a test can still set another command.
pub fn claude_program(
    command: &str,
    profile: &Path,
    context: &LaunchContext,
) -> Result<PathBuf, String> {
    let variable = |name: &str| context.environment.get(name).map(String::as_str);
    if command == config::DEFAULT_CLAUDE_COMMAND && variable("DEVORA_TEST_MODE") == Some("1") {
        if let Some(fake) = variable("DEVORA_TEST_CLAUDE_PROGRAM") {
            return Ok(PathBuf::from(fake));
        }
    }
    devora_agent::program::resolve(command, variable("PATH"), variable("HOME")).ok_or_else(|| {
        format!(
            "The Claude Code command {} {}.",
            described(command, profile),
            if command.contains('/') {
                "isn't a file you can run"
            } else {
                "isn't on your login shell's PATH"
            }
        )
    })
}

/// Checks that `command`, which `options` launch for an agent of `profile`, answers `--version` as a supported Claude
/// Code does; one that doesn't is named in what the user is told.
pub async fn check_command_version(
    options: &SessionOptions,
    command: &str,
    profile: &Path,
) -> Result<(), String> {
    use devora_agent::session::VersionFailure;
    match devora_agent::session::check_version(options).await {
        Ok(()) => Ok(()),
        Err(VersionFailure::NoAnswer(what)) => Err(format!(
            "The Claude Code command {} didn't answer --version as Claude Code does ({what}).",
            described(command, profile)
        )),
        Err(VersionFailure::Unsupported(why)) => Err(why),
    }
}

/// A Claude Code command as an error names it: the command and the profile whose agent runs it.
fn described(command: &str, profile: &Path) -> String {
    let profile = profile
        .to_str()
        .and_then(config::profile_name)
        .unwrap_or_else(|| profile.display().to_string());
    format!("“{command}” for profile {profile}")
}

/// The environment variable that switches Claude Code's auto-memory off.
const AUTO_MEMORY_OFF: &str = "CLAUDE_CODE_DISABLE_AUTO_MEMORY";

/// The host's launch settings, with the profile's model tiers in their `env` unless the host set them already, and
/// Claude Code's auto-memory off (ADR-012): an agent's one memory is its space's `memory/`. The switch is the
/// environment variable, which wins even over a user's `autoMemoryEnabled: true`; a folder auto-memory wrote before is
/// left where it is, unread.
fn launch_settings(
    context: &LaunchContext,
    launch: &config::ClaudeLaunchSettings,
) -> Result<Value, String> {
    let mut behavior = context.settings.clone();
    let env = behavior
        .as_object_mut()
        .ok_or("settings must be a JSON object")?
        .entry("env")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .ok_or("settings.env must be a JSON object")?;
    for (key, value) in &launch.model_tiers {
        env.entry(*key).or_insert(Value::String(value.clone()));
    }
    env.insert(AUTO_MEMORY_OFF.into(), Value::String("1".into()));
    Ok(behavior)
}

/// Adds Devora's SessionStart hook, which loads the memory core (`memory_core`), to an agent's session settings (not
/// to a probe's, which has no agent to answer it), beside any hooks the host's settings have; Claude Code runs the
/// user's own settings files' hooks as well.
fn with_memory_core_hook(settings: &mut Value) -> Result<(), String> {
    settings
        .as_object_mut()
        .ok_or("settings must be a JSON object")?
        .entry("hooks")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .ok_or("settings.hooks must be a JSON object")?
        .entry("SessionStart")
        .or_insert_with(|| serde_json::json!([]))
        .as_array_mut()
        .ok_or("settings.hooks.SessionStart must be a JSON array")?
        .push(serde_json::json!({
            "hooks": [{"type": "command", "command": memory_core::HOOK}]
        }));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::waiting_out;
    use std::time::Duration;

    // A holder that only writes to a space keeps its lock for a moment: an open that meets it waits it out, where one
    // that meets a holder who stays (a running agent) gives up after the wait. No clock decides the first case here:
    // the wait is far longer than the test.
    #[test]
    fn an_open_waits_out_a_holder_who_leaves_and_gives_up_on_one_who_stays() {
        let mut tries = 0;
        let opened = waiting_out(Duration::from_secs(3600), || {
            tries += 1;
            Ok(if tries < 3 {
                Err("in use".to_owned())
            } else {
                Ok("opened")
            })
        });
        assert_eq!((opened, tries), (Ok("opened"), 3));

        let mut tries = 0;
        let refused: Result<(), String> = waiting_out(Duration::ZERO, || {
            tries += 1;
            Ok(Err("in use".to_owned()))
        });
        assert_eq!((refused, tries), (Err("in use".to_owned()), 1));

        let mut tries = 0;
        let failed: Result<(), String> = waiting_out(Duration::from_secs(3600), || {
            tries += 1;
            Err("no such space".to_owned())
        });
        assert_eq!(
            (failed, tries),
            (Err("no such space".to_owned()), 1),
            "not a holder's refusal"
        );
    }
}
