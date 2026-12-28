//! Claude Code's built-in tools that a launch turns on or off by group (`ToolGroup`), and those Devora's agents never
//! use (`ALWAYS_DENIED`).
//!
//! A tool is turned off by a deny rule in the inline settings, which takes it out of the tools the agent is offered,
//! deferred or not. The list is a deny list: a tool it doesn't name stays as Claude Code has it, and a rule for a tool
//! that isn't offered is harmless, so tools only some accounts get are named too. A user's own deny rules load as well,
//! and win: a group that is on doesn't bring back a tool they deny.
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

/// Tools an agent may do without: most work against what Devora does around its agents (its clean-up, its subscriptions,
/// its inbox and pause, this machine), or have an output Devora doesn't show. Which are on by default is the settings'
/// (`devora-config`'s `CONFIG_FIELDS`).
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
    /// A plan for the user to approve, which Devora can't show.
    PlanMode,
    /// Watches a command from the Claude process, which a relaunch, a refresh or a pause ends.
    Monitor,
    NotebookEditing,
    DesignSync,
    /// Widgets for a host UI to draw, which Devora doesn't.
    InlineWidgets,
    /// The bundled skill that adds allow rules to the project's `.claude/settings.json`.
    FewerPermissionPrompts,
    /// How an agent continues a helper it started. It may also reach other Claude sessions, which nothing here refuses:
    /// the setting for that (`crossSessionInbound`) couldn't be seen to work (December 2026, Claude Code 2.1.330).
    HelperMessages,
    /// The task list, and reading or stopping what runs in the background.
    Tasks,
}

impl ToolGroup {
    pub const ALL: [Self; 14] = [
        Self::Worktrees,
        Self::ScheduledPrompts,
        Self::OtherSessions,
        Self::RemoteTriggers,
        Self::Workflows,
        Self::ReviewFindings,
        Self::PlanMode,
        Self::Monitor,
        Self::NotebookEditing,
        Self::DesignSync,
        Self::InlineWidgets,
        Self::FewerPermissionPrompts,
        Self::HelperMessages,
        Self::Tasks,
    ];

    /// The deny rules that turn it off; worktree isolation takes more (`super::worktrees`).
    pub fn tools(self) -> &'static [&'static str] {
        match self {
            Self::Worktrees => &["EnterWorktree", "ExitWorktree"],
            Self::ScheduledPrompts => &["CronCreate", "CronDelete", "CronList", "ScheduleWakeup"],
            Self::OtherSessions => &["ListAgents"],
            Self::RemoteTriggers => &["RemoteTrigger"],
            Self::Workflows => &["Workflow"],
            Self::ReviewFindings => &["ReportFindings"],
            Self::PlanMode => &["EnterPlanMode", "ExitPlanMode"],
            Self::Monitor => &["Monitor"],
            Self::NotebookEditing => &["NotebookEdit"],
            Self::DesignSync => &["DesignSync"],
            Self::InlineWidgets => &["mcp__visualize__show_widget"],
            // Refuses the skill's use; Claude Code still lists it to the agent.
            Self::FewerPermissionPrompts => &["Skill(fewer-permission-prompts)"],
            Self::HelperMessages => &["SendMessage"],
            Self::Tasks => &[
                "TaskCreate",
                "TaskGet",
                "TaskList",
                "TaskOutput",
                "TaskStop",
                "TaskUpdate",
            ],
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
