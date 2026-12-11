//! Claude Code's worktree tools, off for a session unless `SessionOptions::worktree_tools` turns them on: a helper's
//! worktree with changes is left under the repo's `.claude/worktrees/`, and nothing removes it.
//!
//! Off is three layers, since no one of them covers every path to a worktree:
//! - `EnterWorktree` and `ExitWorktree` are denied, which takes them out of the tools the agent is offered;
//! - an `Agent` call with `isolation: "worktree"` is refused before it runs, with a reason that tells the agent what to
//!   do instead (`refusal`);
//! - every worktree creation is refused (`WORKTREE_CREATE`), which also covers an agent type whose own definition asks
//!   for isolation, as its call carries no `isolation`.
use serde_json::{json, Map, Value};

/// The callback that answers the CLI's `WorktreeCreate` hook when the tools are off.
pub(super) const WORKTREE_CREATE: &str = "devora-worktree-create";

const DENIED_TOOLS: [&str; 2] = ["EnterWorktree", "ExitWorktree"];

const REFUSED: &str = "Worktree isolation is off for Devora's agents: run the agent without `isolation`. \
     The user can turn it on in Devora's Settings › Agent › Worktree tools (`agent.worktree-tools`).";

/// Adds the deny rules of the worktree tools to `settings`, beside any the caller has.
pub(super) fn deny_tools(settings: &mut Map<String, Value>) -> Result<(), String> {
    let deny = settings
        .entry("permissions")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("settings.permissions must be a JSON object")?
        .entry("deny")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or("settings.permissions.deny must be a JSON array")?;
    deny.extend(DENIED_TOOLS.map(Value::from));
    Ok(())
}

/// The PreToolUse hook's refusal of an `Agent` call that asks for worktree isolation; None for any other call.
pub(super) fn refusal(input: &Value) -> Option<Value> {
    (input["tool_name"] == "Agent" && input["tool_input"]["isolation"] == "worktree").then(|| {
        json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse", "permissionDecision": "deny",
            "permissionDecisionReason": REFUSED,
        }})
    })
}

/// The `WorktreeCreate` hook's answer, which refuses the creation by giving no worktree path.
/// The agent then reads the CLI's own "hook succeeded but returned no worktree path", which looks like a broken hook,
/// and not `REFUSED`: as of Claude Code 2.1.330 no answer of a callback carries a reason to the agent (an empty one,
/// `decision: "block"` with a `reason`, `continue: false` with a `stopReason`, and a control error all read the same),
/// so this layer is only the backstop of `refusal`, which does carry it.
pub(super) fn creation_refused() -> Value {
    json!({})
}
