//! How far a worktree is behind its origin's default branch, by the refs it has: nothing is fetched.
use crate::repo_update::{default_branch, git_output};
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Behind {
    /// The default branch, as `origin/main`.
    pub branch: String,
    /// The branch's commit.
    pub upstream: String,
    /// The worktree's commit, abbreviated.
    pub head: String,
    pub commits: u64,
    /// The files the branch changed since the worktree left it, as git has their names: untrusted text.
    pub files: Vec<String>,
    /// The worktree's commits that are on no branch, local or remote, which checking out another commit leaves behind.
    pub unkept: u64,
}

/// None when the worktree has all of the default branch.
pub fn behind(worktree: &Path) -> Result<Option<Behind>, String> {
    let branch = default_branch(worktree)?;
    let count = |args: &[&str]| -> Result<u64, String> {
        let output = git_output(worktree, &[&["rev-list", "--count"], args].concat())?;
        output
            .parse()
            .map_err(|_| format!("git rev-list: {output}"))
    };
    let commits = count(&[&format!("HEAD..{branch}")])?;
    if commits == 0 {
        return Ok(None);
    }
    // Three dots: from where the two parted, so the worktree's own commits aren't listed.
    let changes = format!("HEAD...{branch}");
    let files = git_output(worktree, &["diff", "--name-only", "-z", &changes])?;
    Ok(Some(Behind {
        upstream: git_output(worktree, &["rev-parse", &branch])?,
        head: git_output(worktree, &["rev-parse", "--short", "HEAD"])?,
        commits,
        files: files
            .split('\0')
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect(),
        unkept: count(&["HEAD", "--not", "--branches", "--remotes"])?,
        branch,
    }))
}

/// Whether `worktree` is one of `repo`'s, which share its refs.
pub fn is_worktree_of(worktree: &Path, repo: &Path) -> bool {
    let common = |path: &Path| {
        git_output(
            path,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
        .ok()
        .and_then(|directory| std::fs::canonicalize(directory).ok())
    };
    // A directory that is no worktree itself would answer for a repo around it.
    worktree.join(".git").exists()
        && common(worktree).is_some_and(|directory| common(repo) == Some(directory))
}
