//! The UniFFI side of the facade (ADR-010): the `DevoraCore` object a host app binds, over `devora-core`.
//!
//! Every export returns `Result`, since a panic in an infallible export is an uncatchable crash on the Swift side.
//! The records here are the FFI shapes of the core's data; the crates behind `devora-core` stay UniFFI-free.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use devora_core::{config, state, workspace};

/// A subscription Swift pulls in batches: a UniFFI object over a core `Subscription` of `$item`s, with `next_batch` and
/// `close`. UniFFI can't export a generic type, so each element type gets its own; the doc comments are the macro's
/// arguments, since the generated Swift carries them.
macro_rules! subscription {
    (
        $(#[$doc:meta])*
        $name:ident($inner:ty) -> $item:ty;
        next_batch: $(#[$next:meta])*;
        close: $(#[$close:meta])*;
    ) => {
        $(#[$doc])*
        #[derive(uniffi::Object)]
        pub struct $name {
            inner: $inner,
        }

        #[uniffi::export]
        impl $name {
            $(#[$next])*
            pub async fn next_batch(&self, max: u32) -> Result<Vec<$item>, CoreError> {
                Ok(self.inner.next_batch(max).await)
            }

            $(#[$close])*
            pub fn close(&self) -> Result<(), CoreError> {
                self.inner.close();
                Ok(())
            }
        }
    };
}

mod agent_settings;
mod agents;
mod app_state;
mod artifact_watch;
mod asana_credentials;
mod claude_settings;
mod creation;
mod files;
mod format;
mod health;
mod inbox;
mod knowledge_bases;
mod log;
mod model_entries;
mod profiles;
mod prompt_editor;
mod prompt_sections;
mod prompt_templates;
mod repo_updater;
mod repos;
mod sapphire_data;
mod settings;
mod terminal;
#[cfg(test)]
mod test_support;
mod usage;
mod user_inbox;
mod user_subscriptions;

pub use log::{AppLog, ErrorSubscription};

/// Core-owned layout bounds, shared by command validation and the native row projection.
#[derive(uniffi::Record)]
pub struct PreviewLayoutRules {
    pub minimum_preview_width: u32,
    pub minimum_terminal_width: u32,
    pub maximum_preview_width: u32,
}

uniffi::setup_scaffolding!();

#[derive(Debug, PartialEq, uniffi::Error)]
pub enum CoreError {
    Failed {
        message: String,
    },
    /// Another process holds the app state at `path`, so this one must not write it too.
    StateInUse {
        path: String,
        message: String,
    },
    /// A running app of the old name holds the data at `path`, so it can't move yet (`move_sapphire_data`).
    SapphireRunning {
        path: String,
    },
    /// The data at `old` can't move to `new`, which exists without an app state: the user decides (`move_sapphire_data`).
    SapphireDataInTheWay {
        old: String,
        new: String,
    },
    /// Moving the data at `old` to `new` failed, leaving it at `old` (`move_sapphire_data`).
    SapphireDataNotMoved {
        old: String,
        new: String,
        message: String,
    },
    /// The app state at `path` couldn't be opened (corrupt, from a newer build, unreadable); `set_aside_state` makes way for a fresh one.
    StateUnreadable {
        path: String,
        message: String,
    },
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CoreError::Failed { message }
            | CoreError::StateInUse { message, .. }
            | CoreError::StateUnreadable { message, .. } => f.write_str(message),
            CoreError::SapphireRunning { path } => {
                write!(f, "Devora Sapphire is running and holds its data at {path}")
            }
            CoreError::SapphireDataInTheWay { old, new } => {
                write!(
                    f,
                    "the data at {old} can't move to {new}, which already exists"
                )
            }
            CoreError::SapphireDataNotMoved { old, new, message } => {
                write!(f, "couldn't move the data at {old} to {new}: {message}")
            }
        }
    }
}

impl std::error::Error for CoreError {}

impl From<String> for CoreError {
    fn from(message: String) -> Self {
        CoreError::Failed { message }
    }
}

#[derive(Debug, PartialEq, uniffi::Record)]
pub struct Profile {
    pub name: String,
    pub path: String,
    pub repo_count: u32,
}

impl From<workspace::ProfileInfo> for Profile {
    fn from(info: workspace::ProfileInfo) -> Self {
        Profile {
            name: info.name,
            path: info.path,
            repo_count: u32::try_from(info.repo_count).unwrap_or(u32::MAX),
        }
    }
}

#[derive(Debug, PartialEq, uniffi::Record)]
pub struct Workspace {
    /// The workspace's directory name (`ws-N`).
    pub id: String,
    pub path: String,
    /// The root of the profile the workspace belongs to: open its session with this profile, not the selected one.
    pub profile_path: String,
    /// The task title; empty for an inactive workspace.
    pub title: String,
    pub repos: Vec<String>,
    pub active: bool,
}

impl From<workspace::WorkspaceInfo> for Workspace {
    fn from(info: workspace::WorkspaceInfo) -> Self {
        Workspace {
            id: info.id,
            path: info.path,
            profile_path: info.profile_path,
            title: info.task_title,
            repos: info.repos,
            active: info.active,
        }
    }
}

#[derive(Debug, PartialEq, uniffi::Record)]
pub struct RepoStatus {
    pub name: String,
    /// The branch, or the short commit hash when the HEAD is detached.
    pub branch: String,
    pub is_detached: bool,
    pub modified: u32,
    pub untracked: u32,
}

impl From<workspace::RepoStatus> for RepoStatus {
    fn from(status: workspace::RepoStatus) -> Self {
        RepoStatus {
            name: status.name,
            branch: status.branch,
            is_detached: status.is_detached,
            modified: u32::try_from(status.modified).unwrap_or(u32::MAX),
            untracked: u32::try_from(status.untracked).unwrap_or(u32::MAX),
        }
    }
}

/// A workspace's repos as git sees them; a workspace whose status couldn't be read is invalid, which doesn't fail the call.
#[derive(Debug, PartialEq, uniffi::Record)]
pub struct WorkspaceStatus {
    /// Sorted by name; empty when `error` is set.
    pub repos: Vec<RepoStatus>,
    pub error: Option<String>,
}

#[derive(uniffi::Object)]
pub struct DevoraCore {
    config_path: PathBuf,
    /// The app state (ADR-008).
    state: Arc<state::Store>,
    agents: devora_core::agents::Agents,
    updater: std::sync::Mutex<Option<devora_core::repo_updater::RepoUpdater>>,
    /// The artifact watch, once the app started it (`artifact_watch.rs`), and where its store is.
    artifact_watch: std::sync::Mutex<Option<Arc<devora_core::artifact_watch::ArtifactWatch>>>,
    artifact_watch_store: Option<PathBuf>,
    ipc: std::sync::OnceLock<devora_core::ipc::IpcServer>,
    log: Arc<AppLog>,
    creations: creation::Creations,
    credentials: Arc<dyn devora_core::credentials::TokenStore>,
    /// Where pasted GitHub secrets go (`store_github_secret`) and identities' keychain items are read from when
    /// checked: memory in this crate's tests, which must never touch the login keychain.
    keychain: Arc<dyn devora_core::credentials::Keychain>,
    /// The user's inbox, beside the app state (`user_inbox.rs`).
    user_inbox: user_inbox::Opened,
    /// The user's own subscriptions, which report into the inbox, so there are none without it (`user_subscriptions.rs`).
    user_subscriptions: Option<devora_core::user_subscriptions::UserSubscriptions>,
}

impl DevoraCore {
    fn with_credentials(
        config_path: Option<String>,
        state_path: Option<String>,
        log: Arc<AppLog>,
        credentials: Arc<dyn devora_core::credentials::TokenStore>,
    ) -> Result<Arc<Self>, CoreError> {
        let config_path = match config_path {
            Some(path) => PathBuf::from(path),
            None => config::global_config_path()?,
        };
        let state = match &state_path {
            Some(path) => app_state::open(path.clone())?,
            None => state::Store::new(),
        };
        // After the state, so that a second process, which the state refuses, never opens the inbox.
        let user_inbox = user_inbox::open(state_path.as_deref(), &log);
        let user_subscriptions =
            user_subscriptions::start_user_subscriptions(&user_inbox, state_path.is_none(), &log);
        if let Err(error) = creation::recover_pending(&state, &log) {
            log.report(&format!("couldn't recover interrupted creations: {error}"));
        }
        let state = Arc::new(state);
        let agents = devora_core::agents::Agents::new(state.clone(), log.shared())?;
        let core = Arc::new(DevoraCore {
            config_path,
            state,
            agents,
            updater: Default::default(),
            artifact_watch: Default::default(),
            artifact_watch_store: artifact_watch::store_path(state_path.as_deref()),
            ipc: Default::default(),
            log,
            creations: Default::default(),
            credentials,
            keychain: if cfg!(test) {
                Arc::new(devora_core::credentials::MemoryKeychain::default())
            } else {
                devora_core::credentials::keychain()
            },
            user_inbox,
            user_subscriptions,
        });
        let weak = Arc::downgrade(&core);
        let agents_core = Arc::downgrade(&core);
        let memory_core = Arc::downgrade(&core);
        let error_log = Arc::clone(&core.log);
        let server = devora_core::ipc::start(devora_core::ipc::IpcHandlers {
            on_preview_open: Box::new(move |request| {
                let core = weak.upgrade().ok_or("the core has closed")?;
                let terminal = u64::from(request.pty_id);
                let command = if request.stack {
                    state::Command::StackPreview {
                        terminal,
                        path: request.path,
                    }
                } else {
                    state::Command::OpenPreview {
                        terminal,
                        path: request.path,
                    }
                };
                match core.state.dispatch(command) {
                    Ok(_) => Ok(()),
                    Err(state::StateError::UnknownTerminal { terminal }) => {
                        core.log
                            .warn(&format!("preview ignored: unknown terminal {terminal}"));
                        Ok(())
                    }
                    Err(error) => Err(error.to_string()),
                }
            }),
            on_agent_github: Box::new(move |request| {
                let core = agents_core.upgrade();
                Box::pin(async move {
                    let core = core.ok_or("the core has closed")?;
                    core.agents.agent_github(request).await
                })
            }),
            on_agent_memory_core: Box::new(move |request| {
                let core = memory_core.upgrade();
                Box::pin(async move {
                    let core = core.ok_or("the core has closed")?;
                    core.agents.agent_memory_core(request).await
                })
            }),
            on_error: Box::new(move |error| error_log.report(error)),
        })
        .map_err(|error| CoreError::from(format!("could not start IPC server: {error}")))?;
        core.agents.set_ipc_port(server.port());
        core.ipc
            .set(server)
            .map_err(|_| CoreError::from("IPC already started".to_string()))?;
        Ok(core)
    }
}

#[uniffi::export]
impl DevoraCore {
    /// `config_path` overrides the global config file; without it, `DEVORA_CONFIG_PATH` or `~/.config/devora/config.json` is used.
    ///
    /// `state_path` is the app state's database (`app_state_path`), which this process then holds alone; without it, the state lives in memory.
    ///
    /// `log` is where the core reports the problems that don't fail a call.
    #[uniffi::constructor]
    pub fn new(
        config_path: Option<String>,
        state_path: Option<String>,
        log: Arc<AppLog>,
    ) -> Result<Arc<Self>, CoreError> {
        Self::with_credentials(
            config_path,
            state_path,
            log,
            devora_core::credentials::token_store(),
        )
    }

    pub fn preview_layout_rules(&self) -> Result<PreviewLayoutRules, CoreError> {
        Ok(PreviewLayoutRules {
            minimum_preview_width: state::MIN_PREVIEW_WIDTH,
            minimum_terminal_width: state::MIN_TERMINAL_WIDTH,
            maximum_preview_width: state::MAX_PREVIEW_WIDTH,
        })
    }

    /// Re-read a preview file on open, refresh or restore; errors stay with its pane.
    pub fn read_preview(&self, path: String) -> Result<String, CoreError> {
        std::fs::read_to_string(&path)
            .map_err(|error| format!("could not read {path}: {error}").into())
    }

    pub fn list_profiles(&self) -> Result<Vec<Profile>, CoreError> {
        let profiles = workspace::list_profiles_in(&self.config_path)?;
        Ok(profiles.into_iter().map(Profile::from).collect())
    }

    /// Problems that don't stop the listing, such as a corrupt `task.json`, are reported to the log, as errors.
    pub fn list_workspaces(&self, profile_path: String) -> Result<Vec<Workspace>, CoreError> {
        let mut warnings = Vec::new();
        let workspaces = workspace::list_workspaces(&profile_path, &mut warnings);
        for warning in &warnings {
            self.log.report(warning);
        }
        Ok(workspaces?.into_iter().map(Workspace::from).collect())
    }

    /// Runs `git status` in each of the workspace's repos, at most five at once.
    /// It takes one workspace, so that a UI can show each workspace's status as it arrives.
    pub fn workspace_status(
        &self,
        workspace_path: String,
        repo_names: Vec<String>,
    ) -> Result<WorkspaceStatus, CoreError> {
        let mut warnings = Vec::new();
        let status = workspace::get_workspace_status(&workspace_path, repo_names, &mut warnings);
        for warning in &warnings {
            self.log.report(warning);
        }
        Ok(WorkspaceStatus {
            repos: status.statuses.into_iter().map(RepoStatus::from).collect(),
            error: status.error,
        })
    }

    /// Ends the workspace's task, keeping its worktrees: in each repo, discards the uncommitted changes and detaches the HEAD, then deletes `task.json`.
    pub fn remove_task(&self, workspace_path: String) -> Result<(), CoreError> {
        Ok(workspace::remove_task(&workspace_path)?)
    }

    /// Validates a workspace before prompting for its replacement task title.
    pub fn prepare_repurpose_task(&self, workspace_path: String) -> Result<String, CoreError> {
        Ok(workspace::prepare_repurpose_task(&workspace_path)?.current_title)
    }

    /// Revalidates the workspace and replaces its task identity.
    pub fn repurpose_task(
        &self,
        workspace_path: String,
        new_title: String,
    ) -> Result<(), CoreError> {
        Ok(workspace::repurpose_task(&workspace_path, &new_title)?)
    }

    /// Removes each repo's worktree (`git worktree remove --force`, in parallel), then the workspace's directory.
    pub fn delete_workspace(&self, workspace_path: String) -> Result<(), CoreError> {
        Ok(workspace::delete_workspace(&workspace_path)?)
    }

    /// Locate the User Guide in the app resources or the development checkout.
    pub fn user_guide_path(&self, resource_dir: Option<String>) -> Result<String, CoreError> {
        Ok(
            devora_core::bundle::user_guide_path(resource_dir.as_deref().map(Path::new))?
                .to_string_lossy()
                .into_owned(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_lite::future::block_on;
    use std::fs;

    fn write_profile(root: &Path, name: &str) -> PathBuf {
        let profile = root.join(name);
        fs::create_dir_all(profile.join("workspaces")).unwrap();
        fs::create_dir_all(profile.join("repos")).unwrap();
        fs::write(
            profile.join("config.json"),
            format!(r#"{{"name": "{name}"}}"#),
        )
        .unwrap();
        profile
    }

    fn write_workspace(profile: &Path, id: &str, task_json: Option<&str>, repos: &[&str]) {
        let ws = profile.join("workspaces").join(id);
        fs::create_dir_all(&ws).unwrap();
        fs::write(ws.join("initialized"), "").unwrap();
        if let Some(task) = task_json {
            fs::write(ws.join("task.json"), task).unwrap();
        }
        for repo in repos {
            fs::create_dir(ws.join(repo)).unwrap();
        }
    }

    fn core_with_config(root: &Path, contents: &str) -> Arc<DevoraCore> {
        let config_path = root.join("config.json");
        fs::write(&config_path, contents).unwrap();
        DevoraCore::new(
            Some(config_path.to_string_lossy().into_owned()),
            None,
            crate::log::test_log(),
        )
        .unwrap()
    }

    #[test]
    fn lists_the_registered_profiles_from_the_overridden_config() {
        let tmp = tempfile::tempdir().unwrap();
        let alpha = write_profile(tmp.path(), "alpha");
        let unregistered_dir = tmp.path().join("not-a-profile");
        fs::create_dir(&unregistered_dir).unwrap();
        let core = core_with_config(
            tmp.path(),
            &format!(r#"{{"profiles": [{:?}, {:?}]}}"#, alpha, unregistered_dir),
        );

        let profiles = core.list_profiles().unwrap();

        assert_eq!(
            profiles,
            vec![Profile {
                name: "alpha".to_string(),
                path: alpha.to_string_lossy().into_owned(),
                repo_count: 0,
            }]
        );
    }

    #[test]
    fn a_malformed_config_is_an_error_not_an_empty_list() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core_with_config(tmp.path(), "{not json");

        let message = core.list_profiles().unwrap_err().to_string();

        assert!(message.contains("failed to parse"), "{message}");
    }

    #[test]
    fn lists_workspaces_with_title_and_activity_reporting_a_corrupt_task() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = write_profile(tmp.path(), "alpha");
        write_workspace(
            &profile,
            "ws-1",
            Some(r#"{"title": "Fix the build"}"#),
            &["repo-a"],
        );
        write_workspace(&profile, "ws-2", None, &[]);
        write_workspace(&profile, "ws-3", Some("{corrupt"), &[]);
        let log = log::test_log();
        let core =
            DevoraCore::new(Some("/nonexistent/config.json".into()), None, log.clone()).unwrap();

        let workspaces = core
            .list_workspaces(profile.to_string_lossy().into_owned())
            .unwrap();

        let summary: Vec<_> = workspaces
            .iter()
            .map(|w| (w.id.as_str(), w.title.as_str(), w.active, w.repos.clone()))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("ws-1", "Fix the build", true, vec!["repo-a".to_string()]),
                ("ws-2", "", false, vec![]),
                ("ws-3", "", true, vec![]),
            ]
        );
        let reported = block_on(log.errors().unwrap().next_batch(10)).unwrap();
        assert_eq!(reported.len(), 1, "{reported:?}");
        assert!(reported[0].contains("failed to parse"), "{reported:?}");
    }

    fn git(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(dir)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    #[test]
    fn reads_each_repos_branch_and_changes_sorted_by_name() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ws-1");
        for repo in ["beta", "alpha"] {
            let dir = ws.join(repo);
            fs::create_dir_all(&dir).unwrap();
            git(&dir, &["init", "-q", "-b", "main"]);
            git(&dir, &["commit", "-q", "--allow-empty", "-m", "init"]);
        }
        git(&ws.join("beta"), &["checkout", "-q", "--detach"]);
        fs::write(ws.join("alpha").join("new.txt"), "").unwrap();
        let core = core_with_config(tmp.path(), "{}");

        let status = core
            .workspace_status(
                ws.to_string_lossy().into_owned(),
                vec!["beta".into(), "alpha".into()],
            )
            .unwrap();

        assert_eq!(status.error, None);
        let summary: Vec<_> = status
            .repos
            .iter()
            .map(|r| (r.name.as_str(), r.is_detached, r.modified, r.untracked))
            .collect();
        assert_eq!(summary, vec![("alpha", false, 0, 1), ("beta", true, 0, 0)]);
        assert_eq!(status.repos[0].branch, "main");
        assert!(!status.repos[1].branch.is_empty());
    }

    #[test]
    fn a_repo_that_is_gone_makes_the_workspace_invalid_rather_than_failing_the_call() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ws-1");
        fs::create_dir_all(&ws).unwrap();
        let core = core_with_config(tmp.path(), "{}");

        let status = core
            .workspace_status(ws.to_string_lossy().into_owned(), vec!["gone".into()])
            .unwrap();

        assert_eq!(status.repos, vec![]);
        assert!(status.error.is_some_and(|e| e.contains("gone")));
    }

    fn git_output(dir: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    /// A profile with a source repo and an active workspace `ws-1` whose `repo` is a detached worktree of it.
    fn workspace_with_a_worktree(root: &Path) -> (PathBuf, PathBuf) {
        let profile = write_profile(root, "alpha");
        let source = profile.join("repos").join("repo");
        fs::create_dir_all(&source).unwrap();
        git(&source, &["init", "-q", "-b", "main"]);
        fs::write(source.join("tracked.txt"), "original").unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "-q", "-m", "init"]);
        let ws = profile.join("workspaces").join("ws-1");
        fs::create_dir_all(&ws).unwrap();
        fs::write(ws.join("task.json"), r#"{"title": "Task"}"#).unwrap();
        let worktree = ws.join("repo");
        git(
            &source,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                worktree.to_str().unwrap(),
            ],
        );
        (source, ws)
    }

    #[test]
    fn removing_a_task_discards_the_changes_and_detaches_but_keeps_the_worktree() {
        let tmp = tempfile::tempdir().unwrap();
        let (source, ws) = workspace_with_a_worktree(tmp.path());
        let repo = ws.join("repo");
        git(&repo, &["checkout", "-q", "-b", "feature"]);
        fs::write(repo.join("tracked.txt"), "changed").unwrap();
        fs::write(repo.join("untracked.txt"), "").unwrap();
        let core = core_with_config(tmp.path(), "{}");

        core.remove_task(ws.to_string_lossy().into_owned()).unwrap();

        assert!(!ws.join("task.json").exists());
        assert_eq!(git_output(&repo, &["status", "--porcelain"]), "");
        assert_eq!(
            git_output(&repo, &["rev-parse", "--abbrev-ref", "HEAD"]).trim(),
            "HEAD"
        );
        assert!(git_output(&source, &["worktree", "list"]).contains("ws-1/repo"));
    }

    #[test]
    fn deleting_a_workspace_removes_its_worktrees_and_its_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let (source, ws) = workspace_with_a_worktree(tmp.path());
        fs::remove_file(ws.join("task.json")).unwrap();
        fs::write(ws.join("repo").join("untracked.txt"), "").unwrap();
        let core = core_with_config(tmp.path(), "{}");

        core.delete_workspace(ws.to_string_lossy().into_owned())
            .unwrap();

        assert!(!ws.exists());
        assert!(!git_output(&source, &["worktree", "list"]).contains("ws-1"));
        assert!(source.exists());
    }

    #[test]
    fn a_workspace_a_task_claimed_meanwhile_is_not_deleted() {
        let tmp = tempfile::tempdir().unwrap();
        let (source, ws) = workspace_with_a_worktree(tmp.path());
        fs::write(ws.join("initialized"), "").unwrap();
        let core = core_with_config(tmp.path(), "{}");

        let error = core
            .delete_workspace(ws.to_string_lossy().into_owned())
            .unwrap_err();

        assert!(error.to_string().contains("has a task now"), "{error}");
        assert!(ws.join("repo").join("tracked.txt").exists());
        assert!(git_output(&source, &["worktree", "list"]).contains("ws-1"));
    }

    /// A deletion cut short (here a worktree git can't remove) leaves the workspace listed, so it can be deleted again.
    #[test]
    fn a_deletion_cut_short_leaves_a_workspace_that_can_be_deleted_again() {
        let tmp = tempfile::tempdir().unwrap();
        let (_, ws) = workspace_with_a_worktree(tmp.path());
        fs::remove_file(ws.join("task.json")).unwrap();
        fs::write(ws.join("initialized"), "").unwrap();
        let profile = ws
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let core = core_with_config(tmp.path(), "{}");
        fs::write(ws.join("repo").join(".git"), "gitdir: /nonexistent\n").unwrap();

        assert!(core
            .delete_workspace(ws.to_string_lossy().into_owned())
            .is_err());
        assert_eq!(core.list_workspaces(profile.clone()).unwrap().len(), 1);

        fs::remove_dir_all(ws.join("repo")).unwrap();
        core.delete_workspace(ws.to_string_lossy().into_owned())
            .unwrap();
        assert!(!ws.exists());
        assert!(core.list_workspaces(profile).unwrap().is_empty());
    }

    #[test]
    fn repurpose_revalidates_before_replacing_the_task() {
        let tmp = tempfile::tempdir().unwrap();
        let (_, ws) = workspace_with_a_worktree(tmp.path());
        let path = ws.to_string_lossy().into_owned();
        let core = core_with_config(tmp.path(), "{}");

        assert_eq!(core.prepare_repurpose_task(path.clone()).unwrap(), "Task");
        fs::write(ws.join("repo").join("untracked.txt"), "").unwrap();
        assert!(core.repurpose_task(path.clone(), "Next".into()).is_err());
        fs::remove_file(ws.join("repo").join("untracked.txt")).unwrap();
        core.repurpose_task(path.clone(), "Next".into()).unwrap();
        assert_eq!(core.prepare_repurpose_task(path).unwrap(), "Next");
    }

    #[test]
    fn user_guide_path_prefers_the_bundled_guide() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core_with_config(tmp.path(), "{}");
        let guide = tmp.path().join("USER_GUIDE.md");
        fs::write(&guide, "# Bundled guide").unwrap();
        assert_eq!(
            core.user_guide_path(Some(tmp.path().to_string_lossy().into_owned()))
                .unwrap(),
            guide.to_string_lossy()
        );
    }
}
