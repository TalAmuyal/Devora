//! `submit_pr`, a tool Devora serves the agent: it does exactly what `debi pr submit` does (commit, branch, push, open
//! the pull request), in a worktree of the agent's space, then subscribes the agent to the pull request it opened, as
//! `subscribe` with its `pull_request` would. Its answer asks whether the pull request carries what was learned on it
//! ([`LESSONS`]).
//!
//! `debi` runs with the agent's launch environment, so its `gh` is the agent's (`debi gh`, as the agent's GitHub
//! identity when the user set one) and so is its git: with an identity, it reaches github.com over HTTPS as the
//! identity, an SSH remote included (`github_identity::git_as_identity`).
//!
//! It runs apart from the actor, which shouldn't wait on git and GitHub, and its answer comes once the subscription is
//! stored (`sources::Submitting::Submitted`). Judgess judges the call as the `debi pr submit` command line it runs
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

/// The arguments `submit_pr` takes; any other is refused, so that a caller isn't told it submitted as it asked when it
/// didn't (one that still gives `blocked`, say, which would otherwise be auto-merged without knowing).
const ARGUMENTS: [&str; 4] = ["directory", "message", "description", "draft"];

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
        if let Some(unknown) = arguments
            .as_object()
            .into_iter()
            .flat_map(|given| given.keys())
            .find(|key| !ARGUMENTS.contains(&key.as_str()))
        {
            return Err(format!(
                "submit_pr has no argument `{unknown}`; it takes {}",
                ARGUMENTS.map(|key| format!("`{key}`")).join(", ")
            ));
        }
        let flag = |key: &str| arguments[key].as_bool().unwrap_or(false);
        let given = text("directory")
            .ok_or("submit_pr needs the `directory` of the worktree to submit, in your space")?;
        let directory = space
            .join(given)
            .canonicalize()
            .map_err(|error| format!("`directory` {given}: {error}"))?;
        let space = space.canonicalize().map_err(|error| error.to_string())?;
        // A worktree of the space's is one of its directories, with a `.git` file pointing to its repository.
        if directory.parent() != Some(space.as_path()) || !directory.join(".git").is_file() {
            return Err(format!(
                "`directory` {given} isn't a worktree in your space ({})",
                space.display()
            ));
        }
        let message = text("message").ok_or(
            "submit_pr needs a `message`: the commit message, which is the pull request's title too",
        )?;
        let mut arguments_for_debi = vec!["--json".to_owned(), "-m".into(), message.into()];
        if let Some(description) = text("description") {
            arguments_for_debi.extend(["-d".into(), description.into()]);
        }
        if flag("draft") {
            arguments_for_debi.push("--draft".into());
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
    /// What debi said besides (that it couldn't enable auto-merge, say), redacted.
    pub warnings: String,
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
    // What debi said may carry a token, from a push's URL or `gh`.
    let said =
        crate::github_identity::without_tokens(String::from_utf8_lossy(&output.stderr).trim());
    if !output.status.success() {
        return Err(format!(
            "`debi pr submit` failed ({}): {said}",
            output.status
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
        warnings: said,
    })
}

/// What the answer to a `submit_pr` that opened a pull request asks: the last moment a lesson about the project can ride
/// its own pull request. Not eager, as the compaction sweep isn't: a lesson costs every later reader, and most pull
/// requests need none.
const LESSONS: &str = "Does this pull request carry the `CLAUDE.md` or code comment updates for what you \
    learned on it? This is the last moment a lesson about this project can ride its own pull request; add it to this \
    pull request now, or to your next one. Most pull requests need none, and \"nothing\" is a complete answer: every line \
    costs each later reader, and a `CLAUDE.md` line is paid for by every agent. Add one only if it would have saved \
    real time or prevented a real mistake, and is likely to come up again; never write one to have something to report.";

/// The answer to a `submit_pr` that opened a pull request, `said`, with [`LESSONS`]. Not for a notification, whose line
/// is too short for it.
pub(crate) fn asking_for_lessons(said: Result<String, String>) -> Result<String, String> {
    let ask = |said: String| format!("{said}\n\n{LESSONS}");
    said.map(ask).map_err(ask)
}

/// Subscribes the agent `agent`, whose database is `db`, to the pull request its `submit_pr` opened, and says so; the
/// answer names the pull request whatever happens, since it exists. The subscription, when one was made, is for its
/// holder to start.
pub(crate) fn subscribe_to(
    db: &mut crate::db::Db,
    agent: &str,
    opened: &Submitted,
) -> (
    Result<String, String>,
    Option<crate::subscriptions::Subscription>,
) {
    let mut said = format!("Opened {} (\"{}\").", opened.url, opened.title);
    if !opened.warnings.is_empty() {
        said.push_str(&format!(" `debi` said: {}", opened.warnings));
    }
    let subscriptions = match db.subscriptions() {
        Ok(subscriptions) => subscriptions,
        Err(error) => {
            return (
                Err(format!("{said} It couldn't be subscribed to: {error}")),
                None,
            )
        }
    };
    if subscriptions.len() >= crate::subscriptions::LIMIT {
        return (
            Ok(format!(
                "{said} You have {} subscriptions, the most Devora keeps for one agent, so it isn't subscribed to; end \
                 one and `subscribe` to it.",
                crate::subscriptions::LIMIT
            )),
            None,
        );
    }
    let asked = crate::subscriptions::Asked {
        subject: format!("PR #{}", opened.pull.number),
        source: crate::subscriptions::Source::PullRequest {
            pull: opened.pull.clone(),
        },
        once: false,
    };
    match db.add_subscription(&asked) {
        Ok(subscription) => {
            let confirmed = asked.confirmed(subscription.id, agent);
            (Ok(format!("{said} {confirmed}")), Some(subscription))
        }
        Err(error) => (
            Err(format!("{said} It couldn't be subscribed to: {error}")),
            None,
        ),
    }
}

/// How long the end of a `submit_pr` whose agent stopped meanwhile keeps trying to reach the agent's space, while
/// another holder (a launch under way) has it.
const ORPHAN_WAIT: Duration = Duration::from_secs(120);

/// Stores what a `submit_pr` opened after the actor that ran it stopped, so the pull request isn't lost: through the
/// agent's running actor if it runs again (`sources::live`), else in its space, with a notification telling the agent,
/// since the call's own answer can't reach it.
pub(crate) async fn orphaned(directory: PathBuf, opened: Submitted) {
    let started = std::time::Instant::now();
    let (Some(name), Some(profile)) = (
        directory
            .file_name()
            .map(|name| name.to_string_lossy().into_owned()),
        directory
            .parent()
            .and_then(Path::parent)
            .map(Path::to_path_buf),
    ) else {
        return;
    };
    loop {
        if crate::sources::hand_to_live(&directory, &opened) {
            return;
        }
        let (stored_profile, stored_name, stored) = (profile.clone(), name.clone(), opened.clone());
        let written = tokio::task::spawn_blocking(move || {
            let mut space = crate::Space::open(&stored_profile, &stored_name)?;
            let (said, _) = subscribe_to(&mut space.db, &stored_name, &stored);
            let line = format!(
                "Your `submit_pr` call ended after you were paused, so its answer is here: {}",
                said.unwrap_or_else(|error| error)
            );
            let event =
                crate::notifications::Notification::new("submit_pr", &line, Some(&stored.url))?;
            space.notify(&event)
        })
        .await;
        match written {
            Ok(Err(error)) if crate::is_in_use(&error) && started.elapsed() < ORPHAN_WAIT => {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            _ => return,
        }
    }
}

pub(crate) fn tool() -> Tool {
    Tool {
        name: "submit_pr".into(),
        description: "Submit your work as a pull request, exactly as `debi pr submit` does (it commits everything in \
            the worktree, makes a branch, pushes it and opens the pull request), and subscribe to that pull request \
            at once, as `subscribe` with its `pull_request` would: you are told of its comments, reviews, pushes, CI \
            and its merge or close. Give the worktree's `directory` in your space. It acts on GitHub as your `gh` \
            does (the GitHub identity your user set for you, or your user); with an identity, it pushes over HTTPS \
            as the identity, even to a repository whose remote is SSH."
            .into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "directory": {"type": "string", "description": "The worktree to submit, relative to your space or absolute within it."},
                "message": {"type": "string", "description": "The commit message, which is the pull request's title too."},
                "description": {"type": "string", "description": "The pull request's description (Markdown)."},
                "draft": {"type": "boolean", "description": "Open it as a draft, which isn't auto-merged."},
            },
            "required": ["directory", "message"],
            "additionalProperties": false,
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
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(
            worktree.join(".git"),
            "gitdir: /repos/Devora/.git/worktrees/x\n",
        )
        .unwrap();
        // The space itself, a directory in it with a repository of its own, and one deeper are no worktrees of its.
        std::fs::create_dir_all(space.path().join("memory/.git")).unwrap();
        std::fs::create_dir_all(worktree.join("nested")).unwrap();
        std::fs::write(worktree.join("nested/.git"), "gitdir: x\n").unwrap();
        std::fs::write(space.path().join(".git"), "gitdir: x\n").unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join(".git"), "gitdir: x\n").unwrap();
        std::os::unix::fs::symlink(outside.path(), space.path().join("elsewhere")).unwrap();
        let read = |arguments: Value| Submission::read(&arguments, space.path());

        let submission = read(
            json!({"directory": "Devora", "message": "Add it", "description": "Why: it's needed",
            "draft": true}),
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
                "--draft"
            ]
        );
        for refused in [
            json!({"message": "m"}),
            json!({"directory": "Devora"}),
            json!({"directory": "memory", "message": "m"}),
            json!({"directory": ".", "message": "m"}),
            json!({"directory": "Devora/nested", "message": "m"}),
            json!({"directory": "elsewhere", "message": "m"}),
            json!({"directory": "../", "message": "m"}),
        ] {
            assert!(read(refused.clone()).is_err(), "{refused}");
        }
    }

    #[test]
    fn an_argument_it_doesnt_take_is_refused() {
        let space = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(space.path().join("Devora")).unwrap();
        std::fs::write(space.path().join("Devora/.git"), "gitdir: x\n").unwrap();
        for key in ["blocked", "auto_merge", "skip_tracker", "drafts"] {
            let call = json!({"directory": "Devora", "message": "m", key: true});
            let refused = Submission::read(&call, space.path()).unwrap_err();
            assert!(
                refused.contains(&format!("no argument `{key}`")),
                "{refused}"
            );
        }
    }
}
