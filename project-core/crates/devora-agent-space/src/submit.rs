//! `submit_pr`, a tool Devora serves the agent: it does exactly what `debi pr submit` does (commit, branch, push, open
//! the pull request), in a worktree of the agent's space, then subscribes the agent to the pull request it opened, as
//! `subscribe` with its `pull_request` would.
//!
//! `debi` runs with the agent's launch environment, so its `gh` is the agent's (`debi gh`, as the agent's GitHub
//! identity when the user set one) and so is git's credential helper for github.com. A repository whose remote is SSH
//! still pushes with the user's SSH key, while the pull request is opened by the identity; the tool says so.
//!
//! It runs apart from the actor, which shouldn't wait on git and GitHub, and its answer comes once the subscription is
//! stored (`sources::Report::Submitted`). Judgess judges the call as the `debi pr submit` command line it runs
//! (`project-judgess`'s `decide.rs`).

use crate::github::PullRequest;
use devora_agent::session::tools::Tool;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

/// How long a submission may take: a push and a few requests, with room for a slow network and a prepare hook.
const LIMIT: Duration = Duration::from_secs(10 * 60);

/// What a `submit_pr` call asks.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Submission {
    /// The worktree, canonical, inside the agent's space.
    pub directory: PathBuf,
    /// `debi`'s arguments after `pr submit`.
    pub arguments: Vec<String>,
}

impl Submission {
    /// Reads the call's arguments for the agent whose space is `space`; the error is what the agent is told.
    pub fn read(arguments: &Value, space: &Path) -> Result<Self, String> {
        let text = |key: &str| {
            arguments[key]
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty())
        };
        let flag = |key: &str| arguments[key].as_bool().unwrap_or(false);
        let given = text("directory")
            .ok_or("submit_pr needs the `directory` of the worktree to submit, in your space")?;
        let directory = space
            .join(given)
            .canonicalize()
            .map_err(|error| format!("`directory` {given}: {error}"))?;
        let space = space.canonicalize().map_err(|error| error.to_string())?;
        if !directory.starts_with(&space) || !directory.join(".git").exists() {
            return Err(format!(
                "`directory` {given} isn't a worktree in your space ({})",
                space.display()
            ));
        }
        let message = text("message").ok_or(
            "submit_pr needs a `message`: the commit message, which is the pull request's title too",
        )?;
        if flag("blocked") && flag("auto_merge") {
            return Err("`blocked` and `auto_merge` contradict each other; give one".into());
        }
        let mut arguments_for_debi = vec!["--json".to_owned(), "-m".into(), message.into()];
        if let Some(description) = text("description") {
            arguments_for_debi.extend(["-d".into(), description.into()]);
        }
        for (key, flag_for_debi) in [
            ("draft", "--draft"),
            ("blocked", "--blocked"),
            ("auto_merge", "--auto-merge"),
            ("skip_tracker", "--skip-tracker"),
        ] {
            if flag(key) {
                arguments_for_debi.push(flag_for_debi.into());
            }
        }
        Ok(Self {
            directory,
            arguments: arguments_for_debi,
        })
    }
}

/// The pull request a submission opened.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Submitted {
    pub pull: PullRequest,
    pub url: String,
    pub title: String,
}

/// Runs `debi pr submit` for `submission` with the agent's launch `environment`.
pub(crate) async fn run(
    submission: &Submission,
    environment: &BTreeMap<String, String>,
) -> Result<Submitted, String> {
    let debi =
        devora_agent::program::resolve("debi", environment.get("PATH").map(String::as_str), None)
            .ok_or("there is no `debi` on the PATH you were launched with")?;
    let run = tokio::process::Command::new(&debi)
        .args(["pr", "submit"])
        .args(&submission.arguments)
        .current_dir(&submission.directory)
        .env_clear()
        .envs(environment)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(LIMIT, run)
        .await
        .map_err(|_| "`debi pr submit` took more than ten minutes, and was stopped".to_owned())?
        .map_err(|error| format!("`debi` couldn't be run: {error}"))?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "`debi pr submit` failed ({}): {}",
            output.status,
            said.trim()
        ));
    }
    let answer: Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("`debi pr submit --json` answered something else: {error}"))?;
    let url = answer["url"]
        .as_str()
        .ok_or("`debi pr submit` named no pull request")?
        .to_owned();
    let pull = PullRequest::read(&url).ok_or_else(|| {
        format!("`debi pr submit` opened {url}, which isn't a GitHub pull request")
    })?;
    Ok(Submitted {
        pull,
        url,
        title: answer["title"].as_str().unwrap_or_default().to_owned(),
    })
}

pub(crate) fn tool() -> Tool {
    Tool {
        name: "submit_pr".into(),
        description: "Submit your work as a pull request, exactly as `debi pr submit` does (it commits everything in \
            the worktree, makes a branch, pushes it and opens the pull request), and subscribe to that pull request \
            at once, as `subscribe` with its `pull_request` would: you are told of its comments, reviews, pushes, CI \
            and its merge or close. Give the worktree's `directory` in your space. It acts on GitHub as your `gh` \
            does (the GitHub identity your user set for you, or your user); a repository whose remote is SSH is \
            still pushed with your user's SSH key."
            .into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "directory": {"type": "string", "description": "The worktree to submit, relative to your space or absolute within it."},
                "message": {"type": "string", "description": "The commit message, which is the pull request's title too."},
                "description": {"type": "string", "description": "The pull request's description (Markdown)."},
                "draft": {"type": "boolean", "description": "Open it as a draft."},
                "blocked": {"type": "boolean", "description": "Don't enable auto-merge for it, whatever the configuration says."},
                "auto_merge": {"type": "boolean", "description": "Enable auto-merge for it, whatever the configuration says."},
                "skip_tracker": {"type": "boolean", "description": "Don't create a task in the configured tracker."},
            },
            "required": ["directory", "message"],
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_submission_is_a_worktree_in_the_space_and_the_flags_debi_takes() {
        let space = tempfile::tempdir().unwrap();
        let worktree = space.path().join("Devora");
        std::fs::create_dir_all(worktree.join(".git")).unwrap();
        std::fs::create_dir_all(space.path().join("memory")).unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(outside.path().join(".git")).unwrap();
        std::os::unix::fs::symlink(outside.path(), space.path().join("elsewhere")).unwrap();
        let read = |arguments: Value| Submission::read(&arguments, space.path());

        let submission = read(
            json!({"directory": "Devora", "message": "Add it", "description": "Why: it's needed",
            "draft": true, "skip_tracker": true}),
        )
        .unwrap();
        assert_eq!(submission.directory, worktree.canonicalize().unwrap());
        assert_eq!(
            submission.arguments,
            [
                "--json",
                "-m",
                "Add it",
                "-d",
                "Why: it's needed",
                "--draft",
                "--skip-tracker"
            ]
        );
        for refused in [
            json!({"message": "m"}),
            json!({"directory": "Devora"}),
            json!({"directory": "memory", "message": "m"}),
            json!({"directory": "elsewhere", "message": "m"}),
            json!({"directory": "../", "message": "m"}),
            json!({"directory": "Devora", "message": "m", "blocked": true, "auto_merge": true}),
        ] {
            assert!(read(refused.clone()).is_err(), "{refused}");
        }
    }
}
