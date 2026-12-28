//! Telling agents that a repo knowledge base has new commits (`devora_agent_space::base_notice`), after a round of the
//! repo updater fetched them.
use super::{Agents, ForAgent};
use devora_agent_space::base_notice::BaseState;
use devora_agent_space::bases::{self, Resolved};
use devora_agent_space::Space;
use devora_app::log::{Level, Log};
use devora_config::{config, profile};
use devora_workspace::behind::{behind, is_worktree_of};
use std::path::{Path, PathBuf};

/// An agent, and what its worktree of a base has of it.
type Reached = (PathBuf, String, BaseState);

impl Agents {
    /// Compares each agent's worktree of each repo base of its profile with what its repo last fetched, and has the
    /// agent's notice follow. A base or an agent that can't be read is logged and passed over.
    pub async fn tell_of_knowledge_bases(&self, global_config: &Path) {
        let (global_config, log) = (global_config.to_path_buf(), self.log.clone());
        let reached = self
            .runtime
            .spawn_blocking(move || reached(&global_config, &log))
            .await
            .unwrap_or_default();
        for (profile, name, base) in reached {
            let repo = base.repo.clone();
            if let Err(error) = self.deliver(&profile, &name, ForAgent::Base(base)).await {
                self.log.write(
                    Level::Warn,
                    &format!("{name}: it couldn't be told of the knowledge base {repo}: {error}"),
                );
            }
        }
    }
}

fn reached(global_config: &Path, log: &Log) -> Vec<Reached> {
    let warn = |what: &str, error: String| {
        log.write(Level::Warn, &format!("knowledge bases of {what}: {error}"));
    };
    let mut reached = vec![];
    let profiles = profile::registered_paths(global_config).unwrap_or_else(|error| {
        warn("every profile", error);
        vec![]
    });
    for profile in profiles {
        match in_profile(&profile, log) {
            Ok(found) => reached.extend(found),
            Err(error) => warn(&profile, error),
        }
    }
    reached
}

fn in_profile(profile: &str, log: &Log) -> Result<Vec<Reached>, String> {
    let profile =
        std::fs::canonicalize(config::expand_tilde(profile)?).map_err(|e| e.to_string())?;
    let repos: Vec<PathBuf> = bases::list(&profile)?
        .into_iter()
        .filter_map(|known| match known.resolved {
            Resolved::Repo(path) => Some(path),
            Resolved::Folder | Resolved::Missing(_) => None,
        })
        .collect();
    if repos.is_empty() {
        return Ok(vec![]);
    }
    let mut reached = vec![];
    for space in Space::list(&profile)? {
        if space.identity.is_none() {
            continue;
        }
        for repo in &repos {
            let Some(name) = repo.file_name().map(|name| name.to_string_lossy()) else {
                continue;
            };
            // Where the agent's instructions name it (`bases::render`).
            let worktree = space.path.join(&*name);
            if !is_worktree_of(&worktree, repo) {
                continue;
            }
            match behind(&worktree) {
                Ok(behind) => reached.push((
                    profile.clone(),
                    space.name.clone(),
                    BaseState {
                        repo: name.into_owned(),
                        worktree,
                        behind,
                    },
                )),
                Err(error) => log.write(
                    Level::Warn,
                    &format!("{}: its knowledge base {name}: {error}", space.name),
                ),
            }
        }
    }
    Ok(reached)
}
