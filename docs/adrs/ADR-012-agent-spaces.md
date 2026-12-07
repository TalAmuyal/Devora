# ADR-012: Agent Spaces

## Status

Accepted.
It builds on the agent runtime (ADR-009) and the state model (ADR-008).

## Date

2026-11-05, amended on 2026-12-07

## Context

Today a profile has `repos/` and `workspaces/`, and a workspace is a space for one task: the user runs Claude Code in it through `ccc`.
Sapphire's agentic part instead centres on persistent agents: an agent keeps its identity and conversation as it moves from task to task, and it keeps notes that survive the conversation's context limit.
ADR-009 decided how Devora drives Claude (one persistent `claude -p` stream-json process, with Judgess in-process).
This ADR decides what an agent is in Devora, where it lives, and how the user works with it.

## Decision

- **A new entity, the Agent Space: a directory owned by one persistent agent**
	- It lives at `<profile>/agent-spaces/<name>/`, beside `repos/` and `workspaces/`.
		It is not a Workspace: it has no task, no Active or Inactive status, and it doesn't appear in the Workspace Hub.
	- Its agent is created with it and has a name, a role and one Claude session (a conversation).
		The agent moves from task to task in the same space and the same conversation.
	- It starts with worktrees of some of the profile's repos, chosen at creation; the agent adds more as it needs them, following its instructions.
	- `memory/`, in its root, is the agent's own persistent memory, which it organizes itself.
		- Amended on 2026-12-07: it has a core, `memory/README.md`, of at most 4 KB, which holds the agent's own standing rules and a one-line index of the folder's other files.
			Devora puts the core in front of the agent when a session starts and after every compaction, so reading it doesn't depend on the agent remembering to; the rest of the folder is read on demand.
		- Devora checks the core's size.
			Over the budget, it tells the agent; if the core stays over through further compactions, it tells the user once, in the user's inbox.
		- The folder holds what is the agent's alone and has to outlive the conversation.
			The state of the task in hand is not written there: the conversation holds it, and a compaction's summary carries it on.
	- Its own SQLite database, `.agent-space.db` in its root, holds the agent's identity, the creation form's values, the Claude session ID and the agent's conversation history.
		The history uses ADR-008's events model, but lives with the space instead of in an app-wide `conversations.db`, so it moves, backs up and is deleted with the space.
	- Agent Spaces are a Sapphire feature; Ember may adopt them later.
- **The agent's instructions are rendered from a reusable template when the space is created**
	- The template is not a plain Markdown file: it has placeholders, filled from the launch spec, the profile config and the creation form's values, which can override the other two.
		It covers the agent's name and role, the user, the space and its repos, memory, an optional knowledge-base repo, version control and the working relationship, plus custom sections from the profile config.
	- The template can be customized per user and per agent.
		The rendered instructions are stored in the space's database and stay the agent's own: later changes to the profile or the template don't affect existing agents.
	- The launch spec and the profile's agent defaults are editable in Sapphire's Settings Hub, as `ccc`'s settings are, as well as in the creation form.
- **Devora configures Claude itself, without relying on the user's configuration**
	- Everything a session needs (the instructions, the model, the effort level, the permission mode, the auto-compaction switch, the plugins and the environment) comes from the space's configuration.
		Devora doesn't rely on the user's shell environment, `~/.claude/settings.json` or `~/.claude/CLAUDE.md`.
	- Claude's own setting sources still load, so the user may add their own configuration, such as permission rules.
		For the keys Devora sets, Devora's values take precedence; this is verified against the pinned CLI.
	- Nothing is written into the space for Claude to read: no output style and no `CLAUDE.md`.
		The instructions and settings are passed on Claude's command line, for example as `--system-prompt` or `--append-system-prompt` text (depending on whether Claude Code's own coding instructions are kept), `--agents` JSON with `--agent`, and `--settings` JSON, plus `--model` and `--effort`.
		The exact flags are chosen by testing them against the pinned CLI.
		`--bare` is not an option: it accepts only an API key, so it would break Claude subscriptions.
	- Amended on 2026-12-07: Claude Code's own auto-memory is switched off in Agent Spaces, through the settings Devora passes.
		An agent has one memory, the space's `memory/`.
		Until now Devora set neither switch, so whether an agent also had a second memory under `~/.claude/projects/` depended on the user's own settings, against the rule above.
- **An Agent Space's agent lives as a tab**
	- Opening its tab starts the agent, resuming its session (`--resume`) if it has one.
	- Closing the tab *pauses* the agent: a running turn is interrupted, the process stops, and everything is kept.
		Reopening the tab resumes the agent and restores its UI as far as possible: its panels, the transcript and its scroll position, and the unsent prompt.
	- Quitting the app pauses every agent, and a relaunch restores the open tabs (ADR-008) and resumes their agents.
	- Other kinds of agents, such as ones that run without a tab, may come later with their own lifecycle.
- **The UI**
	- The **Agent Hub** lists, creates and deletes Agent Spaces.
		It is a tab-covering overlay with the Workspace Hub's keyboard model.
		In Sapphire, `Ctrl+S` opens the Agent Hub, and `Ctrl+S` inside either hub switches to the other, as does a toggle in the hub's header; Ember keeps `Ctrl+S` for the Workspace Hub.
	- The **creation form** is built from the template's placeholders, so a custom template brings its own fields.
		The fields only the form fills (such as the name, the role and the initial repos) come first, then the fields pre-filled from the profile config and the launch spec.
		Editing a pre-filled field changes only this agent's rendering; a button beside the field can also save the value to its source, as editing it in the Settings Hub would.
		Values Devora derives (such as the space's path and its `memory/` path) are shown read-only.
	- An Agent Space's tab has a **chat panel** as its main panel.
		Terminal, preview, and web panels can be opened beside it for work beyond the chat.
	- The transcript renders through the shared web renderer that previews and the User Guide use, with a native renderer as the fallback if that proves better.
		Superseded by ADR-014: the transcript becomes native.
	- The prompt editor starts as a plain multi-line text box.
		An embedded Neovim editor (ADR-010) comes later as an alternative, and the plain editor remains a setting.
	- In the prompt editor, `Enter` and `Shift+Enter` insert a newline, and `⌘Enter` and `Ctrl+Enter` send.
		A setting makes plain `Enter` send as well, for users used to Claude Code.
- **Permissions: Judgess decides when it can, then the user or auto mode**
	- Agent Space sessions run in auto mode, with Judgess in-process in front of it (ADR-009).
	- Judgess's verdicts:
		- Approve allows the tool call, and Deny denies it with Judgess's redirect message.
		- Defer ("ask") escalates to the user directly: it forces the CLI to ask, even in auto mode.
		- An abstention escalates to auto mode, whose classifier decides without asking the user.
	- Judgess's verdicts show as non-actionable badges on tool calls.
	- A question the CLI asks (`can_use_tool`, from a Judgess Defer, or from an `ask` rule in the space's or the user's settings) shows as an inline card in the chat, answered from the keyboard (allow, deny, always allow with the CLI's suggested rule).
		A question the CLI withdraws (`control_cancel_request`) disappears.
- **Devora owns compaction, and compaction only compacts** (amended on 2026-12-07; this replaces "and saves memory before it")
	- Devora watches the context usage the CLI reports.
		Near a threshold, it sends the agent one short sweep turn, and then compacts (`/compact`).
	- The sweep is not a save.
		It asks the agent for three things:
		- loose ends: whatever was skipped or promised and isn't done is done now, or said, so that the summary carries it;
		- anything learned since the last compaction that isn't yet where it belongs (a rule, a lesson, a recipe) is put there now;
		- optionally, what in its instructions or in the code misled it, which goes to the user as an FYI in the user's inbox.
	- The sweep tells the agent not to write the state of its task to `memory/`, and not to be eager: every saved line costs each later reader, and "nothing to save" is the normal answer.
		Asking for lessons must not make an agent invent them.
	- `/compact` is sent with instructions that name what the summary has to keep: the task in hand with its state and next step, what the agent waits for and from whom, open pull requests and uncommitted work, and the user's recent instructions word for word.
	- After a compaction, Devora supplies the memory core again, and asks for nothing: there is no turn that refreshes `memory/`.
		That holds for a compaction the CLI triggered itself too (a `compact_boundary` Devora didn't ask for), which Devora still records.
	- When the context is too full for the sweep turn, Devora compacts without it.
	- The CLI's own auto-compaction is turned off for these sessions, so that the two can't race; how it is turned off is verified against the pinned CLI.
	- What this replaces: Devora asked the agent to save the task, its state, the decisions and the next steps to `memory/` before each compaction, and to read `memory/` again after it.
		That list is what the summary keeps anyway, so each agent's memory grew into an append-only log of states, too long to read back and with its current state in the last lines.
	- Verified against Claude Code 2.1.336, run as Devora runs it: the text after `/compact` reaches the summary; a `SessionStart` hook runs after a compaction Devora sent, and its output is in the next request; and either off switch for auto-memory works from the settings Devora passes.
		How Devora supplies the core (such a hook, or text of its own) is chosen by testing against the pinned CLI, and nothing is written into the space for it.
	- A hand-off to a fresh session, as a better alternative to compaction, is left for later.
- **Delegation uses Claude's own sub-agents**
	- An agent delegates through Claude Code's built-in sub-agents in its own session.
		Agents delegating to other Agent Spaces belongs to the multi-agent design (Phase 5).
- **Claude only, with neutral naming**
	- Agent Spaces run Claude Code.
		Names in the code and the UI don't assume Claude where it costs nothing, so that Codex support can be a later milestone; it isn't guaranteed and may integrate less well.

## Alternatives considered

- **Agents in ordinary Workspaces.** Rejected: a workspace is per task and is created and removed with the task, while an agent persists across tasks.
- **Re-rendering the instructions at every launch.** Rejected: an agent keeps the instructions it was created with, and changes to the profile or the template apply to new agents.
- **An output style, or a `CLAUDE.md` in the space, for the instructions.** Rejected: an output style isn't meant for this, and a file in the space would be read by any Claude Code run there, including `ccc` in its terminal.
- **A JSON file for the agent's identity.** Rejected: one SQLite database holds the identity, the settings and the history with transactions, and is crash-safe as ADR-008 requires.
- **History in the app-wide `conversations.db` (ADR-008).** Rejected for Agent Spaces: the history belongs to the agent, and keeping it in the space keeps the space self-contained.
- **Stopping the agent for good when its tab closes.** Rejected: closing a tab pauses, so the agent resumes where it left off.
- **Agents that keep running without a tab.** Deferred to later agent kinds; this one is a tab.
- **No permission UI, with every remaining question denied automatically.** Rejected: the user answers what Judgess and auto mode leave open.
- **Leaving memory to the agent alone.** Rejected: the CLI compacts on its own schedule, so an agent that hadn't saved would lose that context.
	Amended on 2026-12-07: what Devora takes on is the sweep before a compaction and the loading of the core, not a save of the task's state.
- **A state file the agent writes before each compaction and reads after it** (considered with the amendment of 2026-12-07).
	Rejected: it is a second copy of what the summary carries, it drifts from it, and reading it back spends the context the compaction just freed.
	What the summary keeps is steered by `/compact`'s instructions instead.
- **Claude Code's auto-memory as the agent's memory** (considered with the same amendment).
	Rejected: it lives under `~/.claude/projects/`, outside the space, so it wouldn't move, back up or be deleted with it, and it brings its own layout and instructions.
	Its shape is what the core borrows: a small capped index that is always loaded, files beside it read on demand, and a warning near the cap.
- **A dedicated memory tool, or saving on a calendar** (considered with the same amendment).
	Rejected: the agent already edits files, and what triggers a write is an event (a rule given, a lesson learned), named in its instructions, with the sweep as the net.

## Consequences

- The core gains the Agent Space: creating and deleting it, its database, rendering its instructions, and pausing and resuming its agent.
	Debi may later get commands for Agent Spaces, as it has for workspaces.
- Sapphire gains the Agent Hub, the chat panel, inline permission cards and the plain prompt editor; the embedded Neovim editor follows as its own milestone.
- The profile config gains the template's inputs: the role, details about the user, custom sections, and later the knowledge-base repo, all editable in the Settings Hub.
- Pausing on tab close means a long-running turn stops when its tab closes; the transcript records the interruption.
