# Changelog

All notable changes to Devora will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/).

Types of changes:
- `Added` for new features
- `Changed` for changes in existing functionality
- `Deprecated` for soon-to-be removed features
- `Removed` for now removed features
- `Fixed` for any bug fixes
- `Security` in case of vulnerabilities

## Unreleased

### Highlights

- Devora is now the **Devora Sapphire** app: nightly and stable releases ship it, and Ember is deprecated and no longer built or published

### Added

- Devora Sapphire's agent chats have a Plan widget, beside Context, showing where the account stands against its Claude plan's limits: the fullest window's share ("Plan 45%"), orange from 80 % and "Limit reached" in red. Its popover lists each window (5-hour, 7-day, per model) with a bar and when it resets, in your clock, and a window whose reset time has passed shows as reset. The limits are refreshed after each turn and shared by the agents logged in as the same account that report them. On a plan with no limit windows but extra usage (Claude Enterprise), the popover shows its state
- The Plan widget's popover shows what Devora's agents spent, today and this month, for the agent and for all the profile's agents, by Claude Code's own count of each session's cost (at API list prices, at your organization's prices, or estimated, as Claude Code priced it; never a bill). Where Claude Code reports no limit windows, the widget reads what the agent spent today. A resumed session's cost is counted once, and so is the history of a session Devora resumes before it ever counted it
- When Claude Code sends a message Devora doesn't recognize, Devora asks you, in the user inbox, to file a bug report, with a title and body to copy (the message's shape, its text left out) and the message as it came, for you alone; once per kind of problem while the app runs. The agent's chat shows it as a red system message, hidden with Messages only on, that opens to the message with a copy button
- Devora Sapphire's Workspace Hub shows each open agent's status beside its name, with the emoji its tab shows (working, waiting for you, idle, paused, failed)
- Devora Sapphire switches an agent to a Claude Code command that doesn't offer its model: the command card's Apply opens a sheet listing the models the command offers, and picking one switches the agent to both, restarting a running agent (its turn ends first); the sheet says when the pick doesn't take the agent's effort level, and going back to the previous command after a conversation couldn't be resumed takes the previous model back too
- Devora Sapphire's agents follow their profile: when its template, settings or knowledge bases change, each agent's instructions are rendered again (keeping the values you gave that agent), and the agent is asked to refresh its session so that it runs on them; the chat shows a change waiting, and a render that fails, above the prompt
- Devora Sapphire's agents can refresh their session (`refresh_session`): the agent writes a handoff, and a new session starts from it on its current instructions; Ask Session Refresh, in the Context popover, asks it to, and a green divider marks the cut in the transcript
- Devora Sapphire has prompt sections: an agent's intro and the sections after Devora's part of its instructions come from an inventory, global (in User Defaults) and per profile, of sections you write in Devora or files you keep (Devora reads a linked file and never writes to it); the Prompt Sections page writes, links, renames and removes them, the New Agent dialog and an agent's Instructions sheet (in its ⋯ menu) pick its intro and its sections in order, with their sizes and a warning over 8 KB, and an edit reaches every agent that uses the section; one that can't be read keeps its last text, and the agent's chat says so
- Devora Sapphire has knowledge bases: on a profile's Settings page, the Knowledge Bases card marks a repo of the profile or a folder as a place where your team keeps what every agent should know, with a one-line purpose and how to contribute; a new agent starts with a worktree of each repo base checked, and its instructions list each base it has (a repo base at its worktree, a folder at its path) with those two lines, and say that a lesson worth sharing goes there
- An agent can send you a suggestion through Devora Sapphire's inbox when something in its instructions, a CLAUDE.md or the code misled it: it is tagged "Suggestion" in the inbox and is otherwise a message like any other, and the compaction sweep asks for one as its optional last step
- Devora Sapphire has an inbox where your agents message you, a question or an FYI, across every profile: the toolbar button left of Pause shows how many are unread and opens the inbox tab, which lists each conversation with its profile, filters by Inbox, All or Archived and by profile, and shows the whole conversation with a reply bar under it; your reply reaches the agent, which reads it; a message that comes in while you read is marked New until you press Escape; archive, mark as unread and delete (which asks first) act on the whole conversation
- Devora Sapphire's inbox takes your own subscriptions, as your agents have: a pull request (its comments, reviews, pushes, CI, merge or close, as your own `gh` sees them), a command (each line it prints; it starts with its program's absolute path and runs in your home directory) or a timer, from the card on the inbox's empty pane; each reports into a conversation of its own, whose footer shows how it runs and removes it, and the card says when one needs your attention
- Devora Sapphire's inbox lets you start a conversation with an agent: New Message… in the empty pane, with To suggesting your agents across profiles (Tab fills in the top one) and an optional subject, Tab and Shift+Tab moving between the fields and the message; the agent is told, reads it and answers it as it does its own conversations
- Devora Sapphire's inbox lets you keep your place in a long conversation: a message's "⋯" (shown while the pointer is over it) has Mark “New” from Here, which marks it and what follows unread and moves the "New" divider above it; the conversation then opens there and stays unread, across a relaunch too, until you press Escape in it, and a message that arrives while it's open is kept under the divider the same way
- Devora Sapphire's inbox keeps what you're writing across a relaunch: each conversation's reply draft and the new message, which go when you send or discard them, and a conversation's draft when you delete it
- Devora Sapphire's inbox draws your agents' messages and your replies as Markdown, as the agent chat does (their links open only on the web), and the list's preview reads without the Markdown; a subscription's lines show as they came, with their web addresses clickable
- Devora Sapphire shows each agent's subscriptions and the notifications waiting for it: a tray in the agent's widget bar says what is queued (or how many subscriptions it has) and opens a popover with both lists, each subscription with its number (a click copies it), what it watches and how it runs; one failing while the Mac is online turns orange after 10 minutes, one Devora stopped is red, and failures while the Mac is offline, asleep or locked stay grey; Remove ends a subscription and tells the agent, with your message if you write one; the Workspace Hub shows the same summary for the selected agent
- Agents in Devora Sapphire can subscribe to a GitHub pull request with no script: Devora polls it through `gh` and tells the agent of new comments, reviews and review comments (not its own: what it posted with `gh`, or marked with `<!-- devora-agent:<name> -->`, so it still hears its user on a GitHub account they share), pushes, the CI result once CI has finished (again after a re-run that changes it), and the merge or close, which ends the subscription
- Agents in Devora Sapphire get a `submit_pr` tool: it does what `debi pr submit` does, in a worktree of the agent's space, and subscribes the agent to the pull request it opened
- An agent in Devora Sapphire can act on GitHub as an identity of its own, which only the user sets: a personal access token, or a GitHub App by its ID and private key (Devora mints its installation tokens), from a file or a keychain item, in a guided sheet from the New Agent dialog or the agent's More menu; its `gh` (now Devora's `debi gh`, which runs yours), its pushes, `submit_pr` and its subscriptions all act as it, and without one they act as the user
- `debi pr submit --no-assignee` doesn't assign the pull request to its author, which a GitHub App can't do
- Agents in Devora Sapphire can subscribe to notifications themselves, through tools Devora now serves them: a command Devora runs for the agent (each line it prints is a notification, so a watcher script plugs in as it is), a timer, and one-off subscriptions that end with the first success; subscriptions outlast restarts and run only while the agent runs (see the User Guide)
- The groundwork for agent notifications in Devora Sapphire: Devora can queue events for an agent and deliver them itself, as one prompt per batch, once the agent is idle (never mid-turn, and not while it is paused or held), shown in its chat as a row of their own; nothing sends an agent notifications yet
- Code blocks in Devora Sapphire's agent chat have a copy button: it shows at the block's top-right corner while the pointer is over the block, copies exactly the block's text, and is a checkmark for a moment after; with VoiceOver, each code block is a "Copy code block" action of its row
- Devora Sapphire's Settings Hub has a **Models** card, on User Defaults and on each profile, to describe the model IDs Devora doesn't know (`claude.models`) without editing the config by hand: a table of the described models with where each is written, and a sheet to add or edit one, which refuses an entry Devora couldn't read back and suggests the IDs Claude Code lists
- Models Claude Code offers under IDs Devora doesn't know (another provider's, or Claude's under a provider's own IDs) can be described in the config (`claude.models`, in the User Defaults or a profile): a name, a family and version that place the model in the list, and the names its replies carry, so Devora Sapphire's Model widget names the model and marks a mismatch only when another one answered; written by hand for now (see the User Guide)
- Devora Sapphire can change the Claude Code command of an existing agent: a new ⋯ menu at the left of the agent's widget bar has a Claude Code command card, which refuses a command the agent couldn't launch through and says why; the agent uses the new command from its next launch, with Restart Now in its chat, and if its conversation can't be resumed through it, the chat offers to revert to the previous command or to clear the conversation
- A **Claude Code command** in the Claude Launch Settings, globally or per profile: `ccc` (and `ccc --update`) and Devora Sapphire's agents run it in place of `claude`, so Claude Code can be started through a wrapper of yours; it is a command name on your login shell's `PATH` or a full path, and each agent keeps the command it was created with
- A program in a Devora Sapphire terminal that asks to be told of light/dark switches (mode 2031, as Neovim and Helix can) is told when the appearance switches, and a program that asks for the scheme gets the current one; new terminals still keep Devora's environment and their Default app in both appearances
- Devora Sapphire's agent chat shows a message the agent hasn't received yet: one sent while the agent works on a turn of its own waits for the agent's next step, in a dashed blue outline saying "Not yet received"; if the agent's session ends first, the outline turns red and says "Not delivered: send it again", which a relaunch still shows
- Devora Sapphire's agent chat has an Effort widget beside Model: it shows the agent's effort level and opens a menu of the levels its model takes; a pick applies from the next turn without restarting the agent (during a turn it shows in orange until the turn ends), and a paused agent uses it when it resumes
- Devora Sapphire's Model widget changes an agent's model: a click opens a searchable list of what Claude Code offers (its aliases, then every model ID), driven by the keyboard too; a running turn finishes on its model first, a paused agent uses the pick when it resumes, and the widget shows the pick in orange until the agent answers on it
- Devora Sapphire's agent chat shows when each message was sent: the time for today's, the date and time for older ones, and the full date and time on hover; messages from before this change show none
- Devora Sapphire shows which model an agent is actually using: a Model widget beside Context names the model its latest reply came from ("Pending" until one is known), marks a reply from a model the agent isn't set to with an orange glyph that explains it on hover, and the transcript adds one row where the replying model changes, with each reply's model in its hover title
- Devora Ember's Claude Launch Settings suggest the model IDs Claude Code offers on the Opus, Sonnet and Haiku tiers' Custom fields, newest first, each with its model's name; any other model ID still works
- Devora Sapphire suggests the models Claude Code offers: the New Agent dialog's model field (which starts at the latest Opus and requires a model) and a model tier's Custom field list them newest first, by name in the dialog and by name and ID for a tier; any other model name still works
- Devora Sapphire has an Appearance setting in User Defaults: Automatic (the system's, the default), Light or Dark, applied at once and from the first frame at launch. Native views (dialogs, hubs, settings, the toolbar and agent chats' controls) follow it today; the terminals stay dark, and the transcript and web panes don't follow it yet
- Devora Sapphire's Context widget opens a popover to compact an agent's conversation now, or set a compaction threshold for that agent only
- Ember has configurable background repository updates, a Run Repo Updates palette command and a persisted Global Pause control with a Paused hint.

- Sapphire can periodically update clean, detached parent clones across profiles, with User Defaults controls, a manual palette action and graceful Global Pause integration.
- Devora Sapphire's New Agent dialog chooses each agent's model (free text, `opus` by default) and effort (a slider from Claude Code's own default to max, starting at the effort set in the Settings Hub), kept for every launch; its fields have user-facing labels, and the agent's space path shows under its name
- After a restart, each Devora Sapphire agent with a conversation is told once, when it next launches, that Devora restarted its session and its background work (watchers, builds, CI waits, background shells and subagents) may have stopped, so that it re-establishes its waits; the transcript shows it as a system row, a draft stays a draft, and a notice cut short by a crash is resent
- Devora Sapphire has Global Pause in the title bar and command palette, holding agents after their current turn, preserving drafts and the hold across relaunch, with a shared core subscription for background integrations

- Debi has `repo list` and `repo add <repo> [--postfix <postfix>]` for profile-aware worktree management in workspaces and Agent Spaces, with streamed progress and Ctrl+C rollback

- Devora Sapphire's New Agent dialog shows a live preview of the agent's instructions beside the form, and an "Include coding instructions" switch (on by default) to keep or replace Claude Code's own system prompt; the built-in agent template now covers the space's path, memory and compaction, and `debi pr submit` / `debi pr close`
- Devora Sapphire's Settings Hub has an Agent card for compaction, template paths, multiline instructions and named template inputs at global and profile scopes, with a preview of saved instructions on each profile
- Devora Sapphire agent tabs have a streaming chat panel with durable drafts and scroll position, inline permission cards, multi-line input, Stop and pause-after-turn controls
- Devora Sapphire lists Agent Spaces in the Workspace Hub, as a kind of their own beside the workspace categories, for creating, opening and deleting them from a template-driven form, with status shown on each agent tab: `Ctrl+S` opens the hub on the agents (and shows them inside it, which it never closes), and `a` shows them from a workspace category
- Devora Sapphire can be built and installed from source with bundled tools, plugins, themes and User Guide through `mise run sapphire-install`, including separate suffixed installs
- Devora Sapphire supports stacked file previews and draggable dividers, with sizes restored after restart and minimum widths preserved in narrow windows
- Devora Sapphire previews static HTML in isolated panes, with scripts, external resources and navigation blocked
- Devora Sapphire opens durable Markdown/Mermaid preview panes through `debi preview`, with refresh, close and restore after restart
- Devora Sapphire opens a searchable Command Palette with Shift-Shift, including session, workspace, profile and Repurpose actions
- Devora Sapphire opens the themed User Guide with `F1`, even above dialogs, with Vim scrolling and Mermaid diagrams
- Devora Sapphire has a Health Hub, opened with `H` or the Workspace Hub menu, with dependency and configuration checks, copyable fixes and `r` to re-run
- The start of Devora Sapphire, the native macOS build (`project-sapphire/`): one window listing profiles and workspaces from the shared core and a libghostty login shell, built with `mise run -C project-sapphire build` over `devora-ffi`, the core's new UniFFI facade
- Architecture decision records ADR-006 to ADR-010 for Project Sapphire, the planned native macOS build, and the shared Rust core it will share with Ember
- `mise mac-install` accepts `-p/--path` to choose the install directory and `-s/--suffix` to install as `Devora Ember-<suffix>.app`, with the suffix also shown in the window title and as the app name in the menu bar, Dock, and Cmd+Tab
- `devora-state`, a core crate holding the tab and session model and the active profile as core-owned state, changed by named commands that emit typed events; nothing uses it yet, and Sapphire will render from it
- `devora-state` can persist to SQLite (`Store::open`), committing every command before its events go out so the tabs survive a restart or a crash, with a workspace creation left in progress restored as interrupted; nothing opens a persistent store yet
- CI builds and tests Devora Sapphire on GitHub's hosted macOS 27 runner (`xcode-27`), caching the GhosttyKit build
- A configurable PR title prefix (`pr.title-prefix`, per-profile with a global fallback) that `debi pr submit` prepends verbatim to the PR title, editable in the Settings Hub's Pull Requests card
- Devora Sapphire has tabs: its tab bar renders the core-owned tabs from `devora-state`, and each tab's terminal runs the core's terminal spec, a login shell for a new shell tab and the profile's `terminal.default-app` (such as `ccc`) for a workspace opened from the sidebar
- Acceptance tests for Devora Sapphire, run by `mise run -C project-sapphire test` and in CI: Gherkin scenarios that drive the app through a test-mode bridge, some of them shared with Ember (`acceptance/features/`), and XCUITests for real keyboard input and focus
- Devora Sapphire restores its tabs and the active tab after a quit, a crash or a `kill -9`, starting a fresh terminal in each; it keeps them in `~/Library/Application Support/Devora Sapphire/state.db` (per install suffix), tells a second instance that the state is in use, and offers to quit or start fresh (keeping the old state aside) when the state can't be opened; closing its window now quits it
- Devora Sapphire routes keys through Ember's layer system (ADR-003) and has Ember's tab and font-size shortcuts: `Ctrl+←/→` switch tabs, `Ctrl+Shift+←/→` move the active tab, `Ctrl+Shift+S` opens a shell, and `Ctrl+1/2/3`, `Ctrl+=` and `Ctrl+Shift+=`/`-` set the terminals' font size (now 15 by default, as in Ember)
- Devora Sapphire reports errors as Ember does (ADR-002): dismissible error banners above everything, with identical messages merged (×N), for every failing core call and every error the core reports, and a log file at `/tmp/devora-sapphire-<timestamp>.log` (its path printed to stderr) that also gets Rust panics
- Devora Sapphire has the Workspace Hub (`Ctrl+S`) in place of its sidebar: the profile's workspaces with their status dots, the Active/Inactive/All categories (`1`/`2`/`3`), a filter (`f`), Vim navigation, a detail panel whose per-repo statuses load progressively, opening a workspace in a new tab (`Enter`), refresh (`R`) and the shortcut cheatsheet (`?`); the core gains `workspace_status`, one workspace's repo statuses
- Devora Sapphire's Workspace Hub has Ember's operations: Remove Task (with a confirmation dialog, trapping Tab, when a repo has changes or is on a branch), Delete for inactive and invalid workspaces, Ember's profile dropdown and burger menu with "Save loading latencies"; Sapphire now opens on the Workspace Hub when it has no tabs to restore
- Devora Sapphire creates tasks as Ember does: the New Task dialog (`n` or "+ New Task" in the Workspace Hub, and Duplicate for an active workspace) hands the creation to a tab of its own, whose progress page shows the steps and the output, cancels on Esc or `q`, and shows a failure until it is closed; a creation the app stopped in the middle of comes back as interrupted
- Devora Sapphire has Ember's profile form and first-run welcome: with no profiles, the Workspace Hub shows the welcome card with the form and can't be closed, and the profile dropdown's "New Profile…" opens the form in a dialog; the form validates the root path 250 ms after typing (new, existing or invalid), has a "Browse…" folder picker, and creates or registers the profile
- Devora Sapphire remembers the selected profile across restarts, falling back to the first profile when it is no longer registered (Ember always starts on the first profile)
- Devora Sapphire has Ember's Add Repo and Clone Repo dialogs: "+ Clone Repo" in the New Task dialog clones a URL into the profile's `repos/` (with a live "Clones to:" hint), then lists and selects the clone, and the Workspace Hub's detail panel has "Add Repo" for an active workspace, adding a worktree of a repo (with an optional name postfix) to it; both stream their progress in the dialog and can be cancelled, which undoes the work
- Devora Sapphire has Ember's Settings Hub (`P`, "Manage Profiles…", "New Profile…" or the burger menu's "Settings" in the Workspace Hub): the profiles with their details, repos and Set Active / Clone Repo / Delete (refused while tabs use the profile), the inline New Profile form in place of the dialog, and the Terminal & Session, Pull Requests and Task Tracker cards at the User Defaults' and each profile's scope, with "Default" inheriting and showing the inherited value; the core gains `get_config_settings` and `set_config_setting` over a given global config
- Sapphire's Settings Hub now edits Claude launch settings at User Defaults and profile scope, and saves or clears the shared Asana API token from the Task Tracker card.
- Devora Sapphire loads each agent's memory core, its space's `memory/README.md`, into its context at every session start and after every compaction, so an agent no longer has to remember to read it. The core has a 4 KB budget: an agent whose core is over it is told to prune it, and when it is still over at the second compaction in a row, Devora tells you once in your inbox, with the core's path. A core over 8 KB loads only its first 8 KB, with a line saying where the rest is. New agents' default instructions describe the core
- Devora Sapphire's command subscriptions can be structured ("Structured output" in the subscribe form): each line the command prints is a JSON object with a `key`, a `body` and an optional `title`, and the lines with the same key go to a conversation of their own, named by the first one's title (or by the subscription's subject and the key). A line that isn't one goes to the subscription's own conversation, as it came, with a note saying why. Each of these conversations shows the subscription's status and Remove, and says it is structured

### Changed

- Web addresses written out (with `http://` or `https://`) in an agent's chat messages and in the user inbox are links, as `[text](url)` links and `<url>` already were; addresses in code stay text
- Devora Sapphire's agents no longer use Claude Code's worktree tools by default (helpers in their own git worktrees, and entering or leaving one), since a helper's worktree with changes was left in the repo's `.claude/worktrees` and nothing removed it; an agent that asks for one is told to run the helper without it, and Worktree tools, in Settings' Claude Code Tools card (global or per profile), turns them back on from an agent's next session
- Devora Sapphire's agents no longer use the Claude Code tools that work around Devora or whose output it doesn't show: scheduled prompts (CronCreate, CronDelete, CronList, ScheduleWakeup), which a relaunch, refresh or pause loses; listing other Claude sessions (ListAgents); remote triggers (RemoteTrigger); workflows (Workflow); and review findings (ReportFindings). The Claude Code Tools card in Settings (global or per profile) turns each back on from an agent's next session. AskUserQuestion is off with no switch, since Devora can't answer it and the agent was always told that you didn't
- The intro and custom sections set in Settings become prompt sections, linked from every agent that used them, at the first start after the upgrade, so no agent's instructions change; an older build no longer finds them, and a new agent starts with no intro and no sections
- Sapphire is now the Devora that nightly and stable releases ship (`Devora-Sapphire.dmg`)
- `install.sh` installs Devora Sapphire: the latest stable release, or the nightly with `--nightly`; until a stable release carries Sapphire, the stable install says so and points to `--nightly`; `--app sapphire` is still accepted
- A compaction due while a Devora Sapphire agent still runs on older instructions restarts the agent first, so that the compaction applies its current ones; its background commands and subagents end with the restart, as with a pause. A `/compact` you type takes the same path, with Devora's compaction instructions in place of your own
- New agents in Devora Sapphire get the second generation of the default instructions: an Intro of a few paragraphs after the first line (who the agent is, its team and its goals) in place of Role details and About you, a section on Devora's own tools (notifications, messages to you, pull requests), and submitting a pull request with Devora's `submit_pr` tool; the New Agent dialog and the Agent settings card show Intro, with a hint, and an intro you set before as role details and user details is shown as Intro, and replaced in that file when you save it; Extra details is gone
- Agents in Devora Sapphire no longer load the `detached-flow` plugin (the submit-pr skill and the `submit-pr`, `check-pr` and `close-pr` commands): they submit with Devora's `submit_pr` tool, and `debi pr` stays on their PATH; CCC keeps the plugin
- A Devora Sapphire agent with a GitHub identity can no longer fetch or push a repository its identity can't read or push to, which worked until now through your SSH key: its git now reaches github.com over HTTPS as the identity, a repository whose remote is SSH (`git@github.com:` or `ssh://git@github.com/`) included; your own git config's rules that send github.com to SSH still apply where they match (see the User Guide)
- Devora Sapphire's agents no longer dump their state to memory before a compaction: Devora asks for a short sweep instead (loose ends, and lessons not yet written where they belong), then compacts with instructions naming what the summary keeps, and asks nothing after it; the transcript says "Devora asks the agent for a short sweep, then compacts". Claude Code's own auto-memory is off for agents, so each has one memory, its space's `memory/`; a folder auto-memory already wrote under `~/.claude/projects/` is left in place and no longer read. New agents' default instructions describe where each kind of knowledge goes
- An agent's `submit_pr` in Devora Sapphire now ends by asking whether the pull request carries the `CLAUDE.md` or code comment updates for what the agent learned on it, saying that most need none
- Quitting Devora (Ember or Sapphire) while it creates a task, adds a repo to a workspace or clones one cancels that work and undoes it, waiting up to ten seconds, as it already did for an agent being created: a task being created no longer comes back after a relaunch as an "interrupted" failed tab, and a half-made worktree or clone is no longer left on disk. A cancel that lands just as an add or a clone finishes now undoes it too
- Devora Sapphire's chat switch now reads "Messages only": on (the default) hides tool calls, thinking and the session's notes, and off shows them; each agent keeps the view it had
- Devora Sapphire's permission cards ignore clicks on their buttons for half a second after the buttons come on screen (a new card, one scrolled into view, or one in a tab just switched to), so a click meant for something else can't allow a command that just appeared under the pointer; ⌘Y, ⌘N and ⌘⇧Y still answer at once
- Devora Sapphire opens an agent's tab even when Claude Code can't be found, and says why in its chat with Retry, where it used to refuse to open the agent; Retry looks the command up again, so installing it is enough
- Devora Sapphire shows an agent's failed launch in its chat only, just above the prompt with Retry, and no longer as an error banner too
- Devora Sapphire's compaction threshold goes from 10% to 90%, in the Agent card and an agent's Context popover: above 90% there's no room left for the agent to save its memory first; a threshold stored before (1% to 100%) keeps working, used as the nearest limit, and the card and popover say so
- Devora Ember now declares macOS 26 as its minimum: it installs and runs on macOS 26 or newer, and is built and tested on macOS 27
- Devora Sapphire's agent chat shows a turn the agent started itself (a background task reporting) as running, with its step and Stop, and keeps Send: a prompt sent then joins that turn
- The model fields (Devora Sapphire's New Agent dialog, and the Opus, Sonnet and Haiku tiers' Custom fields in both apps) list the models the same way: Claude Code's tiers first, each with the model it currently points to ("Opus (currently 5.5)"), then every model by its version, newest major version first and then by tier; Claude Code's `default` and `opusplan` are no longer offered there
- Devora Sapphire's agent chat reads as a conversation: your messages are blue bubbles on the right, the agent's replies are text on the page, and tool calls, thinking and the session's notes are grey one-line bubbles that open on a click, errors tinted red; an interrupted reply says so under it. While a turn runs, a spinner under the transcript names what the agent is doing ("Running Bash", "Waiting for your answer: Bash", "Thinking") and for how long ("1m 12s"), saying when the step is a subagent's ("Sub-agent is running Read"), which replaces the "Turn completed" row. A turn you stop, or a pause stops, says "Turn stopped" instead of "Turn ended with an error"
- Devora Sapphire's agent chat hides its system messages (tool calls, thinking and the session's notes) until you show them with the System messages toggle in the Widget Bar; each agent keeps its choice, and you stay on the row you were reading when they hide or show. Your messages, the replies, errors, permission requests and model changes always show
- Devora Sapphire's Markdown previews and User Guide are drawn in the system's colors and follow the Appearance setting, light or dark, and the accent color, live, keeping the reader's place; they no longer use the dark Catppuccin theme
- Devora Sapphire's terminals follow the Appearance setting, light or dark, live, and their default look changes from Catppuccin Macchiato to Selenized; User Defaults' Terminal colors (in Terminal & Session) switches between Selenized, Catppuccin and Gruvbox, each tuned to read in both.
- Devora Sapphire's agent transcript and its Mermaid diagrams are drawn in the system's colors and follow the Appearance setting, light or dark, and the accent color, instead of the dark Catppuccin theme; code blocks have a visible edge in both
- Devora no longer pins the Opus, Sonnet and Haiku tier models when you haven't set them, so Claude Code picks them: with the default `opusplan`, planning runs on Claude Code's current Opus, and execution moves from Opus 4.8 to Claude Code's current Sonnet, which may differ in cost and behavior. Models you set yourself stay as they are, and the outdated model suggestions are gone from the Claude Launch Settings
- Pausing a Devora Sapphire agent that has background work (a background shell or subagent) now stops that work cleanly through Claude Code first, so the agent exits by itself instead of being killed after the grace period; when it resumes, it's told exactly what was stopped, to re-establish what it still needs
- `debi pr submit` with nothing left to commit submits the commits already made on the detached HEAD, instead of failing with "Commit failed"; with no commits ahead of the default branch either, it says there's nothing to submit before creating a tracker task
- `debi pr submit` stages the whole working tree wherever in the repository it runs, not only the current directory and below
- Devora Sapphire's quit waits for agents to stop cleanly: while one is running a turn or waiting for an answer, quitting (or closing the window) holds Devora and shows who it waits for in a popover from the toolbar, with their questions still answerable, and quits by itself once they have stopped; "Cancel Quit" keeps the hold, and "Interrupt and Quit" cuts the work short. The toolbar shows "Pausing… (n of m)" until every agent has stopped, then "Paused", with the pause status and button evenly spaced, and what goes wrong while stopping is shown instead of ignored
- Devora Ember and Devora Sapphire are signed with a stable certificate, in releases and in source installs that have it, so macOS keeps their permissions (such as access to Documents) across updates, rebuilds and install suffixes instead of asking again
- Devora Sapphire's repo picker (New Agent, New Task and Add Repo) is a native Mac list, with checkboxes, the system selection highlight, one-line names truncated in the middle and a native "No Results" view; New Agent's list no longer overlaps the fields around it
- Sapphire chat puts native Pause controls and a reversible Keep paused switch in the Widget Bar, preserves the switch during held relaunches, replaces Send with Stop during a turn, and shows the agent name in its tab.

- Devora Sapphire's agent chat renders natively, in the theme's colors: faster to open and scroll and lighter on memory, with Mermaid diagrams drawn as images and permission rules written as sentences
- Devora Sapphire's agent chat has a compact Widget Bar below the prompt: a Context widget (the usage as a percentage and a ring that fills up to the compaction threshold, with the full numbers in its tooltip) and Send, whose tooltip carries the Enter hint
- Devora Sapphire has its own app icon: the Devora "D" in Catppuccin's sapphire, where Ember's is mauve
- Devora Sapphire's minimum macOS is temporarily 26.6, so it can run on Macs that can't upgrade to macOS 27 yet; it is still built and tested only on macOS 27
- App log timestamps are formatted in-process instead of spawning `date` for every line, preserving the local time and existing line and file-name formats
- ADR-010 (Sapphire UI stack and build) is accepted, recording the libghostty terminal decision: Ghostty's internal embedding API, pinned and isolated, with upgrades reviewed in #221
- ADR-010 records the embedded Neovim spike's findings: Sapphire's prompt editor runs a Neovim config vendored in Sapphire rather than the user's own
- `ccc` is now part of the Rust `debi` (`debi ccc`, still installed as `ccc`), replacing `ccc.sh` with identical behavior; the bundled `debi` runs it and passes every other command to the Go CLI, now bundled as `debi-go`
- Moved Ember's workspace, profile, settings, credential, theme, terminal-session, health-check and workspace-creation logic into a new shared Rust core (`project-core/`), organized into crates by concern, with no change in behavior
- Replaced the Judge permission hook with Judgess, a Rust rewrite built on a real shell parser
- Judgess now approves `git restore`, `git reset`, `git checkout`, `git stash`, `git push`, `bc`, `.venv/bin/pip list`, `WebSearch`, and `Read`/`Grep`/`Glob` inside `/tmp`
- Migrated Debi's `internal/credentials` spec into code comments and removed `docs/specs/credentials.md`
- Migrated Debi's `internal/crash` spec into code comments and removed `docs/specs/crash.md`
- Migrated Debi's `internal/process` spec into code comments and removed `docs/specs/process.md`
- Migrated Debi's `internal/cli` spec into code comments and removed `docs/specs/cli.md`
- Migrated Debi's `internal/config` spec into code comments and removed `docs/specs/config.md`
- Migrated Debi's remaining package specs into code comments and removed `docs/specs/`
- `debi health` shell completion now offers `--json` and `--profile-path`
- `submit_pr` refuses an argument it doesn't take, naming the ones it does, instead of ignoring it

### Deprecated

- Devora Ember is deprecated: it is no longer built or published, and its code stays in the repository until Devora has a native Linux build

### Removed

- The Workspace Hub's `P` and `H` keys, the profile dropdown's "Manage Profiles…" and the burger menu's "Health", and `Ctrl+=` as the font size reset: the Settings Hub opens from the burger menu's "Settings" or the Command Palette, the Health Hub from the Command Palette, and `Ctrl+2` resets the font size
- `install.sh`'s `--app ember` and `--ember`, which now fail saying Ember is no longer published
- `mise mac-install --dev` (use `--suffix dev` instead)
- `uv` is no longer bundled with Devora or required by `debi health`
- Removed the remnants of Devora OG (Kitty + Glimpse-TTY), including the `debi workspace-ui` command
- Removed the Crit integration (the plan-review overlay opened when Claude Code exits plan mode)
- Crit is no longer bundled with Devora
- `debi util` and its `json-validate`, `yaml-validate` and `toml-validate` commands
- `debi pr submit`'s `--blocked` (`-b`), `--auto-merge` and `--skip-tracker`, `debi pr close`'s `--skip-tracker`, and the agents' `submit_pr`'s `blocked`, `auto_merge` and `skip_tracker`: a draft pull request isn't auto-merged (`debi pr submit` no longer tries), otherwise the `pr.auto-merge` setting decides, and a configured tracker is always used, so `debi pr close` completes the task of a pull request closed without merging too

### Fixed

- An agent tab's status emoji no longer keeps spinning once the agent stops working: only the working cog turns, and the waiting, idle, paused and failed emoji stand still
- A conversation you open in Devora Sapphire's inbox now always scrolls to its "New" divider, or to its last message without one; now and then, mostly on a busy Mac, it opened at the top instead
- Devora Sapphire's agent chat no longer shows a compaction as your messages: the step Devora sends, `/compact`, the summary Claude Code writes and its "Compacted" note are system messages, hidden while system messages are; a conversation's earlier compactions stay as they were shown
- `debi pr close` with no input to answer its prompt for an open pull request (as in a script or an agent's shell) no longer reports a crash: it takes that as "no", says that `-y` (`--force`) closes without asking, and aborts
- Quitting Devora Sapphire no longer waits, while every core is busy (a big build), for the idle repository updater to stop; it waits only for an update under way
- `debi repo add` finds the agent space it runs in when the profile's `agent-spaces` is a symlink
- `debi repo add`, and task creation in the apps, no longer wait silently when git asks for a password or an SSH passphrase: they fail at once with git's error, as the background repository update already did; an SSH command of your own (`core.sshCommand`, `GIT_SSH_COMMAND` or `GIT_SSH`) is used as it is
- In Devora Sapphire, Tab skips a disabled button in the New Agent and Repurpose dialogs, as the profile form already did, and choosing Set on an Agent setting puts the cursor in the field it shows, as the other settings cards already did
- A quit Devora Sapphire held for an agent to stop now quits once the agent has stopped; now and then it went on waiting after the agent had stopped, until Interrupt and Quit
- A Devora Sapphire agent whose Claude Code exits before it is ready, or crashes and can't be recovered, shows that in its chat only, no longer as an error banner too, and says why: "Claude Code exited before it was ready: …" with Claude Code's own last line
- Devora Sapphire no longer raises an error banner for an agent whose space can't store its run (a rare database failure) when the agent's chat already says it, nor two banners for one such failure when the agent has no tab
- Devora Sapphire's Settings Hub no longer shifts a profile's or User Defaults' settings left, cutting them off at both edges, after a Custom choice in Claude Launch Settings at the window's default size: the profile list now starts at a set width, room for a 20-character name with "N repos" right-aligned, and the settings take the rest; its divider still drags the list wider, up to what the settings need
- A Devora Sapphire agent that works from its own background tasks (a watcher, a build it waits on) is now compacted when its context passes the threshold; before, only the end of a turn Devora sent was checked, so such an agent's context could fill up unnoticed
- A model Claude Code lists with a bracketed suffix, such as `opus[1m]` or `claude-fable-5-2[1m]` (the 1M-token context window), is read as a variant of its model: it appears in its tier's place in the model lists under Claude Code's own name for it, sorts with its model, and an agent set to it no longer shows every reply as coming from another model
- In Devora Sapphire's New Agent dialog, a field that gets the focus in a short window scrolls fully into view, with its note, instead of staying cut off at the form's edge; the repo list comes into view with its filter
- Devora Sapphire's agent chat draws a link in the user's own message in the bubble's text color, underlined; it was the accent blue, nearly invisible on the blue bubble
- Devora Sapphire's Compact Now, and the compaction at an agent's threshold, now work when the context is too full for the agent to save its memory first: Devora compacts anyway, says so in the transcript, and asks the agent to refresh its memory afterwards; if the compaction itself fails, the transcript says so and what to try
- Devora Sapphire's Model popover picks the model whose full ID you typed when you press Return, instead of the first model in the list
- Devora Sapphire's agent chat no longer empties a message you type right after sending the same text ("continue" twice, say): the app's word that the sent draft was cleared could arrive after you had typed it again
- Devora Sapphire's agent chat no longer adds three unknown rows for each message you send (Claude Code's reports of where the message is), which showed with the system messages
- Devora Sapphire no longer cuts an agent off when it is paused, or changes its model, while the agent works on a turn it started itself (a background task reporting): the pause and the model change wait for that turn's end, as they do for a turn you sent
- Quitting Devora no longer leaves a Claude Code process behind when it was still asking Claude Code which models it offers, and asking again while one such lookup runs shares it instead of starting another
- Devora Sapphire's agent transcript no longer shows Claude Code's retries after an overloaded model as rows of raw JSON, nor logs them as protocol drift; a reply Claude Code makes up after failing a turn changes no model
- A Devora Sapphire agent's Context widget and its compaction threshold count only the agent's own context: while a subagent ran, they showed the subagent's, which could drop the widget to a few percent and keep a compaction that was due from starting
- On a Mac in Dark, a new Devora Sapphire terminal lost Devora's environment, so `debi preview` failed in it ("only available inside a Devora terminal"), and a configured Default app wasn't started
- Quitting Devora Sapphire right after a Global Pause has stopped an agent no longer reports a bogus "session has stopped" problem or shows the agent as Stopped
- A Devora Sapphire agent's Claude Code left running by a Devora that crashed is stopped before the agent resumes, instead of both writing its session and forking the conversation; and stopping an agent by force now ends its background shells too, which used to keep running unheard from, and tells the agent at its next launch to re-establish its waits
- A Devora Sapphire agent's turn now ends only with its own result: a result Claude Code produces by itself (when background work finishes, or on resuming) no longer marks a running turn finished, starts compaction early or lets a pause stop the agent mid-turn
- A Devora Sapphire agent you paused stays paused across a restart, with or without a global pause, until you resume it; during a global pause, its Keep paused switch can now be turned off to resume it with the others
- Devora Sapphire's window title shows its real version instead of "0.1.0", and the install suffix of a side-by-side install, as Ember's does
- The health check (`debi health` and the Health Hub) no longer stalls for seconds without a network: mise's version check now runs offline, skipping mise's online check for a newer release
- Devora Ember's terminal no longer stops showing output when a preview pane opening beside it narrows it with the cursor on its bottom row (an xterm.js reflow bug, patched until a release fixes it)
- Devora Sapphire's agent transcript lays every row out at its measured height: rows no longer keep an outdated estimated height that is too tall or too short for their content, and VoiceOver no longer reports a row away from where it is drawn after the transcript scrolls itself to the bottom
- Config updates replace files atomically, so readers do not see partially written JSON

- Sapphire recovers interrupted workspace creations on restart, removing incomplete fresh workspaces and releasing reused workspaces while preserving completed or re-claimed workspaces

- A workspace opened from the Workspace Hub always uses its own profile's settings (Claude models and effort, default app, git shortcuts, `debi`'s profile); opening one right after switching profiles, before the hub had listed the new profile's workspaces, used the newly selected profile's
- Cancelling a task creation now stops a prepare-command at once even when it started other processes, rather than waiting for them to finish
- F1 now opens the User Guide in installed apps: it is read from the app bundle instead of the build machine's checkout (#223)
- A workspace terminal that falls back to a bare shell because the profile config can't be read logs a warning again
- Neovim now runs in Devora's terminals when Devora itself was launched from a Neovim terminal: the outer `$NVIM` and `$NVIM_LISTEN_ADDRESS` are no longer passed on
- The app's display name (`CFBundleDisplayName`) is now "Devora" instead of the internal "Devora-Ember"
- Permission-hook denials now reach the agent (Judge's denials were silently ignored by Claude Code)
- Commands chained with a newline or `&`, or hidden in a quoted `$(…)`, are no longer auto-approved
- The app now loads its bundled color theme (it previously looked for the theme at a build-machine path)
- `debi` shell completion now offers each spelling of a flag (e.g. `-p` and `--profile`) instead of a combined `-p, --profile` entry

## 2026-08-03.0

### Added

- Vim-style keyboard scrolling (`j`/`k`, `Ctrl+D`/`Ctrl+U`, `gg`/`G`) in the cheatsheet, the User Guide, and the Health Hub
- Settings Hub: Claude Code's start-up permission mode is now configurable (Devora's default remains `plan`)

### Changed

- Devora now starts Claude Code in "opusplan mode" by default; toggle it off from the Settings Hub's new On/Off control
- Renamed the Settings Hub's "Claude Models & Effort" card to "Claude Launch Settings"

### Fixed

- UI layers no longer leak keystrokes to the hidden layers beneath it
- Keyboard shortcuts (font size, `F1`, `ctrl + s`, `ctrl + shift + s`) no longer get swallowed in various edge cases
- "New Task" and "Add Repo" repo filters now hide non-matching rows as you type, instead of just focusing the first match
- `ccc` no longer passes a duplicate `--effort` to Claude Code when the user supplies `--effort` explicitly

## 2026-07-06.0

### Changed

- Judge now auto-approves the following: `col`, `git fetch`, `debi git fetch`, `debi git ls-files`, `debi git status`, `debi git ls-tree`

### Fixed

- The effort dropdown in the Settings Hub's "Claude Models & Effort" card opened clipped by its card (hidden beneath the next card), making the effort level unpickable; dropdown menus now escape any such clipping and flip upward when there is no room below

## 2026-07-05.0

### Added

- A Code-Cleanup Claude Code plugin with a `code-cleanup` skill that directs a post-task cleanup of the current changes - decluttering the code and removing redundant comments via dedicated passes
- [ADR-003: Ember Layer System (Stacked Pages & Pop-ups)](docs/adrs/ADR-003-ember-layer-system.md)
- Settings Hub: a text/model field now shows a Save button next to its input while it holds an unsaved value

### Changed

- Renamed the Ember Command Palette's "Manage Profiles" to "Settings / Manage Profiles" to make it clearer that it opens the Settings Hub
- **Breaking**: the 23 top-level Debi git shortcut commands (`debi gaa` … `debi gstash`) were renamed and moved to be under a new `git` namespace (`debi git add-all`, etc.)
	- If you installed shell completions, refresh them with `debi completion zsh > ~/.zsh/completions/_debi`
	- Repo-required subcommands (`gcom`, `grl`, `grom`, `gbdc`, `gri`, `gcl`) now print a friendly error when run outside a repository, instead of producing a crash log
	- `gst` at a workspace root now fans out plain `git status` per repo (and accepts git-status flags there); the aligned summary table moved to `gsum`
- Debi's git subcommands that need a repository (`gcom`, `grl`, `grom`, `gbdc`, `gri`, `gcl`) now print a friendly error when run outside one, instead of producing a crash log
- `gst` at a workspace root now fans out plain `git status` per repo (and accepts git-status flags there); the aligned summary table moved to `gsum`
- Debi's package rationale now lives in the code itself rather than separate specs; the `docs/specs/` files are a legacy reference being gradually migrated into the code
- Migrated Debi's `internal/git` spec into code comments and removed `docs/specs/git.md`; migrated the `shellinit` and `wsgit` specs the same way as part of the `debi git` rework
- The Settings Hub's Effort control is now a single segmented control listing every choice at once, replacing the two-step toggle plus level dropdown
- Refactor: Replaced the Overlay Manager with a new Layer Stack system ; see [ADR-003](docs/adrs/ADR-003-ember-layer-system.md) for details
	- Fixed a few edge cases by  migrating to the new design
- Refactor: Extracted the Settings Hub config cards' shared local-first editing engine (serialized writes, reload-after-write, reveal-input focus and drafts) into a single `settingsEditor` module, and moved the Claude Models & Effort card onto the shared card chrome and row styles
- Devora's recommended Haiku-tier default and model suggestion chips now point at `claude-sonnet-5` (previously `claude-sonnet-4-6`)
	- The Opus-tier suggestion list drops the superseded `claude-opus-4-7` in favor of `claude-fable-5`
	- Sonnet 5 and Fable 5 requires updating Claude Code to a version that supports them

### Fixed

- Settings Hub: a config card's segmented control no longer steals focus into an unrelated text input
- Settings Hub: switching a setting to `Custom`/`Set` (revealing its input) is no longer discarded when you then change another setting in the same card

### Removed

- `debi pr close` no longer refuses to run on a protected branch (`main`/`master`/`develop`) client-side; this is now expected to be enforced server-side (e.g. GitHub branch protection rules) — if you relied on the client-side check, verify your remote has equivalent protection configured

## 2026-06-29.0

### Added

- Added a **Settings** entry to the Workspace Hub's burger (☰) menu, which opens the Settings Hub
- The Settings Hub now edits all of Devora's settings and fully supports global vs per-profile scopes - so they no longer require hand-editing `config.json`

### Changed

- `debi preview <TAB>` now completes file paths
- Added `rg` to Judge's allowed commands list

### Removed

- Removed the `debi rename` command; session renaming is handled by the Command Palette's "Repurpose Current Session"

### Fixed

- Devora now honors a profile-level `prepare-command` when creating or adding to a workspace (it previously read only the global config)

## 2026-06-23.0

### Highlights

#### Markdown/HTML preview

Devora now has a built-in Markdown and HTML previewer, accessible via a new `debi preview` command.
Markdown previews render Mermaid diagrams.

Try it out with `debi preview path/to/file.md` or `debi preview path/to/file.html`.

#### New Palette commands

- `Clone repo into Profile`: clone a git repo into a profile's `repos/` directory from a pasted URL (GitHub HTTPS/SSH or repo-page URL)
- `Duplicate current session`: duplicate the current workspace session (worktrees (with their commits) and CLAUDE.md)
- `Close Current Session`: close the current workspace session/tab

#### Customizable Claude Code configuration

Both model and effort level are now configurable globally and per-profile, with a new "Claude Models & Effort" card in the Profile Manager.
This decouples Devora release from Claude model releases, allowing you to use newly released models without updating Devora.

### Added

- Added the ability to clone a git repo into a profile's `repos/` directory from a pasted URL (GitHub HTTPS/SSH or repo-page URL) — reachable from the Command Palette, the Workspace Hub's New Task form, and the Profile Manager
- Added a filter to the repo list (in the New Task form and the Add Repo dialog): type to narrow by name, with `↑/↓` to move and `Enter` to select/toggle
- Added the ability to duplicate a workspace using "Duplicate Current Session" (Command Palette) or the Workspace Hub's "Duplicate" button (next to "Open")
- Added a "Close Current Session" command to the Command Palette
- Added configurable Claude model tiers (Opus/Sonnet/Haiku) and effort level, editable per user and per profile in the Profile Manager (a "User Defaults" entry plus a per-profile "Claude Models & Effort" card). Each setting can be a value, None (let Claude Code use its own default), or unset (fall through profile → user → Devora default); models are free text, so a newly released model can be used without updating Devora
- Added an in-app **Health Hub** that checks Devora's dependencies, credentials, configs, etc. — reachable from the Command Palette and the Workspace Hub
- Added `debi preview [--stack] <file>` to render a Markdown or HTML file in a preview pane to the right of the terminal
	- Markdown previews render Mermaid code blocks as diagrams
	- Re-previewing the same file refreshes its pane
	- `--stack` opens an additional pane

### Changed

- The Command Palette now focuses its search field on open so you can type a filter immediately; `Esc` closes it and `↑/↓`/`Enter` navigate and run
- Moved the Workspace Hub's "Health" and "Save loading latencies" actions into a new burger (☰) menu to the right of the profile dropdown
- `debi health` now supports profile-by-path selection (a `--profile-path` flag and a `DEBI_PROFILE_PATH` env-var), and now honors `DEVORA_CONFIG_PATH`
- `debi health` gained a `--json` output mode
- Judge now allows `open` and `sed`, and abstains on `Write` calls
- `ccc` now treats its `CLAUDE_CODE_*` env-vars as defaults, respecting any pre-existing definitions in the environment instead of overriding them

### Removed

- Removed the `ccc --fable` flag; set the Opus/Sonnet model to `claude-fable-5` in the Claude config instead
- Removed the `debi add` command (and its OG add-repo TUI) as part of the Devora OG → Ember migration; use the "Add Repo to Workspace" Command Palette command instead
- Removed Kitty from `debi health` checks
- Removed the unused `review.open-mode` config key and the legacy OG Kitty/glimpse-tty path from the Crit wrapper; the published Ember build always opens Crit in its built-in overlay

## 2026-06-16.0

### Highlights

#### The Ember Project is GA

Ember is the codename for the UI rewrite of Devora using web technologies.

Ember brings:

- Native desktop app built with Tauri and xterm.js
- Refreshed and modern web-based UI
- Command Palette (Shift+Shift): a searchable list of actions with a filter box and `j`/`k` navigation
- HTML-based User Guide (F1)

### Added

- `--fable` flag for `ccc` that runs Claude Code on the Fable 5 model (`claude-fable-5`) for Opus and Sonnet (Haiku still uses Sonnet)

### Fixed

- `debi pr submit` now shows pre-commit hook output when a commit fails in non-verbose mode

### Changed

- `ccc` now defaults to the Opus 4.8 model (`claude-opus-4-8`) for Opus and Sonnet
- Reduce Claude effort level from "max" to "xhigh" for better response times
- Improved team-work skill: structured team roles, added planning interview phase, and delegation guidance
- Judge
	- Now recognizes any env-var prefix (`NAME=VALUE`) generically instead of requiring hardcoded entries
	- Declines `cargo` and `tsx` commands, directing to `mise` tasks
	- Evaluates `find -exec` commands by inspecting the executed command rather than blanket-deferring all `-exec` usage
- Updated 3rd-party dependencies:
	- UV v0.11.10 → v0.11.17
	- Crit v0.10.5 → v0.15.4

### Deprecated

- The `--ember` flag on the one-line installer (`install.sh`) is now a no-op (Devora is the Ember build). It is still accepted for backward compatibility.

### Removed

- Removed `glow` as a bundled dependency (replaced by `glimpse-tty`, which is now deprecated in favor of the built-in markdown renderer in the Ember UI)

### Fixed

- Judge no longer crashes on commands where all tokens are env-var assignments

## 2026-05-06.0

### Highlights

#### Crit integration

[Crit](https://crit.md/) is an app that provides a GitHub-like code review experience for Claude's plan, as well as local changes.
Most of the changes in this release are related to the Crit integration.

- Crit and glimpse-tty are now bundled as vendored dependencies
- Added `review.open-mode` config key to control how Crit review UI opens (tab, overlay, or browser)
	- Defaults to `tab`

#### `cmd+shift`-based Vim-style key-bindings

- Kitty split panes: `cmd+shift+\` (pipe - vertical split) and `cmd+shift+-` (dash horizontal)
	- New panes inherit the active pane's working directory
- `cmd+shift+h/j/k/l` moves focus
- `cmd+shift+w` closes a pane

### Added

- One-line `install.sh` installer: downloads the latest release, replaces any existing app, clears macOS quarantine, and installs shell completion
	- Pass `--nightly` for nightly builds
- `debi pr auto-merge` command and `pr.auto-merge` config key for controlling PR auto-merge at repo, profile, or global scope
	- `--auto-merge` and `-b`/`--blocked` flags on `debi pr submit` override for a single invocation
- `debi util yaml-validate` and `debi util toml-validate` validation commands
- `debi get-conf` command for reading config values from scripts
- Judge audit log: every decision is logged to `~/.claude/cc-judge-audit.jsonl` with decision trail and timing data
	- Queryable via `mise stats` in project-judge (not currently bundled with Devora, but available in the repo)

### Changed

- Workspace-level `debi gst` and `debi gcl`: when run at the workspace root, both commands now operate on all repos in parallel; `debi gst` prints per-repo summaries (branch, file counts, commits behind origin, PR status)
- Judge expanded coverage:
	- Auto-approves more safe commands (`command -v`, `bash -n`, `source .venv/bin/activate`, crit file reads)
	- Strips `timeout`/`time`/`watch` prefixes
	- Declines `node`/`bun`/`shellcheck` (directing to mise tasks)
- Claude Code now starts in plan mode by default (part of the Crit integration)
- Titlebar color is now `#181926` (Catppuccin Macchiato crust) for a consistent look across macOS themes
- Tab titles for Devora pages are now bracketed (`[Devora]`, `[Shell]`, `[Crit]`)
- Bootstrap and Kitty tab launchers now honor `$SHELL` instead of hardcoding `zsh`
- User Guide tab (F1) launches `glow` directly for faster startup
- Updated 3rd-party dependencies: UV v0.11.8→v0.11.10

### Fixed

- Race condition in Judge's JSON file writes — concurrent writes could corrupt data
- Missing comma in Judge's `git tag -l` approval rule

### Removed

- Top-level `debi submit`, `debi close`, and `debi check` aliases; use `debi pr submit`, `debi pr close`, and `debi pr check` instead

## 2026-04-21.0

### Added

- `debi pr` commands for a detached-HEAD PR workflow:
	- `debi pr submit` commits changes, creates a tracker task (if configured), pushes a feature branch, and opens a GitHub PR
	- `debi pr close` marks the tracker task complete (if configured), deletes the branch, and returns to detached HEAD on the default branch
	- `debi pr check` reports PR status, CI checks, and code reviews for the current branch
- `detached-flow` Claude Code plugin, bundled with Devora, providing `submit-pr`, `close-pr`, and `check-pr` shell aliases (wrapping the corresponding `debi pr` subcommands) and a `submit-pr` skill (both model and user-invocable)
- `team-work` Claude Code plugin skill for leading and coordinating a team of agents on a task (user-invocable only)
- Bundled Devora bootstrap now prepends each cc-plugin `bin/` directory to `PATH`, enabling plugins to ship first-class CLI commands alongside skills and hooks
- `ccc` now supports `update`, `-u`, and `--update` to update Claude Code via `claude --update`
- Settings page fields for configuring the workspace terminal app (`terminal.default-app`) at global and per-profile scope
- `debi health` improvements:
	- Version display
	- Config file status
	- `zsh` completion installation check (optional; fails under `--strict` if missing)
	- Task-tracker credential status (when a provider is configured)
	- Performs a two-stage credential check, distinguishing between missing tokens and authentication failures
	- `--profile <name>` flag for explicit profile selection (defaults to CWD-based resolution)
- User guide: sections for `ccc` command, Judge plugin, `debi` CLI, shell completions, and troubleshooting

### Changed

- Default workspace app is now `shell` (bare login/interactive shell) instead of `nvim`; existing configs with `"terminal.default-app": "nvim"` continue to work unchanged
	- Now configurable from the settings page
- `ccc` now sets Claude Code's effort level to "max" and uses `claude-opus-4-7` for Opus and Sonnet tasks

### Removed

- `debi`: removed hidden CLI aliases `w`, `a`, `r`
	- Use full command names (`workspace-ui`, `add`, `rename`)
	- Not needed anymore thanks to the shell completion feature

### Fixed

- Kitty launch command for shell sessions no longer wraps in `-c shell` (no shell-in-shell)
	- Triggered either by the `"shell"` sentinel or by supplying a value equal to `$SHELL`
- Main page (`debi workspace-ui`):
	- Repo rows no longer wrap or push the clean/dirty status off-screen when branch/worktree names are long
	- Long values are tail-truncated with `…`
	- Columns are separated by a double-cell gap for cleaner visual separation
	- Dirty status visibility by setting it to bold
- `debi` crash reports now echo the log content to stderr in addition to writing the log file
- User guide cheatsheet: includes all keyboard shortcuts and fixes mislabeled ctrl+1/2/3 description

## 2026-04-10.1

### Fixed

- Fix DMG file path in CD workflow smoke test and publish steps

## 2026-04-10.0

### Added

- CI/CD pipelines with automated nightly releases (`nightly-YYYY-MM-DD`), stable releases on `v*` tags, smoke tests, and changelog-extracted release notes
- 23 git shortcut commands for common workflows (`gaa`, `gb`, `gd`, `gl`, `gst`, and more)
- Version tracking displayed in the settings page
- `debi health` command for verifying Devora dependencies, with optional GitHub credential checking via `gh`
- Diagnostic error page when bundled tools are missing from PATH
- Shell completion scripts via `debi completion <bash|zsh|fish>`
- `-h`/`--help` flag support in the debi CLI
- Project documentation: MIT LICENSE, SECURITY.md, CONTRIBUTING.md, THIRD_PARTY_LICENSES.md, bundled third-party license files, and updated README with getting started guide and prerequisites

### Changed

- `debi health --strict` now treats credential failures as missing optional dependencies (exit code 1)
- DMG filename now includes the version (e.g., `Devora_2026-03-28.0.dmg`)

### Removed

- Legacy `cc-simple-statusline.sh` (superseded by Go binary in project-status-line)
- `jq` as an optional dependency from health check

### Fixed

- Launch failure caused by PATH manipulation in shell startup files overriding `debi` location
- Footer now stays attached to the bottom of the screen when content is short
