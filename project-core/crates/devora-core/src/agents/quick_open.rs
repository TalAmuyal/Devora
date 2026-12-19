//! Quick Open's search: the files a query finds, either fuzzily in a space (a workspace's or an agent space's
//! directory, listed as the prompt's `@` lists it, so the two share one listing), or, for a query that starts with `/`
//! or `~`, as a path, a directory's entries at a time.

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use std::path::{Path, PathBuf};

/// The most hits an answer has: the typing narrows a longer list.
pub const MOST_HITS: usize = 100;

/// One file (or, for a path query, a directory) a query found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    /// What the row shows and, for a path query, what the field becomes when it's picked: relative to the space for a
    /// fuzzy query, as typed (`~` kept) for a path; a directory's ends in `/`.
    pub shown: String,
    /// The file's absolute path, `~` expanded.
    pub path: PathBuf,
    pub directory: bool,
    /// The characters of `shown` the query matched (by character, not byte), in order, to show them bold.
    pub matched: Vec<u32>,
}

/// What a query found, and whether the space's listing was cut at its cap (`completion::MOST_PATHS`), so that some of
/// its files can't be found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    pub hits: Vec<Hit>,
    pub cut: bool,
}

/// The space a fuzzy query searches: the tab's workspace, or its agent space.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Space {
    Workspace(PathBuf),
    Agent { profile: PathBuf, name: String },
}

impl Space {
    pub fn directory(&self) -> Result<PathBuf, String> {
        match self {
            Space::Workspace(path) => Ok(path.clone()),
            Space::Agent { profile, name } => {
                Ok(devora_agent_space::agent_spaces(profile)?.join(name))
            }
        }
    }
}

/// Whether `query` names a path rather than searching a space.
pub fn is_path(query: &str) -> bool {
    query.starts_with('/') || query.starts_with('~')
}

/// The files of `paths` (relative, a directory's ending in `/`, which isn't a hit) that `query` matches fuzzily, best
/// first: by nucleo's score (fzf's), then the shorter path, then by name; at most [`MOST_HITS`]. An empty query
/// finds every file, the shallowest first.
pub fn fuzzy(root: &Path, paths: &[String], query: &str) -> Vec<Hit> {
    let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
    let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
    let mut buffer = Vec::new();
    let mut scored: Vec<(u32, &String)> = paths
        .iter()
        .filter(|path| !path.ends_with('/'))
        .filter_map(|path| {
            pattern
                .score(Utf32Str::new(path, &mut buffer), &mut matcher)
                .map(|score| (score, path))
        })
        .collect();
    let depth = |path: &str| path.matches('/').count();
    scored.sort_by(|(a_score, a), (b_score, b)| {
        b_score
            .cmp(a_score)
            .then_with(|| {
                if query.is_empty() {
                    depth(a).cmp(&depth(b))
                } else {
                    a.len().cmp(&b.len())
                }
            })
            .then_with(|| a.cmp(b))
    });
    scored
        .into_iter()
        .take(MOST_HITS)
        .map(|(_, path)| {
            let mut matched = Vec::new();
            pattern.indices(Utf32Str::new(path, &mut buffer), &mut matcher, &mut matched);
            matched.sort_unstable();
            matched.dedup();
            Hit {
                shown: path.clone(),
                path: root.join(path),
                directory: false,
                matched,
            }
        })
        .collect()
}

/// The entries a path query names: those of the directory it ends in whose name starts with what follows its last `/`
/// (case aside), directories first, then by name; at most [`MOST_HITS`]. `~` is `home`. Hidden entries are listed only
/// when `hidden`, or when the name typed starts with `.`. A directory that can't be read has no entries.
pub fn by_path(query: &str, home: &Path, hidden: bool) -> Vec<Hit> {
    let Some(split) = query.rfind('/') else {
        // `~` alone: the home directory itself.
        return if query == "~" {
            vec![Hit {
                shown: "~/".to_owned(),
                path: home.to_path_buf(),
                directory: true,
                matched: Vec::new(),
            }]
        } else {
            Vec::new()
        };
    };
    let (typed_directory, typed_name) = (&query[..=split], &query[split + 1..]);
    let directory = match typed_directory.strip_prefix('~') {
        Some(rest) if rest.starts_with('/') => home.join(&rest[1..]),
        // `~user/` isn't expanded.
        Some(_) => return Vec::new(),
        None => PathBuf::from(typed_directory),
    };
    let Ok(entries) = std::fs::read_dir(&directory) else {
        return Vec::new();
    };
    let wanted = typed_name.to_lowercase();
    let hidden = hidden || typed_name.starts_with('.');
    let mut found: Vec<(bool, String)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if (!hidden && name.starts_with('.')) || !name.to_lowercase().starts_with(&wanted) {
                return None;
            }
            // A link to a directory is one to browse into.
            let directory = std::fs::metadata(entry.path()).is_ok_and(|meta| meta.is_dir());
            Some((directory, name))
        })
        .collect();
    found.sort_by(|(a_dir, a), (b_dir, b)| {
        b_dir
            .cmp(a_dir)
            .then_with(|| a.to_lowercase().cmp(&b.to_lowercase()))
    });
    let start = typed_directory.chars().count() as u32;
    let matched: Vec<u32> = (start..start + typed_name.chars().count() as u32).collect();
    found
        .into_iter()
        .take(MOST_HITS)
        .map(|(is_directory, name)| Hit {
            shown: format!(
                "{typed_directory}{name}{}",
                if is_directory { "/" } else { "" }
            ),
            path: directory.join(&name),
            directory: is_directory,
            matched: matched.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(list: &[&str]) -> Vec<String> {
        list.iter().map(|path| path.to_string()).collect()
    }

    #[test]
    fn a_fuzzy_query_ranks_a_close_name_above_scattered_letters_and_leaves_directories_out() {
        let listed = paths(&[
            "repo/",
            "repo/src/",
            "repo/src/main.rs",
            "repo/docs/meeting-agenda-in-russian.md",
            "repo/src/mod.rs",
        ]);
        let hits = fuzzy(Path::new("/space"), &listed, "main");
        assert_eq!(hits[0].shown, "repo/src/main.rs");
        assert_eq!(hits[0].path, PathBuf::from("/space/repo/src/main.rs"));
        assert!(hits
            .iter()
            .all(|hit| !hit.directory && !hit.shown.ends_with('/')));
        assert!(
            !hits.iter().any(|hit| hit.shown == "repo/src/mod.rs"),
            "not every letter is in it"
        );
        // The matched letters are those of `main`, by character.
        let shown: Vec<char> = hits[0].shown.chars().collect();
        let letters: String = hits[0]
            .matched
            .iter()
            .map(|&at| shown[at as usize])
            .collect();
        assert_eq!(letters, "main");
    }

    #[test]
    fn an_empty_query_lists_the_shallowest_files_first_and_at_most_the_cap() {
        let mut listed = paths(&["a/deep/file.txt", "a/top.txt"]);
        listed.extend((0..MOST_HITS + 10).map(|n| format!("a/b/c/{n}.txt")));
        let hits = fuzzy(Path::new("/space"), &listed, "");
        assert_eq!(hits.len(), MOST_HITS);
        assert_eq!(hits[0].shown, "a/top.txt");
        assert_eq!(hits[1].shown, "a/deep/file.txt");
    }

    #[test]
    fn a_path_query_lists_the_directorys_entries_by_the_name_typed_directories_first() {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir(home.path().join("Notes")).unwrap();
        std::fs::write(home.path().join("notes.txt"), "").unwrap();
        std::fs::write(home.path().join("other.txt"), "").unwrap();
        std::fs::write(home.path().join(".notes-hidden"), "").unwrap();

        let hits = by_path("~/no", home.path(), false);
        let shown: Vec<&str> = hits.iter().map(|hit| hit.shown.as_str()).collect();
        assert_eq!(shown, ["~/Notes/", "~/notes.txt"]);
        assert!(hits[0].directory);
        assert_eq!(hits[1].path, home.path().join("notes.txt"));
        assert_eq!(hits[1].matched, [2, 3], "the name typed, after `~/`");

        let absolute = format!("{}/", home.path().display());
        let all = by_path(&absolute, home.path(), false);
        assert_eq!(all.len(), 3, "hidden entries only when asked: {all:?}");
        assert_eq!(by_path(&absolute, home.path(), true).len(), 4);
        assert_eq!(
            by_path("~/.no", home.path(), false).len(),
            1,
            "a name typed with its dot"
        );

        assert_eq!(by_path("~", home.path(), false)[0].shown, "~/");
        assert!(by_path("~someone/", home.path(), false).is_empty());
        assert!(by_path("/no/such/directory/", home.path(), false).is_empty());
    }

    #[test]
    fn only_a_leading_slash_or_tilde_makes_a_path_query() {
        assert!(is_path("/etc/hosts"));
        assert!(is_path("~/notes"));
        assert!(!is_path("src/main.rs"));
        assert!(!is_path("main"));
    }

    #[test]
    fn a_workspace_is_searched_in_its_own_folder_and_an_agent_space_in_its_profiles_agent_spaces() {
        let profile = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(profile.path().join("agent-spaces/Ada")).unwrap();
        let resolved = std::fs::canonicalize(profile.path()).unwrap();

        let workspace = Space::Workspace(PathBuf::from("/work/repo"));
        let agent = Space::Agent {
            profile: profile.path().to_path_buf(),
            name: "Ada".to_string(),
        };

        assert_eq!(workspace.directory(), Ok(PathBuf::from("/work/repo")));
        assert_eq!(agent.directory(), Ok(resolved.join("agent-spaces/Ada")));
    }
}
