//! A profile's knowledge bases as a new agent gets them (`devora_config::agent::bases`): each resolved against the
//! profile, and the instructions' section that lists them.
//!
//! A repo base is listed only when the agent has a worktree of its repo, at that worktree; a folder base at its own
//! path. A base that no longer resolves (its repo isn't the profile's any more, its folder is gone) isn't listed.
use devora_config::agent::bases as config;
use devora_workspace::workspace;
use std::path::{Path, PathBuf};

pub use config::{
    Base, Field, Location, Refusal, DEFAULT_FOLDER_CONTRIBUTE, DEFAULT_REPO_CONTRIBUTE,
};

/// Where a base is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    /// One of the profile's repos, at its canonical path.
    Repo(PathBuf),
    Folder,
    /// Why it isn't listed: its repo or folder is gone.
    Missing(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnowledgeBase {
    pub base: Base,
    pub resolved: Resolved,
}

/// The profile's knowledge bases, each resolved against the profile's repos and the file system.
pub fn list(profile: &Path) -> Result<Vec<KnowledgeBase>, String> {
    let registered =
        workspace::get_registered_repos(profile.to_str().ok_or("profile path is not UTF-8")?)?;
    Ok(config::read(profile)?
        .into_iter()
        .map(|base| {
            let resolved = match &base.location {
                Location::Repo(name) => registered
                    .iter()
                    .find(|repo| &repo.name == name)
                    .and_then(|repo| std::fs::canonicalize(&repo.path).ok())
                    .map(Resolved::Repo)
                    .unwrap_or_else(|| {
                        Resolved::Missing("This repo isn't in the profile any more.".into())
                    }),
                Location::Folder(path) if path.is_dir() => Resolved::Folder,
                Location::Folder(_) => Resolved::Missing("This folder doesn't exist.".into()),
            };
            KnowledgeBase { base, resolved }
        })
        .collect())
}

/// Adds, replaces or removes a base of the profile (`devora_config::agent::bases::write`).
pub fn write(
    profile: &Path,
    previous: Option<&Location>,
    base: Option<&Base>,
) -> Result<(), String> {
    config::write(profile, previous, base)
}

/// Whether `base` may replace `previous` (or be added) among the profile's bases, for the form's refusals.
pub fn check(
    profile: &Path,
    previous: Option<&Location>,
    base: &Base,
) -> Result<Option<Refusal>, String> {
    Ok(config::check(&config::read(profile)?, previous, base).err())
}

/// What the instructions list for an agent whose worktrees are of `repos` (canonical paths): each listed base's place,
/// as the agent reaches it, with its base.
fn listed<'a>(
    bases: &'a [KnowledgeBase],
    repos: &[PathBuf],
) -> Vec<(String, &'static str, &'a Base)> {
    bases
        .iter()
        .filter_map(|known| match (&known.resolved, &known.base.location) {
            (Resolved::Repo(path), _) if repos.contains(path) => {
                let name = path.file_name()?.to_string_lossy();
                Some((format!("./{name}"), "a repo", &known.base))
            }
            (Resolved::Folder, Location::Folder(path)) => {
                Some((path.to_string_lossy().into_owned(), "a folder", &known.base))
            }
            _ => None,
        })
        .collect()
}

/// The instructions' section and Memory's line (`{{knowledge.bases}}`, `{{knowledge.lesson}}`), both empty when
/// nothing is listed.
pub(crate) fn render(bases: &[KnowledgeBase], repos: &[PathBuf]) -> (String, String) {
    let listed = listed(bases, repos);
    if listed.is_empty() {
        return (String::new(), String::new());
    }
    let one = listed.len() == 1;
    let mut section = if one {
        "## Knowledge base\n\nWe keep what every agent should know in this KB:\n".to_owned()
    } else {
        "## Knowledge bases\n\nWe keep what every agent should know in these KBs:\n".to_owned()
    };
    for (place, kind, base) in listed {
        section.push_str(&format!(
            "- `{place}`, {kind}.\n\t- Purpose: {}\n\t- To contribute: {}\n",
            sentence(&base.purpose),
            sentence(&base.contribute)
        ));
    }
    let lesson = if one {
        "- A lesson for the whole team goes in the knowledge base (below)."
    } else {
        "- A lesson for the whole team goes in one of the knowledge bases (below)."
    };
    (section.trim_end().to_owned(), lesson.to_owned())
}

/// The user's line, ending with a full stop if it ends with none.
fn sentence(text: &str) -> String {
    let text = text.trim();
    if text.ends_with(['.', '!', '?']) {
        text.to_owned()
    } else {
        format!("{text}.")
    }
}
