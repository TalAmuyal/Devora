# Agent Hub

The Agent Spaces of the selected profile (ADR-012, `Sources/AppShell/AgentHub/`), on a page layer over the whole window, with the Workspace Hub's keyboard model.

- `Ctrl+S` (`Surfaces.hubShortcut`) opens it when no other window surface is open; inside either hub it switches to the other, as the Agents | Workspaces toggle in both headers does (`HubSwitcher`), except while the Workspace Hub shows the first-run welcome.
	The Command Palette's "Agent Hub" opens it too.
- `AgentHubModel` loads the profiles, then lists the spaces (`Store.listAgentSpaces`); invalid ones (an interrupted creation, an unreadable database) show their error and can only be deleted.
	Its keys: `j`/`k` and the arrows move, Enter opens, `n` creates, `d` deletes (with a confirmation; the core pauses an open agent at once and closes its tab first, its draft kept), `R` lists again.
	The list scrolls to its cursor, as the Workspace Hub's does (`CursorScrollView`).
- The New Agent dialog (`NewAgentDialogModel`) is a modal over the hub: the name, with the space's path under it, the template's fields (`agent_creation_fields`: the ones only the form fills, then the pre-filled ones with their source, then the derived ones, read-only, listed again as the name and repos change), the initial repos, the model and the effort.
	Fields show user-facing labels (`AgentFieldLabel`) with their `{{placeholder}}` and source beneath; `agent.name` and `space.path` aren't listed, as the Name field and the path under it show them.
	Editing a pre-filled field changes only this agent; its Save button writes the value to its source (`save_agent_field`: the global config for a global value, otherwise the profile).
	The model is free text, required, starting at `opus` (the latest Opus), with the models Claude Code offers as its suggestions menu once they arrive (`ModelSuggestions`, below); the effort is a stepped slider from "Claude Code default" (no `--effort`) to max, starting at the effort the user set for the profile or in User Defaults (`agent_model_defaults`).
	Both are stored with the agent and used for every launch.
	"Include coding instructions" (on by default) appends the instructions to Claude Code's system prompt, keeping its coding instructions; off, they replace it.
	"GitHub identity" (Set…, once there's a name) opens the GitHub identity sheet for the agent to be created; what it saves goes into the creation form. The dialog holds the keychain items its sheet stored (`PastedGitHubSecrets`) and, when its layer goes however it goes (`onCleanup`), removes those no agent uses: the one the agent was created with stays, as does the one a failed creation named, since a failure whose cleanup failed too leaves a space naming it.
	The Preview beside the form shows the instructions as creation would render them (`agent_creation_preview`), or why it would fail, updated as the form changes.
	In a short window the form scrolls: a field given the focus (Tab, a click, the dialog's own focus moves) scrolls only as far as it, its label and its note need to be fully in view, the repo filter with its list, which also comes back into view when ↑ or ↓ moves the cursor (`.id` on each block, `scrollTo` with no anchor or animation of ours).
	Create shows the creation's progress (`Store.createAgentSpace`) in the dialog's place, cancellable; once created, the agent opens in its tab and the hub closes.
- The GitHub identity sheet (`GitHubIdentitySheet.swift`), in numbered steps: who the agent acts as on GitHub (you, a token, or a GitHub App, each with its guide), the App's ID, where the secret is (a file, or a keychain item; a pasted secret goes at once into a new item of its own, `store_github_secret`, the agent's name with a random suffix, so it never replaces another; the secure field is cleared and only the item is kept), and Check (`check_github_identity`). Save stores what is still pasted first, then goes through the core's read of the secret (`check_github_secret`) and shows its refusal; the rules are all the core's (`devora-agent-space`'s `github_identity.rs`). Its opener owns the items it stored (`PastedGitHubSecrets`): an agent's chat removes those not saved when the sheet closes, so the item in force stays until Save. A native sheet, a window of its own, so Return saves and Escape cancels there, past the layer router. The New Agent dialog and an agent's More menu (`Chat/CLAUDE.md`) open it; the bridge's `POST /test/github-identity` drives the open one, and the state's `githubIdentitySheet` reports it.
- Opening an agent (`Store.openAgentSpace`) asks the core for the launch (`resolve_agent_launch`, the user's login shell), then `open_agent_space`, which opens its tab or activates the one it has.
	A launch resumes the agents of restored tabs in the background (`restore_agent_spaces`), and quitting stops every agent first (`AppTermination.pauseAgents`, from `applicationShouldTerminate`), after waiting for those still working (Global Pause, in `../CLAUDE.md`).
- The detail of the focused agent shows its subscriptions' and queue's summary (`AgentInboxLine`, the core's `inbox_summary_line`, orange when some need attention), read once when it's shown, which publishes it, and kept fresh by `ChatEvent::Inbox` after that; the list itself is unchanged.
- An agent's tab shows its status emoji (`AgentStatusEmoji`: ⚙️ working, turning slowly unless Reduce Motion is on or the window inactive, ❓ waiting for the user, 💤 idle, ⏸️ pausing, ⚠️ failed), folded off the main actor from the core's chat events into `Store.agentStatuses`.
	Its tab's stack holds `AgentChatPanel`, with the native transcript (`Packages/TranscriptKit/CLAUDE.md`) above an AppKit plain multi-line editor.

## Model suggestions

`Store.modelSuggestions` asks the core for the models Claude Code offers a profile (`agent_model_options`, cached by the core, so only a cold call waits for the CLI) and wraps them in `ModelSuggestions`, the one object every model field takes (the New Agent dialog, the Claude card's tiers, an agent's Model widget): it orders, labels and narrows them, and the views only draw it (`modelSuggestions(_:showsModelIDs:)`, SwiftUI's native `textInputSuggestions` menu).
Its rows and their order are the core's, the same in Ember (`devora_agent::models::ModelList::sections`), in two sections, each under its label with the menu's separator between them:
"Aliases", the tiers Claude Code's aliases name, each as "Opus (currently 5.5)" (picking one stores the alias, which follows Claude Code to newer models), a tier Devora doesn't know first; then "Model IDs", every model once by its version, the current ones included, by major version, tier, then version (picking one pins it).
Neither shows what the core ignores (`models::IGNORED`: Claude Code's `default` and `opusplan`, which agents don't offer).
An agent's model is offered both sections; a tier, which is what an alias resolves to, only "Model IDs".
Typing narrows the rows by the core's one rule (`ModelSections::narrowed`, the FFI's `narrow_models`): a tier by its own name ("son" finds Sonnet, not "Haiku (currently Sonnet 5.5)"), a model by its name or ID; a value already picked shows every row.
The menu is as wide as its field: in the New Agent dialog's narrow column a row shows only its label; a tier field's row has its name on the left and its full ID on the right, in a monospaced column as wide as the longest ID (`showsModelIDs`).
The New Agent field starts as `opus`, the latest Opus by definition, whatever the profile's default model; a model is required (Create is disabled, and the note says so, while the field is empty).
The field works at once and takes any name: no suggestions (none yet, or Claude Code couldn't be asked, a warning in the log, never a banner; a test run that names no fake CLI, `DEVORA_TEST_CLAUDE_PROGRAM`, doesn't ask at all, so a test never runs the user's own `claude`) leave it a plain text field, and the note under the New Agent field never calls a value wrong.

## Agent chat

The chat panel, its widget bar and what a failed launch shows are in `Chat/CLAUDE.md`.
