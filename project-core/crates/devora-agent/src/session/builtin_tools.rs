//! Claude Code's built-in tools that Devora's agents don't use unless a launch turns them on (`ToolGroup`), and those
//! they never use (`ALWAYS_DENIED`).
//!
//! A tool is turned off by a deny rule in the inline settings, which takes it out of the tools the agent is offered,
//! deferred or not. The list is a deny list: a tool it doesn't name stays as Claude Code has it, and a rule for a tool
//! that isn't offered is harmless, so tools only some accounts get are named too.
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

/// Tools that work against what Devora does around its agents (its clean-up, its subscriptions, its inbox and pause,
/// this machine), or whose output Devora doesn't show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ToolGroup {
    /// A helper's worktree with changes is left in the repo, and nothing removes it (`super::worktrees`).
    Worktrees,
    /// Prompts kept in the Claude process, which a relaunch, a refresh or a pause loses.
    ScheduledPrompts,
    /// Other Claude sessions on the machine, reached around Devora's inbox and pause.
    OtherSessions,
    /// Work started in the cloud, off the machine.
    RemoteTriggers,
    /// Background workflows, whose progress and results Devora doesn't show.
    Workflows,
    /// Review findings for a host UI to render, which Devora doesn't.
    ReviewFindings,
}

impl ToolGroup {
    pub const ALL: [Self; 6] = [
        Self::Worktrees,
        Self::ScheduledPrompts,
        Self::OtherSessions,
        Self::RemoteTriggers,
        Self::Workflows,
        Self::ReviewFindings,
    ];

    /// The tools a deny rule turns off; worktree isolation takes more (`super::worktrees`).
    pub fn tools(self) -> &'static [&'static str] {
        match self {
            Self::Worktrees => &["EnterWorktree", "ExitWorktree"],
            Self::ScheduledPrompts => &["CronCreate", "CronDelete", "CronList", "ScheduleWakeup"],
            // `SendMessage` stays: where it is offered, it is also how an agent continues the helpers it started. A
            // launch of Devora's on a real account wasn't offered it at all (December 2026, Claude Code 2.1.330), so
            // nothing refuses messages from other sessions (`crossSessionInbound`): that couldn't be seen to work.
            Self::OtherSessions => &["ListAgents"],
            Self::RemoteTriggers => &["RemoteTrigger"],
            Self::Workflows => &["Workflow"],
            Self::ReviewFindings => &["ReportFindings"],
        }
    }
}

/// Off whatever a launch turns on:
/// - `AskUserQuestion`: Claude Code asks the host for the user's picks, and Devora has no UI to give them, so the agent
///   would always read that the user didn't answer. An agent asks the user through Devora's own tools.
/// - The claude.ai artifacts connector's replies: an agent replies to a comment only through Devora's
///   `reply_to_comment`, which enforces the user's rule (ADR-016), so that two tools don't compete for one job.
const ALWAYS_DENIED: [&str; 3] = [
    "AskUserQuestion",
    "mcp__claude-artifacts__reply_comment",
    "mcp__claude-artifacts__reply_shared_comment",
];

/// Adds to `settings` the deny rules of the groups not in `on` and of `ALWAYS_DENIED`, beside any the caller has.
pub(super) fn restrict(
    settings: &mut Map<String, Value>,
    on: &BTreeSet<ToolGroup>,
) -> Result<(), String> {
    let deny = settings
        .entry("permissions")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("settings.permissions must be a JSON object")?
        .entry("deny")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or("settings.permissions.deny must be a JSON array")?;
    deny.extend(
        ToolGroup::ALL
            .into_iter()
            .filter(|group| !on.contains(group))
            .flat_map(ToolGroup::tools)
            .chain(&ALWAYS_DENIED)
            .map(|tool| Value::from(*tool)),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_connectors_own_replies_are_off_whatever_a_launch_turns_on() {
        let mut settings = Map::new();
        restrict(&mut settings, &BTreeSet::from(ToolGroup::ALL)).unwrap();
        assert_eq!(
            settings["permissions"]["deny"],
            json!([
                "AskUserQuestion",
                "mcp__claude-artifacts__reply_comment",
                "mcp__claude-artifacts__reply_shared_comment"
            ])
        );
    }
}
