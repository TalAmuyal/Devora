# ADR-012: Agent Spaces

This builds on the agent runtime (ADR-009) and the state model (ADR-008).

## Context

Today a profile has `repos/` and `workspaces/`, and a workspace is a space for one task: the user runs Claude Code in it through `ccc`.
Sapphire's agentic part instead centers on persistent agents: an agent keeps its identity and conversation as it moves from task to task, and it keeps notes that survive the conversation's context limit.
ADR-009 decided how Devora drives Claude (one persistent `claude -p` stream-json process, with Judgess in-process).
This ADR decides what an agent is in Devora, where it lives, and how the user works with it.

## Decision

- **A new entity, the Agent Space: a directory owned by one persistent agent**
	- It lives under its profile, at `<profile>/agent-spaces/<name>/`, beside `repos/` and `workspaces/`.
		It is not a Workspace: it has no task and no Active or Inactive status.
	- Its agent is created with it and has a name, a role, and a continuous Claude session (a conversation).
		The agent moves from task to task in the same space and the same conversation.
	- `memory/`, in its root, is the agent's own persistent memory, which it organizes itself.
		- It has a small core file, kept within a size budget, which holds the agent's own standing rules and an index of the rest.
			Devora puts the core in front of the agent when a session starts and after every compaction; the rest of the folder is read on demand.
		- The folder holds what is the agent's alone and has to outlive the conversation, while the conversation holds the state of the task in hand, and a compaction's summary carries it on.
	- Its own database, in its root, holds the agent's identity and settings.
		The history uses ADR-008's events model which lives with the space.
	- Agent Spaces are a Sapphire feature; Ember may adopt them later.
- **The agent's instructions are rendered from the template it uses, at creation and again whenever what they are rendered from changes**
	- A template is an ordered list of prompt sections. It may extend another template, and then it is that template's sections followed by its own.
	- The space stores which template the agent uses and what it overrides, not a copy of them. So a change to the template, its base, its sections, a value the agent doesn't override, or the profile's knowledge bases re-renders the agents that already exist.
	- A change reaches an agent when a session starts on it, since Claude Code resends the prompt a conversation started with until it is compacted. Devora tells the agent its instructions changed and asks it to end its session at a good stopping point. If it hasn't by the next compaction, Devora restarts the agent first, so that the compaction applies the change; the restart ends the agent's background commands and subagents, as a pause does.
	- A change applies by itself: no approval, and no threshold by the size of the change.
- **Sections and templates come from inventories: built in, global and per profile**
	- The built-in ones ship with the app and are read-only. A release changes them, never a user's own.
	- A user makes a template by copying one (a fixed list) or extending one (it follows its base).
	- A scope's inventory is a folder per kind, one file per entry: a regular file for an entry Devora stores, a symlink to the file for an entry the user keeps elsewhere. So the folder is the whole inventory: it backs up, diffs and edits by hand, with no index to keep in step.
	- Devora edits only what it stores: a linked file is read, never written, since writing a file in a profile's clone would stop that clone's updates.
	- An agent links to its template, which refers to its base and sections by name, so an edit to any of them reaches the agent as any other change to what its instructions are rendered from. It also keeps the text each section last rendered to, so a section that is deleted, missing or unreadable leaves its instructions as they were, and the user is told.
	- A section or template in use can't be removed.
- **An agent's space holds its sessions one after another**
	- A session ends and the next starts from a handoff the agent writes, as clearing the conversation does without one; the earlier transcript is kept.
- **Devora configures Claude itself, without relying on the user's configuration**
	- Everything a session needs comes from the space's configuration.
		Devora doesn't rely on the user's shell environment, `~/.claude/settings.json` or `~/.claude/CLAUDE.md`.
	- What a launch of Claude Code is made of (the command, its arguments and its environment) is its launch spec.
		An agent's session and a terminal's ccc build theirs from one shared resolution of the settings they have in common, and each adds only what it alone needs.
	- Claude's own setting sources still load, so the user may add their own configuration, such as permission rules.
		For the keys Devora sets, Devora's values take precedence.
	- Nothing is written into the space for Claude to read: no output style and no `CLAUDE.md`.
		`--bare` is not an option: it accepts only an API key, so it would break Claude subscriptions.
	- Claude Code's own auto-memory is switched off in Agent Spaces, so that an agent has one memory, the space's `memory/`.
- **An Agent Space's agent lives as a tab**
	- Opening its tab starts the agent, resuming its session if it has one.
	- Closing the tab *pauses* the agent: a running turn is interrupted, the process stops, and everything is kept.
		Reopening the tab resumes the agent where it left off.
	- Quitting the app pauses every agent, and a relaunch restores the open tabs (ADR-008) and resumes their agents.
- **The UI**
	- The **creation form** picks a template; its fields come from the placeholders of the template's sections.
	- An Agent Space's tab has a **chat panel** as its main panel.
		Terminal, preview, and web panels can be opened beside it for work beyond the chat.
	- The prompt editor starts as a plain multi-line text box.
		An embedded Neovim editor (ADR-010) comes later as an alternative, and the plain editor remains a setting.
- **Permissions: Judgess decides when it can, then the user or auto mode**
	- Agent Space sessions run in auto mode, with Judgess in-process in front of it (ADR-009).
	- Judgess's verdicts:
		- Defer ("ask") escalates to the user directly: it forces the CLI to ask, even in auto mode.
		- An abstention escalates to auto mode, whose classifier decides without asking the user.
	- A question the CLI asks (from a Judgess Defer, or from an `ask` rule in the space's or the user's settings) shows as an inline card in the chat, for the user to answer.
- **Devora owns compaction, and compaction only compacts**
	- Near a threshold, Devora sends the agent one short sweep turn, and then compacts.
	- The sweep is not a save of the task's state.
		It asks the agent to finish or state its loose ends, and to put anything it learned and hasn't yet recorded where it belongs.
		It is worded against eagerness: "nothing to save" is the normal answer, and asking for lessons must not make an agent invent them.
	- The task's state is carried by the summary, not by a file.
	- After a compaction, Devora supplies the memory core again and asks for nothing more, also when the CLI compacted on its own.
	- The CLI's own auto-compaction is turned off for these sessions, so that the two can't race.
- **Delegation uses Claude's own sub-agents**
	- An agent delegates through Claude Code's built-in sub-agents in its own session.
		Agents delegating to other Agent Spaces is left to the multi-agent design.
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
- **A template as prose, with the agent's own sections added at one place.** Replaced (it was the first version): an agent's instructions were split between the two, and a set of sections couldn't be reused.
- **Instructions fixed at creation.** Rejected: a rule that changes for the team would never reach the agents that already exist.
- **Applying a change at once, by having Claude Code send the prompt afresh on every request.** Rejected: every change would cost each agent a cache write of its whole context.
- **Telling the agent what changed at once, in a turn with the diff.** Rejected: a rule change isn't urgent enough to be worth it; the agent works by the new text from its next session.
- **Claude Code's auto-memory as the agent's memory.**
	Rejected: it lives outside the space, so it wouldn't move, back up or be deleted with it.
	Its shape is what the core borrows: a small, capped, always-loaded index, with the rest read on demand.

## Consequences

- Pausing on tab close means a long-running turn stops when its tab closes; the transcript records the interruption.
