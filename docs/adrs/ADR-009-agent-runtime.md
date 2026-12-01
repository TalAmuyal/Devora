# ADR-009: Agent Runtime (stream-json Claude with Judgess In-Process)

## Status

Accepted

## Date

2026-10-28, amended on 2026-12-01

## Context

Ember runs Claude Code as an interactive TUI (`ccc`) in a terminal pane.
Sapphire instead embeds agents and gives them a UI built for Devora's users.
Auto mode, Judgess (ADR-005), compaction and prompt caching must keep working.

The options were the raw CLI in headless mode, an Agent SDK sidecar process, or the Messages API directly.

Spike TalAmuyal/Devora#205 tested the raw CLI against Claude Code 2.1.312 ([report](https://github.com/TalAmuyal/Devora/issues/205#issuecomment-6478770773)).
It recorded protocol fixtures that seed the contract tests.

## Decision

- **One persistent `claude -p` process per agent session, driven over stdio**
	- Flags: `--input-format stream-json --output-format stream-json --verbose --include-partial-messages --permission-prompt-tool stdio`, plus the `LaunchSpec`'s plugins, model, effort and permission mode (ADR-007).
	- **Two channels on stdio:**
		- The conversation: user turns in; assistant, tool and result messages and token deltas out.
		- The control protocol: `control_request`/`control_response` in both directions, which the official SDKs use underneath.
			- Host to CLI: `initialize`, `interrupt`, `set_permission_mode`, `set_model`.
			- CLI to host: `can_use_tool`, `hook_callback`, `mcp_message` and `control_cancel_request`.
	- Compaction, caching, hooks and plugins stay inside the CLI.
		`/compact` is a user turn and is marked by a `compact_boundary` message. Mode changes, interrupts and `--resume` after a kill were all verified.
	- Claude is spawned with the user's login-shell environment, less the variables of other sessions: another Claude session's (such as `CLAUDECODE` and `CLAUDE_CODE_SESSION_ID`), Neovim's and a parent terminal's Devora variables.
		Otherwise a launcher running inside a Claude Code session leaks that session's identity, and the child reuses its session id.
		The rest stays, because the agent's tools run in the same environment and need what they need in a terminal, such as `SSH_AUTH_SOCK` for `git push` and the user's tokens.
		(Amended: the first decision kept only auth and proxy variables, which left an agent's tools without the user's environment.)
- **Judgess is linked in-process as a `PreToolUse` hook callback**
	- Sapphire registers it in `initialize`; the plugin is left out of Sapphire's sessions, so nothing is judged twice.
	- Approve maps to `allow`, Deny to `deny` with the redirect message, and Defer to `ask` (which forces a prompt even in auto mode). An abstention returns nothing, so the CLI's own flow decides.
	- It runs before both the native prompt and auto mode's classifier, with no race.
	- The user's own settings `deny`/`ask` rules still win over an `allow`.
	- A decision costs 40–96 µs, and an approval skips auto mode's ~0.5 s classification.
- **Devora serves tools to its agents in-process** (amended on 2026-12-01)
	- Each agent session declares one tool server that lives in the core ("devora"): named at launch (`--mcp-config`, type `sdk`) and in `initialize` (`sdkMcpServers`), and answered over `mcp_message`, the control request listed above. The session worker answers the handshake and the tool list; a call goes to the agent's space, which owns what the tools act on.
	- The tools are Devora's own and few: they exist for what only Devora can do for an agent (the first are the agent's notification subscriptions), never to replace a tool Claude Code has.
	- Judgess judges a call, through the same hook: a subscription's command as it would judge a Bash call of that command, and the calls that run nothing (a timer, listing, unsubscribing) it approves. What it leaves alone goes to the CLI's permission flow, in auto mode its classifier; a question to the user about one of these tools offers no "always allow", since the rule the CLI suggests is the whole tool. What is judged is the call: the command then runs with nobody judging each run, for as long as the agent runs.
	- The CLI defers a server's tools by default, showing the agent only their names until it searches for one. Devora's are marked to load with their descriptions (`anthropic/alwaysLoad`), and the server's handshake carries instructions saying what the tools are for, which the CLI gives the agent as the server's own. Devora's system prompt stays out of it.
	- The CLI lists a session's tools to its sub-agents too, and can't be told not to; it marks a sub-agent's call for the hook, which refuses it where the tool is the main agent's to use.
	- The pinned-CLI suite asserts how the CLI takes the server, names its tools (`mcp__devora__<tool>`), gives the agent the server's instructions and a tool marked to load, sends on a call the hook allowed in the mode agents launch in, suggests the whole tool as the rule to always allow it, and marks a sub-agent's call.
- **Native prompts come only from `can_use_tool`**
	- It carries the reason, a suggested "always allow" rule and the `tool_use_id`.
	- A prompt is dropped when the CLI sends `control_cancel_request`.
- **Agent processes live and die with the UI.**
	Crash recovery respawns with `--resume <session-id>`, and the transcript renders from the core's own history (ADR-008) while it does.
- **The protocol is isolated**
	- All parsing sits in one `protocol` module, with contract tests over recorded fixtures.
	- Unknown messages pass through as `Raw` instead of failing.
	- A minimum CLI version (2.1.312 for now) is checked by `debi health`.
	- Acceptance tests run against a Fake Claude backend (ADR-001).

## Alternatives considered

- **Agent SDK sidecar (TypeScript or Python).** Rejected: it bundles a runtime for a typed wrapper over the same CLI protocol.
- **The Messages API directly.** Rejected: it would reimplement tools, hooks, plugins, compaction, caching and auto mode.
- **A `debi` command for Devora's own tools** (considered with the amendment of 2026-12-01), which the agent would run from its shell, reaching the core over the app's local port. Rejected: the agent's shell would have to hold a way into the app, and the call would look like a shell command, not like what it does.
- **Judgess as the plugin's `PermissionRequest` hook, or as an in-process `PermissionRequest` callback.** Rejected: that hook fires only when a prompt is raised, so it races the prompt in manual mode and never fires in auto mode. TalAmuyal/Devora#213 tracks moving the plugin itself to `PreToolUse`.
- **Judgess answering `can_use_tool`.** Rejected: `can_use_tool` is never sent in auto mode.
- **A scrubbed environment (auth and proxy only), or one with extra variables listed per profile.** Rejected: the agent's tools would fail where they work in the user's terminal, starting with `git push` over SSH, and a list would grow one failure at a time.
- **Long-lived agents in a daemon, detachable from the UI.** Rejected for now: it is simpler to tie agents to the UI. A detach project can host the same in-process crates later.

## Consequences

- The control protocol is a contract between the CLI and its SDKs rather than a documented public API, so CLI upgrades re-record fixtures and rerun the contract tests.
- A Judgess rules fix reaches Sapphire through a Sapphire build.
	Release builds must keep `panic = "unwind"`, so a Judgess panic stays an abstention.
- The `initialize` response (slash commands, agents, models, effort levels) feeds `/` completion and the model and effort pickers.
- `mcp_message` lets the core serve Devora tools to agents in-process, which multi-agent work can build on.
