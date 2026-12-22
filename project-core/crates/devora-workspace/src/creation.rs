//! Non-blocking, cancellable, progress-streaming task creation.
//!
//! A UI starts an [`Operation`](crate::operation::Operation) in its [`Operations`](crate::operation::Operations) and runs [`create`], [`add_repo`] or [`clone_repo`] on a worker thread with its handle.
//! Creation reuses an inactive workspace when one matches (refreshing it to the latest default branch and re-running the prepare-command), or builds a fresh one otherwise.
//! Every phase is reported through an [`EventSink`] (high-level steps plus streamed subprocess output), and the work can be cancelled mid-flight, even during a long prepare-command, through the handle.
//! Each ends by [`operation::run`]'s rule, and returns its [`Ending`]; sending the terminal event from it ([`CreationEvent::ending`]) is left to the caller, which also reports warnings and errors its own way.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use devora_platform::child::{ChildRun, How, ProcessGroup, Stream};

use serde::Serialize;

use devora_config::config;

use crate::operation::{self, Ending, OnFailure};
use crate::workspace::{self, CreatedWorkspace};

/// Where progress events go; cloned into the threads that stream subprocess output.
pub type EventSink = Arc<dyn Fn(CreationEvent) + Send + Sync>;

/// A progress event streamed to the frontend over the creation channel.
#[derive(Debug, PartialEq, Serialize, Clone)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum CreationEvent {
    /// A new high-level phase has started (shown as a step in the progress overlay).
    Step { label: String },
    /// A line of subprocess output (shown in the expandable live log).
    Log { line: String },
    /// Creation finished successfully; carries the created/reused workspace.
    Done { workspace: CreatedWorkspace },
    /// Creation failed; `message` is also surfaced as an error banner.
    Failed { message: String },
    /// Creation was cancelled by the user; the partial work has been cleaned up.
    Cancelled,
}

impl CreationEvent {
    /// The last event of an operation that ended so.
    pub fn ending(ending: Ending<CreatedWorkspace>) -> Self {
        match ending {
            Ending::Done(workspace) => CreationEvent::Done { workspace },
            Ending::Cancelled => CreationEvent::Cancelled,
            Ending::Failed(message) => CreationEvent::Failed { message },
        }
    }
}

/// Shared cancellation state for one in-flight creation.
/// Cheap to clone (just `Arc`s): the manager, the worker thread, and the wait loop all hold the same flag and current-child slot.
#[derive(Clone)]
pub struct CreationHandle {
    cancel: Arc<AtomicBool>,
    current_child: Arc<Mutex<Option<ProcessGroup>>>,
}

impl Default for CreationHandle {
    fn default() -> Self {
        Self::new()
    }
}

impl CreationHandle {
    pub fn new() -> Self {
        Self {
            cancel: Arc::new(AtomicBool::new(false)),
            current_child: Arc::new(Mutex::new(None)),
        }
    }

    /// Request cancellation: set the flag and kill the currently-running subprocess (if any) so a long `git fetch` / prepare-command is interrupted promptly rather than after it finishes.
    pub fn request_cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        if let Ok(slot) = self.current_child.lock() {
            if let Some(group) = slot.as_ref() {
                group.kill();
            }
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}

mod recovery;
pub use recovery::{recover, RecoveryDescriptor};

enum Mode {
    Fresh,
    Reuse,
}

/// One repo to materialise as a worktree, with its checkout target resolved up front so the worktree is created/checked-out exactly once (and the prepare-command runs on the intended commit).
struct RepoSpec {
    /// The registered repo the worktree is created from.
    source: String,
    /// The worktree directory name (the repo basename).
    name: String,
    /// The ref to check out: a pinned commit SHA (duplication) or `origin/<default>` (latest).
    target_ref: String,
    /// Whether to `git fetch origin` before checking out. True only for the latest case — a pinned SHA is already present in the shared object store.
    fetch_first: bool,
}

pub fn create(
    handle: &CreationHandle,
    profile_path: &str,
    repo_paths: &[String],
    task_name: &str,
    source_workspace_path: Option<&str>,
    on_event: &EventSink,
    warnings: &mut Vec<String>,
) -> Ending<CreatedWorkspace> {
    create_with_claim(
        handle,
        profile_path,
        repo_paths,
        task_name,
        source_workspace_path,
        on_event,
        warnings,
        &|_| Ok(()),
    )
}

/// Records recovery intent while selection is locked and before claiming the workspace.
#[allow(clippy::too_many_arguments)]
pub fn create_with_claim(
    handle: &CreationHandle,
    profile_path: &str,
    repo_paths: &[String],
    task_name: &str,
    source_workspace_path: Option<&str>,
    on_event: &EventSink,
    warnings: &mut Vec<String>,
    on_claim: &dyn Fn(&RecoveryDescriptor) -> Result<(), String>,
) -> Ending<CreatedWorkspace> {
    let claimed = (|| {
        let workspaces_dir = Path::new(profile_path).join("workspaces");
        fs::create_dir_all(&workspaces_dir)
            .map_err(|e| format!("failed to create workspaces dir: {e}"))?;

        let repos = resolve_repos(repo_paths, source_workspace_path)?;

        on_event(CreationEvent::Step {
            label: "Resolving workspace".to_string(),
        });

        let (ws_path, ws_name, mode) =
            select_workspace(&workspaces_dir, &repos, task_name, on_claim)?;
        Ok((repos, ws_path, ws_name, mode))
    })();
    let (repos, ws_path, ws_name, mode) = match claimed {
        Ok(claimed) => claimed,
        Err(message) => return Ending::Failed(message),
    };

    operation::run(
        handle,
        || {
            run_body(
                handle,
                profile_path,
                &repos,
                &ws_path,
                &mode,
                on_event,
                warnings,
            )
        },
        || cleanup_aborted(&ws_path, &repos, &mode),
        OnFailure::RollBack,
    )
    .and_then(|()| {
        if matches!(mode, Mode::Fresh) {
            finalize_fresh(&ws_path, task_name)?;
        }
        if matches!(mode, Mode::Reuse) {
            workspace::write_task_json(&ws_path, task_name)?;
        }
        // Duplication overwrites the new workspace's CLAUDE.md with the source's (for both fresh and reused workspaces), so it carries the source's workspace-level guidance.
        if let Some(src) = source_workspace_path {
            copy_source_claude_md(Path::new(src), &ws_path)?;
        }
        Ok(CreatedWorkspace {
            path: ws_path.to_string_lossy().into_owned(),
            name: ws_name,
        })
    })
}

fn resolve_repos(
    repo_paths: &[String],
    source_workspace_path: Option<&str>,
) -> Result<Vec<RepoSpec>, String> {
    let mut repos: Vec<RepoSpec> = Vec::new();
    for repo_path in repo_paths {
        let expanded = config::expand_tilde(repo_path)?;
        let name = Path::new(&expanded)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or_else(|| format!("invalid repo path: {expanded}"))?;
        let pinned = source_workspace_path
            .and_then(|src| resolve_pinned_commit(Path::new(src), &name, Path::new(&expanded)));
        let (target_ref, fetch_first) = match pinned {
            Some(sha) => (sha, false),
            None => (determine_default_branch(Path::new(&expanded)), true),
        };
        repos.push(RepoSpec {
            source: expanded,
            name,
            target_ref,
            fetch_first,
        });
    }
    Ok(repos)
}

/// Materialize the selected repos in an already reserved directory, using the
/// same checkout, trust and prepare stages as workspace creation. The caller
/// owns directory reservation, finalization and rollback after failure/cancel.
pub fn create_worktrees(
    handle: &CreationHandle,
    profile_path: &str,
    directory: &Path,
    repo_paths: &[String],
    on_event: &EventSink,
    warnings: &mut Vec<String>,
) -> Result<(), String> {
    let repos = resolve_repos(repo_paths, None)?;
    run_body(
        handle,
        profile_path,
        &repos,
        directory,
        &Mode::Fresh,
        on_event,
        warnings,
    )?;
    if handle.is_cancelled() {
        return Err(operation::STOPPED.into());
    }
    Ok(())
}

/// The kind of directory receiving an added worktree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddRepoTargetKind {
    Workspace,
    AgentSpace,
}

/// Adds a worktree of `source_repo_path` to the workspace as `worktree_dir_name`, then runs the prepare-command and ensures the workspace's `CLAUDE.md`.
/// A cancel rolls the added worktree back, leaving the workspace as it was; a failure leaves it for inspection.
pub fn add_repo(
    handle: &CreationHandle,
    workspace_path: &str,
    source_repo_path: &str,
    worktree_dir_name: &str,
    on_event: &EventSink,
    warnings: &mut Vec<String>,
) -> Ending<CreatedWorkspace> {
    add_repo_with_kind(
        handle,
        workspace_path,
        source_repo_path,
        worktree_dir_name,
        AddRepoTargetKind::Workspace,
        on_event,
        warnings,
    )
}

/// The shared add-repo operation for workspaces and Agent Spaces. Agent Spaces
/// get their instructions from the system prompt, so adding a repo writes no CLAUDE.md.
pub fn add_repo_with_kind(
    handle: &CreationHandle,
    workspace_path: &str,
    source_repo_path: &str,
    worktree_dir_name: &str,
    kind: AddRepoTargetKind,
    on_event: &EventSink,
    warnings: &mut Vec<String>,
) -> Ending<CreatedWorkspace> {
    let ws_path = Path::new(workspace_path);
    let target = ws_path.join(worktree_dir_name);
    if let Err(message) = validate_worktree_name(worktree_dir_name) {
        return Ending::Failed(message);
    }
    if target.exists() {
        return Ending::Failed(format!(
            "Directory '{worktree_dir_name}' already exists. Use a different postfix."
        ));
    }

    // Past the check above, `target` is ours: rolling it back on a cancel can never touch a pre-existing directory.
    operation::run(
        handle,
        || {
            add_worktree(
                handle,
                ws_path,
                &target,
                source_repo_path,
                kind,
                on_event,
                warnings,
            )
        },
        || {
            let source = config::expand_tilde(source_repo_path).ok();
            recovery::remove_added_worktree(source.as_deref().map(Path::new), &target)
        },
        OnFailure::Keep,
    )
}

/// A worktree directory name must be one nonempty path component.
pub fn validate_worktree_name(worktree_dir_name: &str) -> Result<(), String> {
    // Guard against a name that would escape the workspace (e.g. a postfix of "../x").
    let mut components = Path::new(worktree_dir_name).components();
    let single_normal =
        matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none();
    if worktree_dir_name.is_empty() || !single_normal {
        return Err(format!("invalid worktree name: {worktree_dir_name}"));
    }

    Ok(())
}

fn add_worktree(
    handle: &CreationHandle,
    ws_path: &Path,
    target: &Path,
    source_repo_path: &str,
    kind: AddRepoTargetKind,
    on_event: &EventSink,
    warnings: &mut Vec<String>,
) -> Result<CreatedWorkspace, String> {
    let worktree_dir_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("invalid worktree name")?;
    let source = config::expand_tilde(source_repo_path)?;
    let default_branch = determine_default_branch(Path::new(&source));

    if !create_worktree_for_repo(
        Path::new(&source),
        worktree_dir_name,
        target,
        &default_branch,
        true,
        on_event,
        handle,
        warnings,
    )? {
        return Err(operation::STOPPED.into());
    }

    // The profile root is the grandparent of the workspace (`<profile-root>/workspaces/<ws>`), so the prepare-command resolves with the same profile → user precedence as the main creation path.
    let profile_path = ws_path
        .parent()
        .and_then(Path::parent)
        .map(|p| p.to_string_lossy().into_owned());
    run_prepare(
        handle,
        profile_path.as_deref(),
        &[RepoSpec {
            source,
            name: worktree_dir_name.to_string(),
            target_ref: default_branch,
            fetch_first: true,
        }],
        ws_path,
        on_event,
        warnings,
    )?;
    if handle.is_cancelled() {
        return Err(operation::STOPPED.into());
    }

    if kind == AddRepoTargetKind::Workspace {
        ensure_workspace_claude_md(ws_path)?;
    }

    let name = ws_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(CreatedWorkspace {
        path: ws_path.to_string_lossy().into_owned(),
        name,
    })
}

pub fn clone_repo(
    handle: &CreationHandle,
    profile_path: &str,
    url: &str,
    on_event: &EventSink,
) -> Ending<CreatedWorkspace> {
    let destination = (|| {
        let target = crate::repo_clone::parse_clone_target(url)?;
        let profile = config::expand_tilde(profile_path)?;
        let repos_dir = Path::new(&profile).join("repos");
        fs::create_dir_all(&repos_dir)
            .map_err(|e| format!("failed to create repos directory: {e}"))?;
        let dest = repos_dir.join(&target.dir_name);
        // Bail before creating anything so a pre-existing directory is never deleted by the rollback below.
        if dest.exists() {
            return Err(format!(
                "'{}' already exists at {}",
                target.dir_name,
                dest.display()
            ));
        }
        Ok((target, repos_dir, dest))
    })();
    let (target, repos_dir, dest) = match destination {
        Ok(destination) => destination,
        Err(message) => return Ending::Failed(message),
    };

    // Past this point `dest` is our own creation, so removing it on a cancel or a failure can never touch a pre-existing directory.
    operation::run(
        handle,
        || {
            clone_and_detach(
                &target.clone_url,
                &dest,
                &repos_dir,
                &target.dir_name,
                on_event,
                handle,
            )
        },
        || {
            let _ = fs::remove_dir_all(&dest);
            Ok(())
        },
        OnFailure::RollBack,
    )
    .and_then(|()| {
        Ok(CreatedWorkspace {
            path: dest.to_string_lossy().to_string(),
            name: target.dir_name,
        })
    })
}

/// Clone `clone_url` into `dest` (created under `repos_dir`), then detach HEAD at the cloned default-branch tip.
fn clone_and_detach(
    clone_url: &str,
    dest: &Path,
    repos_dir: &Path,
    dir_name: &str,
    on_event: &EventSink,
    handle: &CreationHandle,
) -> Result<(), String> {
    on_event(CreationEvent::Step {
        label: format!("Cloning {dir_name}"),
    });
    let dest_str = dest.to_string_lossy().to_string();
    if !git_step(
        &["clone", clone_url, &dest_str],
        repos_dir,
        on_event,
        handle,
        || format!("git clone failed for {clone_url} (see log)"),
    )? {
        return Err(operation::STOPPED.into());
    }

    // `git clone` checks out the default branch attached; detach at that same tip.
    on_event(CreationEvent::Step {
        label: "Checking out detached".to_string(),
    });
    if !git_step(&["checkout", "--detach"], dest, on_event, handle, || {
        format!("git checkout --detach failed for {dir_name} (see log)")
    })? {
        return Err(operation::STOPPED.into());
    }

    Ok(())
}

/// Critical section (under the workspaces creation lock): pick a reusable inactive workspace and claim it by writing `task.json`, or allocate a fresh `ws-N` directory.
/// The lock is held only here (~ms) so concurrent creations cannot select the same workspace, then released for the slow git/prepare work.
fn select_workspace(
    workspaces_dir: &Path,
    repos: &[RepoSpec],
    task_name: &str,
    on_claim: &dyn Fn(&RecoveryDescriptor) -> Result<(), String>,
) -> Result<(PathBuf, String, Mode), String> {
    let _lock = creation_lock(workspaces_dir)?;

    let result = (|| {
        let repo_names: Vec<String> = repos.iter().map(|r| r.name.clone()).collect();
        if let Some(reused) = find_reusable_workspace(workspaces_dir, &repo_names) {
            // Claim immediately so a concurrent creation's search skips this now-active workspace.
            let descriptor = RecoveryDescriptor::new(&reused, repos, false);
            on_claim(&descriptor)?;
            descriptor.claim(task_name)?;
            let name = reused
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            Ok((reused, name, Mode::Reuse))
        } else {
            let name = workspace::find_next_workspace_id(workspaces_dir)?;
            let path = workspaces_dir.join(&name);
            let descriptor = RecoveryDescriptor::new(&path, repos, true);
            on_claim(&descriptor)?;
            descriptor.claim_fresh(task_name)?;
            Ok((path, name, Mode::Fresh))
        }
    })();

    result
}

/// The profile's workspaces creation lock, held while a workspace is picked and claimed, or taken out of reuse
/// (`workspace::delete_workspace`), so that no creation reuses a workspace being deleted.
pub(crate) fn creation_lock(
    workspaces_dir: &Path,
) -> Result<devora_platform::lock::FileLock, String> {
    let lock_file = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(workspaces_dir.join(".creation-lock"))
        .map_err(|e| format!("failed to open creation lock: {e}"))?;
    devora_platform::lock::FileLock::exclusive(lock_file)
        .map_err(|e| format!("failed to acquire creation lock: {e}"))
}

/// First reusable workspace: `initialized`, no `task.json` (inactive), not being deleted, and whose worktree set exactly matches the requested repos.
/// Picks the lowest `ws-N` for determinism.
pub(crate) fn find_reusable_workspace(
    workspaces_dir: &Path,
    repo_names: &[String],
) -> Option<PathBuf> {
    let mut wanted: Vec<String> = repo_names.to_vec();
    wanted.sort();

    let mut candidates: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(workspaces_dir).ok()?.flatten() {
        let dir_name = entry.file_name().to_string_lossy().into_owned();
        if !dir_name.starts_with("ws-") {
            continue;
        }
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        if !path.join("initialized").exists() {
            continue;
        }
        if path.join("task.json").exists() || path.join(workspace::DELETING_MARKER).exists() {
            continue;
        }
        let mut got = workspace::list_repo_subdirs(&path);
        got.sort();
        if got == wanted {
            candidates.push(path);
        }
    }

    candidates.sort_by_key(|p| workspace_id_number(p).unwrap_or(usize::MAX));
    candidates.into_iter().next()
}

fn workspace_id_number(ws_path: &Path) -> Option<usize> {
    ws_path
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_prefix("ws-"))
        .and_then(|n| n.parse::<usize>().ok())
}

fn run_body(
    handle: &CreationHandle,
    profile_path: &str,
    repos: &[RepoSpec],
    ws_path: &Path,
    mode: &Mode,
    on_event: &EventSink,
    warnings: &mut Vec<String>,
) -> Result<(), String> {
    match mode {
        Mode::Fresh => {
            for spec in repos {
                if handle.is_cancelled() {
                    return Ok(());
                }
                let worktree_path = ws_path.join(&spec.name);
                if !create_worktree_for_repo(
                    Path::new(&spec.source),
                    &spec.name,
                    &worktree_path,
                    &spec.target_ref,
                    spec.fetch_first,
                    on_event,
                    handle,
                    warnings,
                )? {
                    return Ok(());
                }
            }
        }
        Mode::Reuse => {
            for spec in repos {
                if handle.is_cancelled() {
                    return Ok(());
                }
                let worktree_path = ws_path.join(&spec.name);
                on_event(CreationEvent::Step {
                    label: format!("Refreshing {}", spec.name),
                });
                refresh_worktree(
                    &worktree_path,
                    &spec.target_ref,
                    spec.fetch_first,
                    on_event,
                    handle,
                )
                .map_err(|e| format!("{}: {e}", spec.name))?;
                if handle.is_cancelled() {
                    return Ok(());
                }
            }
        }
    }

    run_prepare(
        handle,
        Some(profile_path),
        repos,
        ws_path,
        on_event,
        warnings,
    )
}

/// Create one worktree from `source_repo`, detached at `target_ref`, then trust mise.
/// `fetch_first` controls whether `origin` is fetched before the single checkout — needed only for the latest case (a pinned commit is already in the shared object store).
/// `label` drives the streamed step labels.
/// Returns `Ok(true)` on completion, `Ok(false)` if cancelled mid-flight, `Err` on hard failure.
#[allow(clippy::too_many_arguments)] // Moved as-is from Ember; regroup once creation gets a spec type.
fn create_worktree_for_repo(
    source_repo: &Path,
    label: &str,
    worktree_path: &Path,
    target_ref: &str,
    fetch_first: bool,
    on_event: &EventSink,
    handle: &CreationHandle,
    warnings: &mut Vec<String>,
) -> Result<bool, String> {
    let Some(_repo_lock) = crate::repo_lock::RepoLock::acquire(
        source_repo,
        || handle.is_cancelled(),
        || {
            on_event(CreationEvent::Step {
                label: format!("Waiting for repository lock on {label}"),
            });
        },
    )?
    else {
        return Ok(false);
    };
    if fetch_first {
        let fetch_branch = target_ref
            .strip_prefix("origin/")
            .unwrap_or(target_ref)
            .to_string();

        on_event(CreationEvent::Step {
            label: format!("Fetching {label}"),
        });
        if !git_step(
            &["fetch", "origin", &fetch_branch],
            source_repo,
            on_event,
            handle,
            || format!("git fetch failed for {label} (see log)"),
        )? {
            return Ok(false);
        }
    }

    on_event(CreationEvent::Step {
        label: format!("Creating worktree {label}"),
    });
    let worktree_str = worktree_path.to_string_lossy().to_string();
    if !git_step(
        &["worktree", "add", "--detach", &worktree_str, target_ref],
        source_repo,
        on_event,
        handle,
        || format!("git worktree add failed for {label} (see log)"),
    )? {
        return Ok(false);
    }

    drop(_repo_lock);
    if workspace::mise_available() {
        on_event(CreationEvent::Step {
            label: format!("Trusting mise for {label}"),
        });
        let ok = run_streamed("mise", &["trust"], worktree_path, on_event, handle)?;
        if !ok && !handle.is_cancelled() {
            warnings.push(format!("{label}: mise trust failed (see log)"));
        }
        if handle.is_cancelled() {
            return Ok(false);
        }
    }

    Ok(true)
}

/// Re-run the configured prepare-command in every worktree (both fresh and reused).
/// Failures are non-fatal (reported as warnings) — matching the original behaviour — but the dependency cache is still in place, so a warm install is fast.
fn run_prepare(
    handle: &CreationHandle,
    profile_path: Option<&str>,
    repos: &[RepoSpec],
    ws_path: &Path,
    on_event: &EventSink,
    warnings: &mut Vec<String>,
) -> Result<(), String> {
    let Some(prepare_cmd) = config::get_prepare_command(profile_path) else {
        return Ok(());
    };

    for spec in repos {
        if handle.is_cancelled() {
            return Ok(());
        }
        let name = &spec.name;
        let worktree_path = ws_path.join(name);
        if !worktree_path.exists() {
            continue;
        }
        on_event(CreationEvent::Step {
            label: format!("Preparing {name}"),
        });
        let ok = run_streamed(
            "sh",
            &["-c", &prepare_cmd],
            &worktree_path,
            on_event,
            handle,
        )?;
        if !ok && !handle.is_cancelled() {
            warnings.push(format!("{name}: prepare-command failed (see log)"));
        }
    }
    Ok(())
}

/// Move a reused worktree to `target_ref` (detached), fetching `origin` first only for the latest case (`fetch_first`).
/// An inactive workspace's worktrees are already clean and detached, so a plain (optional) `fetch` + detached `checkout` suffices — no `reset`/`clean`, which keeps the untracked dependency cache (`node_modules`, `.venv`, …).
pub(crate) fn refresh_worktree(
    worktree: &Path,
    target_ref: &str,
    fetch_first: bool,
    on_event: &EventSink,
    handle: &CreationHandle,
) -> Result<(), String> {
    let Some(_repo_lock) = crate::repo_lock::RepoLock::acquire(
        worktree,
        || handle.is_cancelled(),
        || {
            on_event(CreationEvent::Step {
                label: format!("Waiting for repository lock on {}", worktree.display()),
            });
        },
    )?
    else {
        return Ok(());
    };
    if fetch_first {
        let fetch_branch = target_ref
            .strip_prefix("origin/")
            .unwrap_or(target_ref)
            .to_string();

        if !git_step(
            &["fetch", "origin", &fetch_branch],
            worktree,
            on_event,
            handle,
            || "git fetch failed (see log)".to_string(),
        )? {
            return Ok(());
        }
    }

    if !git_step(
        &["checkout", target_ref],
        worktree,
        on_event,
        handle,
        || "git checkout failed (see log)".to_string(),
    )? {
        return Ok(());
    }

    Ok(())
}

fn determine_default_branch(repo_dir: &Path) -> String {
    let output = Command::new("git")
        .args(["symbolic-ref", "refs/remotes/origin/HEAD", "--short"])
        .current_dir(repo_dir)
        .output();
    match output {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).trim().to_string(),
        _ => "origin/main".to_string(),
    }
}

/// Resolve the commit a duplicated worktree should be pinned to: the HEAD of the source workspace's worktree named `name`, but only when that commit is reachable in `selected_repo` (the registered repo the new worktree is created from).
///
/// Returns `None` — so the caller falls back to the latest default branch — when the source has no such worktree, its HEAD can't be read, or the commit isn't present in `selected_repo` (e.g. a basename collision between two registered repos, or a postfix-renamed worktree).
/// The reachability check also guarantees the later `git worktree add` won't hard-fail.
fn resolve_pinned_commit(source_ws: &Path, name: &str, selected_repo: &Path) -> Option<String> {
    let worktree = source_ws.join(name);
    if !worktree.exists() {
        return None;
    }

    let head = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&worktree)
        .output()
        .ok()?;
    if !head.status.success() {
        return None;
    }
    let sha = String::from_utf8_lossy(&head.stdout).trim().to_string();
    if sha.is_empty() {
        return None;
    }

    let reachable = Command::new("git")
        .args([
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{sha}^{{commit}}"),
        ])
        .current_dir(selected_repo)
        .output()
        .ok()?;
    reachable.status.success().then_some(sha)
}

fn finalize_fresh(ws_path: &Path, task_name: &str) -> Result<(), String> {
    fs::write(ws_path.join("initialized"), "")
        .map_err(|e| format!("failed to write initialized marker: {e}"))?;
    workspace::write_task_json(ws_path, task_name)?;
    ensure_workspace_claude_md(ws_path)
}

/// Write a workspace-level `CLAUDE.md` listing the workspace's repos, but only when the workspace has more than one repo and no `CLAUDE.md` already exists — so a hand-edited file is never clobbered.
/// Idempotent: safe to call after every worktree add as well as at fresh creation.
fn ensure_workspace_claude_md(ws_path: &Path) -> Result<(), String> {
    let claude_path = ws_path.join("CLAUDE.md");
    if claude_path.exists() {
        return Ok(());
    }
    let repos = workspace::list_repo_subdirs(ws_path);
    if repos.len() <= 1 {
        return Ok(());
    }
    let repos_list = repos
        .iter()
        .map(|name| format!("- `{name}/`"))
        .collect::<Vec<_>>()
        .join("\n");
    let claude_md = format!(
        "## The Workspace\n\nThis workspace contains the following repositories:\n\n{repos_list}\n"
    );
    fs::write(&claude_path, claude_md).map_err(|e| format!("failed to write CLAUDE.md: {e}"))
}

/// Copy the source workspace's `CLAUDE.md` over the destination workspace's, overwriting it.
/// A no-op when the source workspace has no `CLAUDE.md` (the destination keeps whatever `ensure_workspace_claude_md` produced).
fn copy_source_claude_md(src_ws: &Path, dst_ws: &Path) -> Result<(), String> {
    let src = src_ws.join("CLAUDE.md");
    if !src.exists() {
        return Ok(());
    }
    fs::copy(&src, dst_ws.join("CLAUDE.md"))
        .map(|_| ())
        .map_err(|e| format!("failed to copy CLAUDE.md: {e}"))
}

/// Undo a creation that was cancelled or failed.
/// A fresh workspace is removed entirely (worktrees deregistered, then directory deleted); a reused workspace reverts to inactive by dropping the claim (`task.json`) while keeping its cached worktrees.
fn cleanup_aborted(ws_path: &Path, repos: &[RepoSpec], mode: &Mode) -> Result<(), String> {
    let names: Vec<String> = repos.iter().map(|repo| repo.name.clone()).collect();
    recovery::cleanup_path(
        ws_path,
        &names,
        &recovery::sources(repos),
        matches!(mode, Mode::Fresh),
    )
}

/// Run a subprocess, streaming each stdout/stderr line as a `Log` event, while keeping the child killable for cancellation.
/// Returns `Ok(success)`, `Ok(false)` when cancelled; `Err` only when the process cannot be spawned or waited for.
fn run_streamed(
    program: &str,
    args: &[&str],
    cwd: &Path,
    on_event: &EventSink,
    handle: &CreationHandle,
) -> Result<bool, String> {
    stream(
        Command::new(program).args(args).current_dir(cwd),
        on_event,
        handle,
    )
}

/// One git step of a creation, which never waits on a prompt (see [`crate::git::command`]): `Ok(true)` once it has
/// run, `Ok(false)` when the creation was cancelled meanwhile, and its failure, `failed`, as the error otherwise.
fn git_step(
    args: &[&str],
    cwd: &Path,
    on_event: &EventSink,
    handle: &CreationHandle,
    failed: impl FnOnce() -> String,
) -> Result<bool, String> {
    let ok = stream(crate::git::command(cwd).args(args), on_event, handle)?;
    if !ok && !handle.is_cancelled() {
        return Err(failed());
    }
    Ok(ok)
}

fn stream(
    command: &mut Command,
    on_event: &EventSink,
    handle: &CreationHandle,
) -> Result<bool, String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let line = |on_event: &EventSink| -> Stream {
        let on_event = on_event.clone();
        Stream::Lines(Arc::new(move |line| on_event(CreationEvent::Log { line })))
    };
    // A group of its own, so a cancel kills what it spawned too (`sh -c` runs a prepare-command's children), which would otherwise hold the output pipes open until they finish.
    let run = ChildRun::spawn(command, line(on_event), line(on_event))
        .map_err(|e| format!("failed to spawn {program}: {e}"))?;
    *handle.current_child.lock().unwrap() = Some(run.group());
    let ended = run.wait(&handle.cancel, None);
    *handle.current_child.lock().unwrap() = None;
    match ended
        .map_err(|e| format!("failed to wait for {program}: {e}"))?
        .how
    {
        How::Exited(status) => Ok(status.success()),
        How::Stopped | How::TimedOut => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{Duration, Instant};

    fn noop_channel() -> EventSink {
        Arc::new(|_| {})
    }

    type Collected = Arc<Mutex<Vec<serde_json::Value>>>;

    fn collecting_channel() -> (EventSink, Collected) {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let channel: EventSink = Arc::new(move |event| {
            if let Ok(value) = serde_json::to_value(&event) {
                sink.lock().unwrap().push(value);
            }
        });
        (channel, events)
    }

    fn make_ws(dir: &Path, id: &str, initialized: bool, active: bool, repos: &[&str]) -> PathBuf {
        let ws = dir.join(id);
        fs::create_dir_all(&ws).unwrap();
        if initialized {
            fs::write(ws.join("initialized"), "").unwrap();
        }
        if active {
            fs::write(
                ws.join("task.json"),
                r#"{"uid":"x","title":"t","started_at":"2026-01-01"}"#,
            )
            .unwrap();
        }
        for repo in repos {
            fs::create_dir_all(ws.join(repo)).unwrap();
        }
        ws
    }

    fn git(dir: &Path, args: &[&str]) -> std::process::Output {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        out
    }

    #[test]
    fn worktree_creation_reports_lock_contention_and_can_be_cancelled() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        fs::create_dir(&source).unwrap();
        git(&source, &["init", "-b", "main"]);
        let guard = crate::repo_lock::RepoLock::acquire(&source, || false, || {})
            .unwrap()
            .unwrap();
        let target = root.path().join("worktree");
        let worktree = target.clone();
        let handle = CreationHandle::new();
        let cancel = handle.clone();
        let (sent, received) = std::sync::mpsc::channel();
        let events: EventSink = Arc::new(move |event| {
            if let CreationEvent::Step { label } = event {
                sent.send(label).unwrap();
            }
        });
        let worker = std::thread::spawn(move || {
            create_worktree_for_repo(
                &source,
                "source",
                &worktree,
                "HEAD",
                false,
                &events,
                &handle,
                &mut Vec::new(),
            )
        });
        assert_eq!(
            received
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap(),
            "Waiting for repository lock on source"
        );
        cancel.request_cancel();
        assert!(!worker.join().unwrap().unwrap());
        assert!(received.try_recv().is_err());
        assert!(!target.exists());
        drop(guard);
    }

    #[test]
    fn worktree_creation_holds_the_common_repo_lock_through_git_add() {
        use fs2::FileExt;
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        fs::create_dir(&source).unwrap();
        git(&source, &["init", "-b", "main"]);
        git(
            &source,
            &[
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "--allow-empty",
                "-m",
                "initial",
            ],
        );
        let common_lock = source.join(".git/devora-repo.lock");
        let observed = Arc::new(AtomicBool::new(false));
        let saw_lock = observed.clone();
        let lock_path = common_lock.clone();
        let events: EventSink = Arc::new(move |event| {
            if matches!(event, CreationEvent::Step { ref label } if label.starts_with("Creating worktree"))
            {
                let file = fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&lock_path)
                    .unwrap();
                assert_eq!(
                    file.try_lock_exclusive().unwrap_err().kind(),
                    std::io::ErrorKind::WouldBlock
                );
                saw_lock.store(true, Ordering::Release);
            }
        });
        assert!(create_worktree_for_repo(
            &source,
            "source",
            &root.path().join("worktree"),
            "HEAD",
            false,
            &events,
            &CreationHandle::new(),
            &mut Vec::new()
        )
        .unwrap());
        assert!(observed.load(Ordering::Acquire));
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(common_lock)
            .unwrap();
        file.try_lock_exclusive().unwrap();
    }

    #[test]
    fn a_workspace_whose_deletion_is_under_way_is_not_reused() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        // Its repo is a plain directory, so git can't remove it as a worktree, and the deletion stops mid-way.
        let ws = make_ws(dir, "ws-1", true, false, &["repo-a"]);
        let wanted = vec!["repo-a".to_string()];
        assert_eq!(find_reusable_workspace(dir, &wanted), Some(ws.clone()));

        assert!(workspace::delete_workspace(ws.to_str().unwrap()).is_err());

        assert_eq!(find_reusable_workspace(dir, &wanted), None);
    }

    #[test]
    fn find_reusable_matches_inactive_same_repo_set() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        make_ws(dir, "ws-1", true, true, &["repo-a"]); // active — skipped
        let ws2 = make_ws(dir, "ws-2", true, false, &["repo-a"]); // inactive match
        assert_eq!(
            find_reusable_workspace(dir, &["repo-a".to_string()]),
            Some(ws2)
        );
    }

    #[test]
    fn find_reusable_skips_active_only() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        make_ws(dir, "ws-1", true, true, &["repo-a"]);
        assert_eq!(find_reusable_workspace(dir, &["repo-a".to_string()]), None);
    }

    #[test]
    fn find_reusable_skips_mismatched_repos() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        make_ws(dir, "ws-1", true, false, &["repo-a", "repo-b"]);
        assert_eq!(find_reusable_workspace(dir, &["repo-a".to_string()]), None);
    }

    #[test]
    fn find_reusable_skips_uninitialized() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        make_ws(dir, "ws-1", false, false, &["repo-a"]);
        assert_eq!(find_reusable_workspace(dir, &["repo-a".to_string()]), None);
    }

    #[test]
    fn find_reusable_picks_lowest_id() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let ws2 = make_ws(dir, "ws-2", true, false, &["repo-a"]);
        make_ws(dir, "ws-10", true, false, &["repo-a"]);
        assert_eq!(
            find_reusable_workspace(dir, &["repo-a".to_string()]),
            Some(ws2)
        );
    }

    #[test]
    fn refresh_worktree_advances_and_preserves_untracked_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();

        let bare = root.join("origin.git");
        fs::create_dir_all(&bare).unwrap();
        git(&bare, &["init", "--bare", "-b", "main"]);

        let source = root.join("source");
        git(
            root,
            &["clone", bare.to_str().unwrap(), source.to_str().unwrap()],
        );
        git(&source, &["config", "user.email", "t@t"]);
        git(&source, &["config", "user.name", "t"]);
        fs::write(source.join("file.txt"), "v1\n").unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "-m", "c1"]);
        git(&source, &["push", "origin", "main"]);

        let wt = root.join("wt");
        git(
            &source,
            &[
                "worktree",
                "add",
                "--detach",
                wt.to_str().unwrap(),
                "origin/main",
            ],
        );
        let head_before = String::from_utf8_lossy(&git(&wt, &["rev-parse", "HEAD"]).stdout)
            .trim()
            .to_string();

        // Stand-in for a cached dependency dir: untracked, must survive the refresh.
        fs::write(wt.join("node_modules_marker"), "cache").unwrap();

        // Someone advanced the default branch upstream.
        fs::write(source.join("file.txt"), "v2\n").unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "-m", "c2"]);
        git(&source, &["push", "origin", "main"]);
        let head_upstream = String::from_utf8_lossy(&git(&source, &["rev-parse", "HEAD"]).stdout)
            .trim()
            .to_string();

        refresh_worktree(
            &wt,
            "origin/main",
            true,
            &noop_channel(),
            &CreationHandle::new(),
        )
        .unwrap();

        let head_after = String::from_utf8_lossy(&git(&wt, &["rev-parse", "HEAD"]).stdout)
            .trim()
            .to_string();
        assert_ne!(head_after, head_before, "worktree should advance");
        assert_eq!(
            head_after, head_upstream,
            "worktree should be at latest origin"
        );
        assert!(
            wt.join("node_modules_marker").exists(),
            "untracked cache must survive the refresh"
        );
        assert_eq!(fs::read_to_string(wt.join("file.txt")).unwrap(), "v2\n");
    }

    /// Build a local bare repo (the stand-in for a remote) with a single commit on `main`.
    fn make_bare_with_commit(root: &Path) -> PathBuf {
        let bare = root.join("repo.git");
        fs::create_dir_all(&bare).unwrap();
        git(&bare, &["init", "--bare", "-b", "main"]);

        let seed = root.join("seed");
        git(
            root,
            &["clone", bare.to_str().unwrap(), seed.to_str().unwrap()],
        );
        git(&seed, &["config", "user.email", "t@t"]);
        git(&seed, &["config", "user.name", "t"]);
        fs::write(seed.join("file.txt"), "v1\n").unwrap();
        git(&seed, &["add", "."]);
        git(&seed, &["commit", "-m", "c1"]);
        git(&seed, &["push", "origin", "main"]);
        bare
    }

    #[test]
    fn clone_and_detach_clones_with_detached_head() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let bare = make_bare_with_commit(root);

        let repos_dir = root.join("profile").join("repos");
        fs::create_dir_all(&repos_dir).unwrap();
        let dest = repos_dir.join("repo");
        let url = format!("file://{}", bare.to_str().unwrap());

        clone_and_detach(
            &url,
            &dest,
            &repos_dir,
            "repo",
            &noop_channel(),
            &CreationHandle::new(),
        )
        .unwrap();

        assert!(
            dest.join(".git").exists(),
            "clone should produce a .git dir"
        );
        assert_eq!(fs::read_to_string(dest.join("file.txt")).unwrap(), "v1\n");
        // `git symbolic-ref -q HEAD` exits non-zero exactly when HEAD is detached.
        let head = Command::new("git")
            .args(["symbolic-ref", "-q", "HEAD"])
            .current_dir(&dest)
            .output()
            .unwrap();
        assert!(
            !head.status.success(),
            "HEAD should be detached, but is on branch {}",
            String::from_utf8_lossy(&head.stdout).trim()
        );
    }

    #[test]
    fn run_clone_repo_inner_clones_into_profile_repos_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let bare = make_bare_with_commit(root);

        let profile = root.join("profile");
        fs::create_dir_all(&profile).unwrap();
        let url = format!("file://{}", bare.to_str().unwrap());

        let cloned = clone_repo(
            &CreationHandle::new(),
            profile.to_str().unwrap(),
            &url,
            &noop_channel(),
        )
        .unwrap();

        assert_eq!(cloned.name, "repo");
        assert!(profile.join("repos").join("repo").join(".git").exists());
    }

    #[test]
    fn run_clone_repo_inner_errors_when_dest_exists_and_leaves_it_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let profile = root.join("profile");
        let dest = profile.join("repos").join("repo");
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("keep.txt"), "x").unwrap();

        let err = clone_repo(
            &CreationHandle::new(),
            profile.to_str().unwrap(),
            "https://github.com/org/repo.git",
            &noop_channel(),
        )
        .unwrap_err();

        assert!(err.contains("already exists"), "got: {err}");
        assert!(
            dest.join("keep.txt").exists(),
            "a pre-existing destination must not be deleted"
        );
    }

    #[test]
    fn a_git_step_that_fails_says_so_and_one_cancelled_stops_quietly() {
        let tmp = tempfile::tempdir().unwrap();
        git(tmp.path(), &["init", "-q"]);
        let channel = noop_channel();
        let step = |handle: &CreationHandle| {
            git_step(
                &["checkout", "no-such-branch"],
                tmp.path(),
                &channel,
                handle,
                || "git checkout failed (see log)".to_string(),
            )
        };
        assert_eq!(
            step(&CreationHandle::new()),
            Err("git checkout failed (see log)".to_string())
        );
        let cancelled = CreationHandle::new();
        cancelled.request_cancel();
        assert_eq!(
            step(&cancelled),
            Ok(false),
            "a cancelled creation isn't a failure"
        );
        assert_eq!(
            git_step(
                &["status"],
                tmp.path(),
                &channel,
                &CreationHandle::new(),
                || unreachable!()
            ),
            Ok(true)
        );
    }

    #[test]
    fn run_streamed_reports_success_and_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let handle = CreationHandle::new();
        let channel = noop_channel();
        assert!(run_streamed("sh", &["-c", "exit 0"], tmp.path(), &channel, &handle).unwrap());
        assert!(!run_streamed("sh", &["-c", "exit 1"], tmp.path(), &channel, &handle).unwrap());
    }

    #[test]
    fn run_streamed_emits_log_events() {
        let tmp = tempfile::tempdir().unwrap();
        let (channel, events) = collecting_channel();
        let ok = run_streamed(
            "sh",
            &["-c", "echo hello-stream"],
            tmp.path(),
            &channel,
            &CreationHandle::new(),
        )
        .unwrap();
        assert!(ok);
        let events = events.lock().unwrap();
        let found = events.iter().any(|v| {
            v.get("type").and_then(|t| t.as_str()) == Some("log")
                && v.get("line").and_then(|l| l.as_str()) == Some("hello-stream")
        });
        assert!(
            found,
            "expected a log event with 'hello-stream', got {events:?}"
        );
    }

    #[test]
    fn run_streamed_cancellation_kills_child_promptly() {
        let tmp = tempfile::tempdir().unwrap();
        let handle = CreationHandle::new();
        let channel = noop_channel();

        let canceller_handle = handle.clone();
        let canceller = thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            canceller_handle.request_cancel();
        });

        let start = Instant::now();
        let success = run_streamed("sleep", &["5"], tmp.path(), &channel, &handle).unwrap();
        let elapsed = start.elapsed();

        canceller.join().unwrap();
        assert!(!success, "a cancelled command should report failure");
        assert!(
            elapsed < Duration::from_secs(3),
            "cancellation should be prompt, took {elapsed:?}"
        );
    }

    #[test]
    fn run_streamed_cancellation_kills_what_the_command_spawned() {
        let tmp = tempfile::tempdir().unwrap();
        let handle = CreationHandle::new();
        let canceller_handle = handle.clone();
        let canceller = thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            canceller_handle.request_cancel();
        });

        let start = Instant::now();
        // The shell forks `sleep`, which holds the output pipes open after the shell is killed.
        let success = run_streamed(
            "sh",
            &["-c", "echo started; sleep 5; echo done"],
            tmp.path(),
            &noop_channel(),
            &handle,
        )
        .unwrap();
        let elapsed = start.elapsed();

        canceller.join().unwrap();
        assert!(!success);
        assert!(
            elapsed < Duration::from_secs(3),
            "cancellation should be prompt, took {elapsed:?}"
        );
    }

    /// Build a bare `origin.git` plus a `source` clone with one pushed commit on `main`.
    /// Returns the `source` repo path (its `origin/main` points at the pushed commit).
    fn make_origin_and_source(root: &Path) -> PathBuf {
        let bare = root.join("origin.git");
        fs::create_dir_all(&bare).unwrap();
        git(&bare, &["init", "--bare", "-b", "main"]);

        let source = root.join("source");
        git(
            root,
            &["clone", bare.to_str().unwrap(), source.to_str().unwrap()],
        );
        git(&source, &["config", "user.email", "t@t"]);
        git(&source, &["config", "user.name", "t"]);
        fs::write(source.join("file.txt"), "v1\n").unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "-m", "c1"]);
        git(&source, &["push", "origin", "main"]);
        source
    }

    #[test]
    fn create_worktree_for_repo_creates_detached_worktree_at_origin_default() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let source = make_origin_and_source(root);
        let origin_head =
            String::from_utf8_lossy(&git(&source, &["rev-parse", "origin/main"]).stdout)
                .trim()
                .to_string();

        let ws = root.join("ws-1");
        fs::create_dir_all(&ws).unwrap();
        let target = ws.join("source");

        let completed = create_worktree_for_repo(
            &source,
            "source",
            &target,
            "origin/main",
            true,
            &noop_channel(),
            &CreationHandle::new(),
            &mut Vec::new(),
        )
        .unwrap();

        assert!(completed);
        assert!(target.join(".git").exists(), "worktree should be created");
        let head = String::from_utf8_lossy(&git(&target, &["rev-parse", "HEAD"]).stdout)
            .trim()
            .to_string();
        assert_eq!(
            head, origin_head,
            "worktree should be at origin's default branch head"
        );
        let symbolic = Command::new("git")
            .args(["symbolic-ref", "-q", "HEAD"])
            .current_dir(&target)
            .output()
            .unwrap();
        assert!(
            !symbolic.status.success(),
            "worktree should be in detached HEAD"
        );
    }

    /// A worktree of `source` at `ws-1/source`, as far as `git worktree add` got when a cancel killed it: `locked`
    /// leaves git's "initializing" lock in place, which git holds until the add finishes; `without_git_file` also takes
    /// away the target's `.git` file, which git writes after registering the worktree.
    fn half_added_worktree(root: &Path, without_git_file: bool) -> (PathBuf, PathBuf) {
        let source = make_origin_and_source(root);
        let target = root.join("ws-1").join("source");
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        git(
            &source,
            &[
                "worktree",
                "add",
                "--detach",
                target.to_str().unwrap(),
                "origin/main",
            ],
        );
        fs::write(
            source.join(".git/worktrees/source/locked"),
            "initializing\n",
        )
        .unwrap();
        if without_git_file {
            fs::remove_file(target.join(".git")).unwrap();
        }
        (source, target)
    }

    #[test]
    fn the_rollback_removes_and_deregisters_a_finished_worktree() {
        let tmp = tempfile::tempdir().unwrap();
        let source = make_origin_and_source(tmp.path());
        let target = tmp.path().join("ws-1").join("source");
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        git(
            &source,
            &[
                "worktree",
                "add",
                "--detach",
                target.to_str().unwrap(),
                "origin/main",
            ],
        );

        recovery::remove_added_worktree(Some(&source), &target).unwrap();

        assert!(!target.exists());
        assert!(!registered_worktrees(&source).contains("ws-1"));
    }

    /// What a cancel in "Creating worktree" left on CI: the worktree still registered, so adding it again failed.
    #[test]
    fn the_rollback_deregisters_an_add_a_cancel_stopped_midway() {
        for without_git_file in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let (source, target) = half_added_worktree(tmp.path(), without_git_file);

            recovery::remove_added_worktree(Some(&source), &target).unwrap();

            assert!(!target.exists(), "without .git: {without_git_file}");
            assert!(
                !registered_worktrees(&source).contains("ws-1"),
                "without .git: {without_git_file}"
            );
            let again = Command::new("git")
                .args([
                    "worktree",
                    "add",
                    "--detach",
                    target.to_str().unwrap(),
                    "origin/main",
                ])
                .current_dir(&source)
                .output()
                .unwrap();
            assert!(
                again.status.success(),
                "adding it again: {}",
                String::from_utf8_lossy(&again.stderr)
            );
        }
    }

    #[test]
    fn a_cancelled_creation_deregisters_its_half_added_worktrees() {
        let tmp = tempfile::tempdir().unwrap();
        let (source, target) = half_added_worktree(tmp.path(), false);
        let ws = target.parent().unwrap();
        let sources =
            BTreeMap::from([("source".to_string(), source.to_string_lossy().into_owned())]);

        recovery::cleanup_path(ws, &["source".to_string()], &sources, true).unwrap();

        assert!(!ws.exists());
        assert!(!registered_worktrees(&source).contains("ws-1"));
    }

    #[test]
    fn ensure_workspace_claude_md_writes_for_multi_repo_when_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path();
        fs::create_dir_all(ws.join("repo-a")).unwrap();
        fs::create_dir_all(ws.join("repo-b")).unwrap();

        ensure_workspace_claude_md(ws).unwrap();

        let content = fs::read_to_string(ws.join("CLAUDE.md")).unwrap();
        assert!(content.contains("- `repo-a/`"), "got: {content}");
        assert!(content.contains("- `repo-b/`"), "got: {content}");
    }

    #[test]
    fn ensure_workspace_claude_md_does_not_overwrite_existing() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path();
        fs::create_dir_all(ws.join("repo-a")).unwrap();
        fs::create_dir_all(ws.join("repo-b")).unwrap();
        fs::write(ws.join("CLAUDE.md"), "hand-edited\n").unwrap();

        ensure_workspace_claude_md(ws).unwrap();

        assert_eq!(
            fs::read_to_string(ws.join("CLAUDE.md")).unwrap(),
            "hand-edited\n"
        );
    }

    #[test]
    fn ensure_workspace_claude_md_skips_single_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path();
        fs::create_dir_all(ws.join("repo-a")).unwrap();

        ensure_workspace_claude_md(ws).unwrap();

        assert!(!ws.join("CLAUDE.md").exists());
    }

    #[test]
    fn add_repo_inner_rejects_existing_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path();
        fs::create_dir_all(ws.join("repo")).unwrap();

        let err = add_repo(
            &CreationHandle::new(),
            ws.to_str().unwrap(),
            "/does/not/matter",
            "repo",
            &noop_channel(),
            &mut Vec::new(),
        )
        .unwrap_err();
        assert_eq!(
            err,
            "Directory 'repo' already exists. Use a different postfix."
        );
    }

    #[test]
    fn add_repo_inner_rejects_escaping_name() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path();

        for bad in ["../escape", "a/b", "", ".", ".."] {
            let err = add_repo(
                &CreationHandle::new(),
                ws.to_str().unwrap(),
                "/x",
                bad,
                &noop_channel(),
                &mut Vec::new(),
            )
            .unwrap_err();
            assert!(
                err.contains("invalid worktree name"),
                "for {bad:?} got: {err}"
            );
        }
    }

    #[test]
    fn add_repo_inner_adds_worktree_and_writes_claude_md_for_second_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let source = make_origin_and_source(root);

        let ws = root.join("ws-1");
        fs::create_dir_all(ws.join("existing")).unwrap(); // a pre-existing repo dir

        add_repo(
            &CreationHandle::new(),
            ws.to_str().unwrap(),
            source.to_str().unwrap(),
            "source",
            &noop_channel(),
            &mut Vec::new(),
        )
        .unwrap();

        assert!(
            ws.join("source").join(".git").exists(),
            "worktree should be created"
        );
        let content = fs::read_to_string(ws.join("CLAUDE.md")).unwrap();
        assert!(content.contains("- `source/`"), "got: {content}");
        assert!(content.contains("- `existing/`"), "got: {content}");
    }

    /// Build a bare origin + a `source` clone named `name` with two pushed commits on `main`.
    /// Returns `(source_path, first_commit, second_commit)`; `origin/main` ends at the second.
    /// The file content is namespaced by `name` so two repos never share a commit SHA — git hashes are otherwise identical when same-content commits land in the same second.
    fn make_repo_with_two_commits(root: &Path, name: &str) -> (PathBuf, String, String) {
        let bare = root.join(format!("{name}.git"));
        fs::create_dir_all(&bare).unwrap();
        git(&bare, &["init", "--bare", "-b", "main"]);

        let source = root.join(name);
        git(
            root,
            &["clone", bare.to_str().unwrap(), source.to_str().unwrap()],
        );
        git(&source, &["config", "user.email", "t@t"]);
        git(&source, &["config", "user.name", "t"]);

        fs::write(source.join("file.txt"), format!("{name} v1\n")).unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "-m", "c1"]);
        git(&source, &["push", "origin", "main"]);
        let c1 = head_of(&source);

        fs::write(source.join("file.txt"), format!("{name} v2\n")).unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "-m", "c2"]);
        git(&source, &["push", "origin", "main"]);
        let c2 = head_of(&source);

        (source, c1, c2)
    }

    /// Add a detached worktree of `repo` at `commit` under `<ws>/<name>` — mirrors a source session's worktree on disk.
    fn add_source_worktree(repo: &Path, ws: &Path, name: &str, commit: &str) {
        fs::create_dir_all(ws).unwrap();
        git(
            repo,
            &[
                "worktree",
                "add",
                "--detach",
                ws.join(name).to_str().unwrap(),
                commit,
            ],
        );
    }

    fn head_of(dir: &Path) -> String {
        String::from_utf8_lossy(&git(dir, &["rev-parse", "HEAD"]).stdout)
            .trim()
            .to_string()
    }

    fn is_detached(dir: &Path) -> bool {
        !Command::new("git")
            .args(["symbolic-ref", "-q", "HEAD"])
            .current_dir(dir)
            .output()
            .unwrap()
            .status
            .success()
    }

    #[test]
    fn resolve_pinned_commit_returns_source_head_when_reachable() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let (repo, c1, _c2) = make_repo_with_two_commits(root, "repo");
        let ws = root.join("source-ws");
        add_source_worktree(&repo, &ws, "repo", &c1);

        assert_eq!(resolve_pinned_commit(&ws, "repo", &repo), Some(c1));
    }

    #[test]
    fn resolve_pinned_commit_none_when_commit_not_in_selected_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let (repo_a, a1, _a2) = make_repo_with_two_commits(root, "a");
        let (repo_b, _b1, _b2) = make_repo_with_two_commits(root, "b");
        let ws = root.join("source-ws");
        // The source worktree is named "b" but holds repo_a's commit; resolving it against repo_b (the basename match) must reject it — the commit isn't reachable there.
        add_source_worktree(&repo_a, &ws, "b", &a1);

        assert_eq!(resolve_pinned_commit(&ws, "b", &repo_b), None);
    }

    #[test]
    fn resolve_pinned_commit_none_when_subdir_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let (repo, _c1, _c2) = make_repo_with_two_commits(root, "repo");
        let ws = root.join("source-ws");
        fs::create_dir_all(&ws).unwrap();

        assert_eq!(resolve_pinned_commit(&ws, "repo", &repo), None);
    }

    #[test]
    fn create_worktree_for_repo_pins_to_given_commit_without_fetch() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let (source, c1, c2) = make_repo_with_two_commits(root, "repo");
        assert_ne!(c1, c2);

        let target = root.join("ws-1").join("repo");
        let completed = create_worktree_for_repo(
            &source,
            "repo",
            &target,
            &c1,
            false,
            &noop_channel(),
            &CreationHandle::new(),
            &mut Vec::new(),
        )
        .unwrap();

        assert!(completed);
        assert_eq!(
            head_of(&target),
            c1,
            "worktree should be pinned to the requested commit"
        );
        assert!(is_detached(&target), "worktree should be detached");
    }

    #[test]
    fn refresh_worktree_pins_reused_worktree_to_given_commit() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let (source, c1, c2) = make_repo_with_two_commits(root, "repo");

        // A reused worktree starts at the latest tip (c2); pinning moves it back to c1.
        let wt = root.join("wt");
        git(
            &source,
            &["worktree", "add", "--detach", wt.to_str().unwrap(), &c2],
        );
        assert_eq!(head_of(&wt), c2);

        refresh_worktree(&wt, &c1, false, &noop_channel(), &CreationHandle::new()).unwrap();

        assert_eq!(
            head_of(&wt),
            c1,
            "reused worktree should be pinned to the requested commit"
        );
        assert!(is_detached(&wt));
    }

    #[test]
    fn copy_source_claude_md_overwrites_destination() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let src = root.join("src");
        let dst = root.join("dst");
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&dst).unwrap();
        fs::write(src.join("CLAUDE.md"), "SOURCE\n").unwrap();
        fs::write(dst.join("CLAUDE.md"), "DEST\n").unwrap();

        copy_source_claude_md(&src, &dst).unwrap();

        assert_eq!(
            fs::read_to_string(dst.join("CLAUDE.md")).unwrap(),
            "SOURCE\n"
        );
    }

    #[test]
    fn copy_source_claude_md_noop_when_source_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let src = root.join("src");
        let dst = root.join("dst");
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&dst).unwrap();
        fs::write(dst.join("CLAUDE.md"), "DEST\n").unwrap();

        copy_source_claude_md(&src, &dst).unwrap();

        assert_eq!(fs::read_to_string(dst.join("CLAUDE.md")).unwrap(), "DEST\n");
    }

    #[test]
    fn run_inner_duplicate_pins_source_repo_and_copies_claude_md() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();

        // Pinned repo: origin/main is at c2, but the source workspace's worktree sits on c1.
        let (repo_pinned, c1, c2) = make_repo_with_two_commits(root, "pinned");
        assert_ne!(c1, c2);
        // Added repo (not in the source workspace): should land at the latest tip.
        let (repo_added, _a1, a_latest) = make_repo_with_two_commits(root, "added");

        let source_ws = root.join("source-ws");
        add_source_worktree(&repo_pinned, &source_ws, "pinned", &c1);
        fs::write(source_ws.join("CLAUDE.md"), "SOURCE CLAUDE\n").unwrap();

        let profile = root.join("profile");
        fs::create_dir_all(&profile).unwrap();

        let repo_paths = vec![
            repo_pinned.to_string_lossy().into_owned(),
            repo_added.to_string_lossy().into_owned(),
        ];

        let created = create(
            &CreationHandle::new(),
            profile.to_str().unwrap(),
            &repo_paths,
            "Dup task",
            Some(source_ws.to_str().unwrap()),
            &noop_channel(),
            &mut Vec::new(),
        )
        .unwrap();

        let ws_path = PathBuf::from(created.path);

        let pinned_wt = ws_path.join("pinned");
        assert_eq!(
            head_of(&pinned_wt),
            c1,
            "source repo should be pinned to the source commit"
        );
        assert!(is_detached(&pinned_wt));

        let added_wt = ws_path.join("added");
        assert_eq!(
            head_of(&added_wt),
            a_latest,
            "added repo should be at the latest tip"
        );
        assert!(is_detached(&added_wt));

        assert_eq!(
            fs::read_to_string(ws_path.join("CLAUDE.md")).unwrap(),
            "SOURCE CLAUDE\n",
            "the source workspace CLAUDE.md should overwrite the generated one"
        );
    }

    /// A sink that cancels `handle` as the step `label` starts, so the cancel lands in that phase.
    fn cancelling_at(handle: &CreationHandle, label: &'static str) -> EventSink {
        let handle = handle.clone();
        Arc::new(move |event| {
            if matches!(&event, CreationEvent::Step { label: started } if started == label) {
                handle.request_cancel();
            }
        })
    }

    fn registered_worktrees(repo: &Path) -> String {
        String::from_utf8_lossy(&git(repo, &["worktree", "list", "--porcelain"]).stdout)
            .into_owned()
    }

    #[test]
    fn a_cancel_while_adding_a_repo_rolls_the_worktree_back_in_each_phase() {
        for phase in ["Fetching source", "Creating worktree source"] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path();
            let source = make_origin_and_source(root);
            let ws = root.join("ws-1");
            fs::create_dir_all(ws.join("existing")).unwrap();
            let handle = CreationHandle::new();

            let ending = add_repo(
                &handle,
                ws.to_str().unwrap(),
                source.to_str().unwrap(),
                "source",
                &cancelling_at(&handle, phase),
                &mut Vec::new(),
            );

            assert!(matches!(ending, Ending::Cancelled), "{phase}: {ending:?}");
            assert!(!ws.join("source").exists(), "{phase}");
            assert!(!registered_worktrees(&source).contains("ws-1"), "{phase}");
            assert!(ws.join("existing").exists(), "{phase}");
        }
    }

    #[test]
    fn a_cancel_while_checking_out_a_clone_removes_it() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let bare = make_bare_with_commit(root);
        let profile = root.join("profile");
        fs::create_dir_all(&profile).unwrap();
        let handle = CreationHandle::new();

        let ending = clone_repo(
            &handle,
            profile.to_str().unwrap(),
            &format!("file://{}", bare.display()),
            &cancelling_at(&handle, "Checking out detached"),
        );

        assert!(matches!(ending, Ending::Cancelled), "{ending:?}");
        assert!(!profile.join("repos").join("repo").exists());
    }

    #[test]
    fn a_cancel_while_refreshing_a_reused_workspace_makes_it_inactive_again_keeping_its_worktree() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let source = make_origin_and_source(root);
        let profile = root.join("profile");
        let repos = [source.to_string_lossy().into_owned()];
        let created = create(
            &CreationHandle::new(),
            profile.to_str().unwrap(),
            &repos,
            "First task",
            None,
            &noop_channel(),
            &mut Vec::new(),
        )
        .unwrap();
        let ws = PathBuf::from(created.path);
        fs::remove_file(ws.join("task.json")).unwrap();
        let handle = CreationHandle::new();

        let ending = create(
            &handle,
            profile.to_str().unwrap(),
            &repos,
            "Second task",
            None,
            &cancelling_at(&handle, "Refreshing source"),
            &mut Vec::new(),
        );

        assert!(matches!(ending, Ending::Cancelled), "{ending:?}");
        assert!(!ws.join("task.json").exists());
        assert!(ws.join("source").join("file.txt").exists());
    }
}
