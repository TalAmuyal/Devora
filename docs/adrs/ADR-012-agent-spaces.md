# ADR-012: Agent Spaces

This builds on the agent runtime (ADR-009) and the state model (ADR-008).

## Context

Today a profile has `repos/` and `workspaces/`, and a workspace is a space for one task: the user runs Claude Code in it through `ccc`.
Sapphire's agentic part instead centers on persistent agents: an agent keeps its identity and conversation as it moves from task to task, and it keeps notes that survive the conversation's context limit.
ADR-009 decided how Devora drives Claude (one persistent `claude -p` stream-json process, with Judgess in-process).
This ADR decides what an agent is in Devora, where it lives, and how the user works with it.

## Decision

- **A new entity, the Agent Space: a directory owned by one persistent agent**
	- It lives at `<profile>/agent-spaces/<name>/`, beside `repos/` and `workspaces/`.
		It is a different Workspace: it has no task, no Active or Inactive status, and it doesn't appear in the Workspace Hub.
	- Its agent is created with it and has a name, a role, and a continues Claude session (a conversation).
		The agent moves from task to task in the same space and the same conversation.
	- `memory/`, in its root, is the agent's own persistent memory, which it organizes itself.
		- It has a small core file, kept within a size budget, which holds the agent's own standing rules and an index of the rest.
			Devora automatically puts the core in front of the agent when a session starts and after every compaction; the rest of the folder is read on demand.
		- The folder holds what is the agent's alone and has to outlive the conversation, while the conversation holds the state of the task in hand, and a compaction's summary carries it on.
	- Its own database, `.agent-space.db` in its root, holds the agent's identity, the session-creation values, etc.
		The history uses ADR-008's events model which lives with the space.
	- Agent Spaces are a Sapphire feature; Ember may adopt them later.
- **The agent's instructions are rendered from a reusable template, at creation and again whenever what they are rendered from changes**
	- The template is not a plain Markdown file: it has placeholders, filled from the launch spec, the profile config, and the creation form's values: the profile's config overrides the launch spec, and the form overrides both.
	- The space stores what the agent overrides, not a copy of the template or of the config. So a change to the template, to a value the agent doesn't override, or to the profile's knowledge bases re-renders the instructions of the agents that already exist.
	- A change reaches an agent when a session starts on it, since Claude Code resends the prompt a conversation started with until it is compacted. Devora tells the agent its instructions changed and asks it to end its session at a good stopping point (`refresh_session`). If it hasn't by the next compaction Devora or the user starts, Devora relaunches the CLI first, so that compaction applies the change; the relaunch ends the agent's background commands and subagents, as a pause does, and the restart notice tells the agent what it lost.
	- A change applies by itself: no approval, and no threshold by the size of the change.
	- The launch spec and the profile's agent defaults are editable in Sapphire's Settings Hub, as `ccc`'s settings are, as well as in the creation form.
- **The instructions' multi-line parts come from an inventory of prompt sections, global and per profile**
	- An agent's instructions are: its role, its intro, Devora's own part (the template), then an ordered list of sections. The intro is an entry too, or text written for that one agent alone.
	- A scope's inventory is its `sections/` folder (the global one beside the global config, a profile's at its root), one Markdown file per entry, named after it. An entry Devora stores is a regular file there; an entry the user keeps elsewhere is a symlink there to that file. So the folder is the whole inventory: it backs up, diffs and edits by hand, with no index to keep in step.
	- Devora edits only what it stores: a linked file is read, never written, since writing a file in a profile's clone would stop that clone's updates.
	- An entry's content goes into the instructions as written, its own heading included.
	- The agent keeps links to its entries, not their text, so an edit reaches it as any other change to what its instructions are rendered from. It also keeps the text each entry last rendered to, so an entry that is deleted, missing or unreadable leaves its instructions as they were, and the user is told.
- **An agent's space holds its sessions one after another**
	- `refresh_session` ends one and starts the next from a handoff the agent writes, as clearing the conversation does without one; the earlier transcript stays in the space's database.
- **Devora configures Claude itself, without relying on the user's configuration**
	- Everything a session needs (the instructions, the model, the effort level, the permission mode, the auto-compaction switch, the plugins, etc.) comes from the space's configuration.
		Devora doesn't rely on the user's shell environment, `~/.claude/settings.json` or `~/.claude/CLAUDE.md`.
	- Claude's own setting sources still load, so the user may add their own configuration, such as permission rules.
		For the keys Devora sets, Devora's values take precedence; this is verified against the pinned CLI.
	- Nothing is written into the space for Claude to read: no output style and no `CLAUDE.md`.
		The instructions and settings are passed on Claude's command line, for example as `--system-prompt` or `--append-system-prompt` text, `--agents` JSON with `--agent`, and `--settings` JSON, plus `--model` and `--effort`.
		The exact flags are chosen by testing them against the pinned CLI.
		`--bare` is not an option: it accepts only an API key, so it would break Claude subscriptions.
	- Claude Code's own auto-memory is switched off in Agent Spaces, so that an agent has one memory, the space's `memory/`.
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
- **Devora owns compaction, and compaction only compacts**
	- Devora watches the context usage the CLI reports.
		Near a threshold, it sends the agent one short sweep turn, and then compacts (`/compact`).
	- The sweep is not a save of the task's state.
		It asks the agent to finish or state its loose ends, and to put anything it learned and hasn't yet recorded where it belongs.
		It is worded against eagerness: "nothing to save" is the normal answer, and asking for lessons must not make an agent invent them.
	- The task's state is carried by the summary, not by a file: `/compact` is sent with instructions that name what the summary has to keep.
	- After a compaction, Devora supplies the memory core again and asks for nothing more, also when the CLI compacted on its own.
	- The CLI's own auto-compaction is turned off for these sessions, so that the two can't race; how it is turned off is verified against the pinned CLI.
	- A hand-off to a fresh session, as a better alternative to compaction, is left for later.
- **Delegation uses Claude's own sub-agents**
	- An agent delegates through Claude Code's built-in sub-agents in its own session.
		Agents delegating to other Agent Spaces belongs to the multi-agent design (Phase 5).
- **Claude only, with neutral naming**
	- Agent Spaces run Claude Code.
		Names in the code and the UI don't assume Claude where it costs nothing, so that Codex support can be a later milestone; it isn't guaranteed and may integrate less well.

## Alternatives considered

- **Agents in ordinary Workspaces.** Rejected: a workspace is per task and is created and removed with the task, while an agent persists across tasks.
- **A `CLAUDE.md` in the space, for the instructions.** Rejected: a file in the space would be read by any Claude Code run there, including `ccc` in its terminal.
- **A JSON file for the agent's identity.** Rejected: one SQLite database holds the identity, the settings and the history with transactions, and is crash-safe as ADR-008 requires.
- **Stopping the agent for good when its tab closes.** Rejected: closing a tab pauses, so the agent resumes where it left off.
- **Agents that keep running without a tab.** Deferred to later agent kinds; this one is a tab.
- **No permission UI, with every remaining question denied automatically.** Rejected: the user answers what Judgess and auto mode leave open.
- **Leaving memory to the agent alone.** Rejected: nothing would prompt the agent before a compaction, and reading its memory back would depend on it remembering to.
- **A state file the agent writes before each compaction and reads after it.**
	Rejected: it is a second copy of what the summary carries, it drifts from it, grows into a log, and reading it back spends the context the compaction just freed.
- **Instructions fixed at creation.** Rejected: a rule that changes for the team would never reach the agents that already exist.
- **Applying a change at once, by having Claude Code send the prompt afresh on every request.** Rejected: every change would cost each agent a cache write of its whole context.
- **Telling the agent what changed at once, in a turn with the diff.** Rejected: a rule change isn't urgent enough to be worth it; the agent works by the new text from its next session.
- **Claude Code's auto-memory as the agent's memory.**
	Rejected: it lives outside the space, so it wouldn't move, back up or be deleted with it.
	Its shape is what the core borrows: a small, capped, always-loaded index, with the rest read on demand.

## Consequences

- The core gains the Agent Space: creating and deleting it, its database, rendering its instructions, and pausing and resuming its agent.
- Sapphire gains the Agent Hub, the chat panel, inline permission cards and the plain prompt editor; the embedded Neovim editor follows as its own milestone.
- The profile config gains the template's inputs.
- Pausing on tab close means a long-running turn stops when its tab closes; the transcript records the interruption.
