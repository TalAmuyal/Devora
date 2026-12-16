//! What an agent's prompt completes to: its slash commands after `/` at the prompt's start, and paths in its space after
//! `@`, which Claude Code reads itself before the model answers.
//!
//! Both are asked on every key while a completion is open, so both answer from memory:
//! - The commands depend on the directory Claude Code runs in (a project's own skills and commands), so they are
//!   cached by the agent's space and launch. A list older than [`COMMANDS_FRESH`] is still served, and refreshed
//!   behind it, so a skill added on disk shows a little later without a restart.
//! - The paths are listed once per [`PATHS_FRESH`]: each worktree's through git, so what a repo ignores is left out
//!   as git leaves it out, and the space's other files by a walk.

use devora_agent::commands::{self, SlashCommand};
use devora_agent::models;
use devora_agent::session::SessionOptions;
use devora_app::log::{Level, Log};
use devora_platform::child::{ChildRun, How, Stream, Timeout};
use devora_platform::clock::ContinuousClock;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::task::JoinHandle;

/// How long a command list serves before it is refreshed behind the one served.
pub const COMMANDS_FRESH: Duration = Duration::from_secs(60);
/// How long a space's paths serve: long enough for the keys of one completion, short enough that a new file shows in
/// the next.
pub const PATHS_FRESH: Duration = Duration::from_secs(5);
/// The most items an answer has: a menu longer than that isn't read, and the typing narrows it.
pub const MOST_ITEMS: usize = 50;
/// The most paths a space lists, so that a huge tree can't hold up the answer or the memory.
const MOST_PATHS: usize = 200_000;
/// How long git may take to list one worktree.
const LISTING_TIMEOUT: Duration = Duration::from_secs(10);

/// One completion: `word` replaces the typed text after the trigger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    pub word: String,
    /// What a command does; empty for a path.
    pub description: String,
    /// What a command takes after its name; empty for a path.
    pub hint: String,
}

type Outcome = Option<Result<Vec<SlashCommand>, String>>;

struct CachedCommands {
    program: PathBuf,
    settings: serde_json::Value,
    commands: Vec<SlashCommand>,
    at: Instant,
}

struct CachedPaths {
    paths: Arc<Vec<String>>,
    at: Instant,
}

#[derive(Default)]
struct Lookups {
    /// By the space's directory: the lookup under way, and its task.
    running: BTreeMap<PathBuf, (watch::Receiver<Outcome>, JoinHandle<()>)>,
    closed: bool,
}

/// The completions of every agent's prompt, cached as the module says. The agent registry keeps one.
pub struct Completions {
    commands: Mutex<BTreeMap<PathBuf, CachedCommands>>,
    paths: Mutex<BTreeMap<PathBuf, CachedPaths>>,
    lookups: Mutex<Lookups>,
    log: Arc<Log>,
    /// [`COMMANDS_FRESH`], but in tests.
    commands_fresh: Duration,
}

impl Completions {
    pub fn new(log: Arc<Log>) -> Self {
        Self {
            commands: Mutex::new(BTreeMap::new()),
            paths: Mutex::new(BTreeMap::new()),
            lookups: Mutex::new(Lookups::default()),
            log,
            commands_fresh: COMMANDS_FRESH,
        }
    }

    /// The commands whose name starts with `typed` (in any case), in Claude Code's order, for an agent launched as
    /// `options`, whose working directory is its space.
    pub async fn commands(
        self: &Arc<Self>,
        options: SessionOptions,
        typed: &str,
    ) -> Result<Vec<Completion>, String> {
        let directory = options.working_directory.clone();
        let cached = {
            let cache = self.commands.lock().unwrap_or_else(|e| e.into_inner());
            cache
                .get(&directory)
                .filter(|cached| {
                    cached.program == options.program && cached.settings == options.settings
                })
                .map(|cached| (cached.commands.clone(), cached.at.elapsed()))
        };
        let list = match cached {
            Some((list, age)) => {
                if age >= self.commands_fresh {
                    // Served as it is; the refresh's outcome is for the next ask, and a refresh that can't start (Devora
                    // quitting) leaves the list as it is.
                    let _ = self.lookup(options);
                }
                list
            }
            None => {
                let mut outcome = self.lookup(options)?;
                let result = outcome
                    .wait_for(Option::is_some)
                    .await
                    .map_err(|_| "the command lookup was stopped".to_owned())?
                    .clone();
                result.expect("waited for an outcome")?
            }
        };
        let typed = typed.to_lowercase();
        Ok(list
            .into_iter()
            .filter(|command| command.name.to_lowercase().starts_with(&typed))
            .take(MOST_ITEMS)
            .map(|command| Completion {
                word: command.name,
                description: command.description,
                hint: command.argument_hint,
            })
            .collect())
    }

    /// The lookup for `options`' directory: the one under way, or a new one, which caches its list and then leaves the
    /// running lookups, failed or not, so that the next ask starts another.
    fn lookup(
        self: &Arc<Self>,
        options: SessionOptions,
    ) -> Result<watch::Receiver<Outcome>, String> {
        let mut lookups = self.lookups.lock().unwrap_or_else(|e| e.into_inner());
        if lookups.closed {
            return Err(
                "Devora is quitting, so it doesn't ask Claude Code for its commands".into(),
            );
        }
        let directory = options.working_directory.clone();
        if let Some((outcome, _)) = lookups.running.get(&directory) {
            return Ok(outcome.clone());
        }
        let (sender, outcome) = watch::channel(None);
        let this = self.clone();
        let key = directory.clone();
        let task = tokio::spawn(async move {
            let result = models::initialize(&options, "list its commands")
                .await
                .map(|reply| commands::decode(&reply));
            match &result {
                Ok(list) => {
                    this.commands
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(
                            key.clone(),
                            CachedCommands {
                                program: options.program.clone(),
                                settings: options.settings.clone(),
                                commands: list.clone(),
                                at: Instant::now(),
                            },
                        );
                }
                Err(error) => this.log.write(
                    Level::Warn,
                    &format!("No slash commands for {}: {error}", key.display()),
                ),
            }
            this.lookups
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .running
                .remove(&key);
            let _ = sender.send(Some(result));
        });
        lookups.running.insert(directory, (outcome.clone(), task));
        Ok(outcome)
    }

    /// The paths in `space` that `typed` completes to ([`matching`]), listed at most every [`PATHS_FRESH`].
    pub async fn paths(&self, space: &Path, typed: &str) -> Result<Vec<Completion>, String> {
        let cached = {
            let cache = self.paths.lock().unwrap_or_else(|e| e.into_inner());
            cache
                .get(space)
                .filter(|cached| cached.at.elapsed() < PATHS_FRESH)
                .map(|cached| cached.paths.clone())
        };
        let paths = match cached {
            Some(paths) => paths,
            None => {
                let directory = space.to_path_buf();
                let paths = Arc::new(
                    tokio::task::spawn_blocking(move || list_space(&directory))
                        .await
                        .map_err(|e| e.to_string())??,
                );
                self.paths.lock().unwrap_or_else(|e| e.into_inner()).insert(
                    space.to_path_buf(),
                    CachedPaths {
                        paths: paths.clone(),
                        at: Instant::now(),
                    },
                );
                paths
            }
        };
        Ok(matching(&paths, typed)
            .into_iter()
            .map(|word| Completion {
                word,
                description: String::new(),
                hint: String::new(),
            })
            .collect())
    }

    /// Ends every command lookup under way, which kills its CLI, and refuses new ones.
    pub async fn shutdown(&self, grace: Duration) {
        let tasks: Vec<JoinHandle<()>> = {
            let mut lookups = self.lookups.lock().unwrap_or_else(|e| e.into_inner());
            lookups.closed = true;
            std::mem::take(&mut lookups.running)
                .into_values()
                .map(|(_, task)| {
                    task.abort();
                    task
                })
                .collect()
        };
        let _ = tokio::time::timeout(grace, async {
            for task in tasks {
                let _ = task.await;
            }
        })
        .await;
    }
}

/// The paths `typed` completes to, from `paths` (relative, a directory's ending in `/`), case aside:
/// - those it is a prefix of, the nearest first (fewest `/`), then by name;
/// - then those with a component it is a prefix of, from that component on (`host` finds `a/b/host.lua`), the same way;
///
/// Each path once, at most [`MOST_ITEMS`]; not the one already typed.
pub fn matching(paths: &[String], typed: &str) -> Vec<String> {
    let typed = typed.to_lowercase();
    let depth = |path: &str| path.trim_end_matches('/').matches('/').count();
    let mut by_path: Vec<&String> = Vec::new();
    let mut by_component: Vec<&String> = Vec::new();
    for path in paths {
        let lower = path.to_lowercase();
        if lower == typed {
            continue;
        }
        if lower.starts_with(&typed) {
            by_path.push(path);
        } else if !typed.is_empty()
            && lower
                .match_indices('/')
                .any(|(at, _)| lower[at + 1..].starts_with(&typed))
        {
            by_component.push(path);
        }
    }
    let mut seen = BTreeSet::new();
    for list in [&mut by_path, &mut by_component] {
        list.sort_by(|a, b| depth(a).cmp(&depth(b)).then_with(|| a.cmp(b)));
    }
    by_path
        .into_iter()
        .chain(by_component)
        .filter(|path| seen.insert(path.as_str()))
        .take(MOST_ITEMS)
        .cloned()
        .collect()
}

/// Every path in `space` an `@` may name, relative to it: each top-level entry; inside a git worktree, what git
/// lists (tracked, and untracked but not ignored) and the directories holding it; inside any other directory, what a
/// walk finds. Hidden entries (a leading `.`) aren't listed outside git. At most [`MOST_PATHS`].
fn list_space(space: &Path) -> Result<Vec<String>, String> {
    let mut paths = BTreeSet::new();
    let entries =
        std::fs::read_dir(space).map_err(|e| format!("couldn't list {}: {e}", space.display()))?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if !kind.is_dir() {
            paths.insert(name);
            continue;
        }
        paths.insert(format!("{name}/"));
        let directory = entry.path();
        let files = if directory.join(".git").exists() {
            git_files(&directory)?
        } else {
            walk(&directory)
        };
        for file in files {
            if paths.len() >= MOST_PATHS {
                break;
            }
            let mut parent = String::new();
            for component in file
                .split('/')
                .collect::<Vec<_>>()
                .split_last()
                .map_or(&[][..], |(_, dirs)| dirs)
            {
                parent.push_str(component);
                parent.push('/');
                paths.insert(format!("{name}/{parent}"));
            }
            paths.insert(format!("{name}/{file}"));
        }
    }
    Ok(paths.into_iter().collect())
}

/// What git lists in the worktree at `directory`, relative to it.
fn git_files(directory: &Path) -> Result<Vec<String>, String> {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let collected = lines.clone();
    let run = ChildRun::spawn(
        Command::new("git").arg("-C").arg(directory).args([
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
        ]),
        Stream::Lines(Arc::new(move |line| {
            collected
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(line)
        })),
        Stream::Ignored,
    )
    .map_err(|e| format!("couldn't run git in {}: {e}", directory.display()))?;
    let ended = run
        .wait(
            &AtomicBool::new(false),
            Some(Timeout {
                after: LISTING_TIMEOUT,
                clock: &ContinuousClock,
            }),
        )
        .map_err(|e| e.to_string())?;
    match ended.how {
        How::Exited(status) if status.success() => {}
        how => {
            return Err(format!(
                "git couldn't list {}: {how:?}",
                directory.display()
            ))
        }
    }
    let lines = std::mem::take(&mut *lines.lock().unwrap_or_else(|e| e.into_inner()));
    Ok(lines)
}

/// The files and directories under `directory`, relative to it (a directory's ending in `/`), hidden ones aside; links
/// aren't followed.
fn walk(directory: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut pending = vec![(directory.to_path_buf(), String::new())];
    while let Some((path, prefix)) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            if found.len() >= MOST_PATHS {
                return found;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            if kind.is_dir() {
                pending.push((entry.path(), format!("{prefix}{name}/")));
            } else {
                found.push(format!("{prefix}{name}"));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests;
