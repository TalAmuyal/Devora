# AppShell

## Terminals and surfaces

- `Terminals` (in `AppShell`) holds the live terminals, keyed by the terminal id of each tab's pane: it makes one when a tab appears and drops it when the tab leaves the state, which frees the libghostty surface and ends its process.
	The terminal is at the bottom of its tab's stack at once, while its launch (the core's `terminalSpec`) loads; it runs once it has its launch and its view is in the window, when libghostty makes the surface and spawns the shell.
	What is typed into it before then (keys, the bridge's lines, a paste) waits in its `TerminalSession` and goes to the surface in order once it exists; the PTY holds it until the shell reads it, as in any terminal.
	Every tab's terminal stays in the view tree, so switching tabs keeps them running; a terminal whose process exits closes its tab, as in Ember.
	A tab creating its workspace has no terminal until the workspace exists (its session is `CreatingWorkspace`, which has no terminal spec).
- `Surfaces` (in `AppShell`) holds the key router and one layer stack per tab, with the tab's terminal as its bottom layer, under the progress page of a tab creating its workspace; the active tab's top layer has the keyboard focus unless a window surface is open.

## Appearance

`AppAppearance` applies the User Defaults' Appearance (ADR-010) to `NSApp.appearance`: none on Automatic, so that the app follows the system, or aqua or darkAqua. `RootView.init` applies it before the window first shows (SwiftUI builds the window's content as the app finishes launching), so a user on Dark with a light system sees no light frame, and again whenever `Store.appearance` changes. Its `effective` appearance, light or dark, follows `NSApp.effectiveAppearance` (KVO), a system switch on Automatic included; it is what the panes Sapphire draws itself are to read. The terminals follow it too, through `TerminalRuntime.apply` (`RootView`).

## Terminal colors

The terminals draw in the palette chosen in User Defaults (`terminal.palette`: Selenized, the default, Catppuccin or Gruvbox; `Store.terminalPalette`, read as the appearance is), its light or dark variant after the effective appearance (ADR-010's amendment of 2026-11-21). `TerminalPalette.Family` holds the three, each tuned so that every text color reads at 4.5:1 on its page (`TerminalPaletteTests`, which names the background roles it exempts). `TerminalRuntime.apply` hands both variants and the effective appearance to TerminalKit, which switches the terminals' colors. The bridge's state has `appearance`: the setting, the effective appearance and the system's.

## Global Pause

The title-bar toolbar and command palette dispatch `Command.setGlobalPaused` through Store.
`AppState.globalPaused` is the core's durable, per-install hold, folded from the ordinary state subscription.
While held, the toolbar shows "Pausing… (n of m)" until every agent's runtime has stopped, then "Paused" (`Store.pauseIndicator`), from the core's `RunningAgents`, which counts an agent whose tab was closed mid-turn until its runtime stops.
The pause status and the Pause/Resume toggle are separate toolbar items, each in its own capsule; clicking the status opens the pause progress (`PauseProgress.swift`, `Surfaces.showPauseProgress`), an opaque native popover anchored to it that lists each agent still running and why (a turn, a permission question, stopping), with Show, which hides it and activates the agent's tab.
The popover leaves the window, and so the agents' permission cards, usable; Escape or a click elsewhere only hides it.
A quit (Cmd+Q, the bridge's quit, a system logout, or closing the window, which `WindowCloseQuits` routes through the quit) waits while an agent runs a turn or waits for an answer, or while the hold is still stopping someone (`Store.quitMustWait`): it holds Devora, shows the same popover with Cancel Quit (the default; the hold stays) and Interrupt and Quit, and quits by itself once no runtime is live (`Surfaces.finishPendingQuit`), even with the popover hidden. The store calls it on every change of the running agents (`Store.runningAgentsChanged`), not a view's `onChange`: that runs only when SwiftUI next updates the view, coalesced, and missed the last change now and then, leaving the quit waiting.
The log says what a held quit waits for ("Quit held: waiting for Echo (waiting for your answer to a permission question)"), each change in it (an agent's activity changing, or its stopping), and when it goes on, so a quit that never finished can be read afterwards.
Interrupt and Quit stops the agents at once, as quitting used to; a quit with nothing working is immediate.
What went wrong while stopping (a forced kill after the grace period, a repo update still running) is shown in the popover, whose Quit then quits; nothing is swallowed.
The agents are stopped by then, so the problems are kept (`Surfaces.shutdownProblems`): the toolbar's status reads "Stopped" and reopens them, with their Quit, until the app quits.
The hold stays committed after a graceful quit, so the next launch starts held (ADR-013).
An agent tab shows Pausing… until its current turn ends and Paused afterward, using the paused emoji and matching accessibility description.
`AgentChat.globallyPaused` disables sending and exposes the resume hint while drafts keep their normal persistence.
The core also refuses sends during the hold.
Permission responses and Stop remain available for a draining turn.
The chat's Keep paused switch sets the core-owned, generation-scoped release choice without changing the held worker.
The typed `globallyHeld` and `keepPaused` chat projections control its availability and selection.
The choice survives a relaunch while globally paused and can be reversed before Devora resumes.
The initial restored snapshot carries the global hold before agent restore launches work.
After a restart, an agent's first launch sends it a notice to re-check its waits, shown as a system row ("Devora restarted: asked the agent to re-check its waits", "(resent)" when resent after a crash); see `project-core/crates/devora-agent-space/CLAUDE.md`.

## Dialog focus and keys

A modal dialog goes up through `Surfaces.pushModal` (its keys, focus ring, first focus, the user's dismissal, and the slot that holds its model while it's up), and one that loads first (its repos) through `openDialog`, so a held key opens one.
A dialog's focus and keys live in its model, with three shared pieces (`DialogFocus.swift`):
- `FocusRing` is the Tab order: the dialog's controls in the order they're drawn, skipping those that can't take the focus now (a disabled button, a field that isn't drawn), as a browser skips disabled controls.
- `DialogKeys.route` is Ember's keys: Escape cancels, Space presses the focused button and types in a field, and a plain key on a button is swallowed so that nothing beneath sees it; `q` and Tab go on to the stack.
	Enter either submits whatever has the focus (`.submit`: Add Repo, Clone Repo, New Task, the confirmation dialog) or presses the focused button (`.pressFocused`: New Agent, Repurpose, the profile form).
	A repo list's own keys go to its `RepoPicker` first.
- `.syncedFocus` keeps the model's focus and the view's `@FocusState` in step, for the dialogs, the profile form, the Settings cards, the palette's field and the Workspace Hub's filter. The model's focus reaches the view on the main actor's next turn, since a field made in the same update (a dialog a key opens, an input a choice reveals) never gets a focus it's given then; the view's reaches the model at once (`FocusSync`).

## Copying a value, and the Mac's state

`CopyableValue` (`CopyableValue.swift`) is a small tag for a value worth quoting elsewhere (a subscription's ID): on hover it shows a copy glyph and the pointing hand, and a click copies it through the environment's `Pasteboard` and hands its owner "Copied …" for a toast, which VoiceOver also announces (`CopyAction`). A test run copies into a pasteboard of its own (`TestBridge.pasteboard`, which the bridge reports), and the unit tests into a fake, so no test touches the user's clipboard.
`MacSystemMonitor` tells the core what macOS says of the Mac (`Store.watchSystem`, from the launch): online while `NWPathMonitor`'s path is satisfied, attended while it's awake, its screens are awake and its screen isn't locked. The lock is read at launch from the session dictionary and followed through the distributed `com.apple.screenIsLocked`/`screenIsUnlocked`, both undocumented. A test run doesn't start it: the bridge's `POST /test/system-state` says it instead.

## The message composer

`MessageComposer` (`Composer/`) is where the user writes a message to an agent: the agent chat's prompt, and every other place that is to take the same editor. It is AppKit's plain multi-line editor, sending on `ComposerKeys`' chords (Command+Return and Control+Return, and a bare Return with `agent.enter-sends`; never while input-method text is marked). Its owner holds a `ComposerFocus`, which focuses it and takes the keys its layer routes to it first, since AppKit takes Control+Return as a context menu before the editor sees it. The caller keeps the rest: what the text is stored as, the buttons around it and its size. Its interface (text, send, focus, keys) is what the embedded Neovim prompt editor (ADR-010) is to implement, inside the composer, so every composer gets it.
