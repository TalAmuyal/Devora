# Agent Hub

The Agent Spaces of the selected profile (ADR-012, `Sources/AppShell/AgentHub/`), on a page layer over the whole window, with the Workspace Hub's keyboard model.

- `Ctrl+S` (`Surfaces.hubShortcut`) opens it when no other window surface is open; inside either hub it switches to the other, as the Agents | Workspaces toggle in both headers does (`HubSwitcher`), except while the Workspace Hub shows the first-run welcome.
	The Command Palette's "Agent Hub" opens it too.
- `AgentHubModel` loads the profiles, then lists the spaces (`Store.listAgentSpaces`); invalid ones (an interrupted creation, an unreadable database) show their error and can only be deleted.
	Its keys: `j`/`k` and the arrows move, Enter opens, `n` creates, `d` deletes (with a confirmation; the core pauses an open agent at once and closes its tab first, its draft kept), `R` lists again.
	The list scrolls to its cursor, as the Workspace Hub's does (`CursorScrollView`).
- The New Agent dialog (`NewAgentDialogModel`) is a modal over the hub: the name, with the space's path under it, the template's fields (listed again as the name and repos change), the initial repos (the profile's repo knowledge bases start checked, and a line under them says which knowledge bases the instructions list: `basesLine`), the model and the effort.
	Fields show user-facing labels (`AgentFieldLabel`) with their `{{placeholder}}` and source beneath; `agent.name` and `space.path` aren't listed, as the Name field and the path under it show them.
	Editing a pre-filled field changes only this agent; its Save button writes the value to its source (`save_agent_field`: the global config for a global value, otherwise the profile).
	The model is free text, required, starting at `opus` (the latest Opus), with the models Claude Code offers as its suggestions menu once they arrive (`ModelSuggestions`, below); the effort is a stepped slider from "Claude Code default" (no `--effort`) to max, starting at the effort the user set for the profile or in User Defaults (`agent_model_defaults`).
	Both are stored with the agent and used for every launch.
	"Include coding instructions" (on by default) appends the instructions to Claude Code's system prompt, keeping its coding instructions; off, they replace it.
	"GitHub identity" (Set…, once there's a name) opens the GitHub identity sheet for the agent to be created; what it saves goes into the creation form, and the dialog owns the keychain items its sheet stored (`PastedGitHubSecrets`).
	The Preview beside the form shows the instructions as creation would render them (`agent_creation_preview`), or why it would fail, updated as the form changes.
	In a short window the form scrolls: a field given the focus (Tab, a click, the dialog's own focus moves) scrolls only as far as it, its label and its note need to be fully in view, the repo filter with its list, which also comes back into view when ↑ or ↓ moves the cursor (`.id` on each block, `scrollTo` with no anchor or animation of ours).
	Create shows the creation's progress (`Store.startAgentCreation`, an `AgentCreationRun`) in the dialog's place, cancellable; once created, the agent opens in its tab and the hub closes.
- The GitHub identity sheet (`GitHubIdentitySheet.swift`) is opened by the New Agent dialog and an agent's More menu; its rules are all the core's (`devora-agent-space`'s `github_identity.rs`).
- Opening an agent (`Store.openAgentSpace`) asks the core for the launch (`resolve_agent_launch`, the user's login shell), then `open_agent_space`, which opens its tab or activates the one it has.
	A launch resumes the agents of restored tabs in the background (`restore_agent_spaces`), and quitting stops every agent first (`AppTermination.pauseAgents`, from `applicationShouldTerminate`, which first cancels the task creations, add-repos and clones in flight and waits up to ten seconds for them to undo their work), after waiting for those still working (Global Pause).
- The detail of the focused agent shows its subscriptions' and queue's summary (`AgentInboxLine`, the core's `inbox_summary_line`, orange when some need attention), read once when it's shown, which publishes it, and kept fresh by `ChatEvent::Inbox` after that; the list itself is unchanged.
- An agent's tab shows its status emoji (`AgentStatusEmoji`: ⚙️ working, turning slowly unless Reduce Motion is on or the window inactive, ❓ waiting for the user, 💤 idle, ⏸️ pausing, ⚠️ failed), folded off the main actor from the core's chat events into `Store.agentStatuses`.
	Its tab's stack holds `AgentChatPanel`, with the native transcript (`Packages/TranscriptKit`) above the message composer (`MessageComposer`).

## Model suggestions

`Store.modelSuggestions` asks the core for the models Claude Code offers a profile and wraps them in `ModelSuggestions`, the one object every model field takes (the New Agent dialog, the Claude card's tiers, an agent's Model widget): it orders, labels and narrows them, and the views only draw it (`modelSuggestions(_:showsModelIDs:)`, SwiftUI's native `textInputSuggestions` menu).
Its rows, their order and the narrowing are the core's, the same in Ember (`devora_agent::models::ModelList::sections`, `ModelSections::narrowed`), in two sections, "Aliases" and "Model IDs", each under its label with the menu's separator between them; neither shows what the core ignores (`models::IGNORED`).
The New Agent field starts as `opus`, the latest Opus by definition, whatever the profile's default model; a model is required (Create is disabled, and the note says so, while the field is empty).
The field works at once and takes any name: without suggestions it is a plain text field, and the note under the New Agent field never calls a value wrong.
