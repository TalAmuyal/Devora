# ADR-010: Sapphire UI Stack and Build

## Context

Sapphire (ADR-006) is the hyper-modern, hyper-optimized macOS build.
Besides the agent pane (ADR-009), it needs:

- a terminal;
- a prompt editor that keeps Neovim's editing model, so living in Neovim is no longer necessary;
- web pages (Slack threads, GitHub PRs) as tabs, splits or overlays;
- file and diff review;
- light/dark/system theming, with no user themes (see the decision);
- Vim-like ergonomics (ADR-004).

All of it sits over the shared core (ADR-007) and its state model (ADR-008).

## Decision

- **SwiftUI on macOS 27.0.1+, Apple Silicon only**
	- AppKit is used where SwiftUI falls short (Metal surfaces, precise key handling, the text grid).
	- Observation and Swift concurrency are used throughout.
	- There are no back-deploy shims.
	- The deployment target is temporarily lower than 27, so that the maintainer can run Sapphire on a Mac that can't upgrade yet.
		macOS 27 stays the supported and tested platform: CI builds and tests only on macOS 27, and nothing runs on the lower target except the maintainer's own local builds.
		An API newer than the target needs an availability check, or the target goes back to 27.
- **The core is bound through UniFFI, under three facade rules**
	- **Every exported function returns `Result`.**
		A Rust panic in a `Result`-returning export becomes a thrown Swift error, but in an infallible export it kills the app, even with `panic = "unwind"`.
	- **Events are pulled in batches.**
		Pulling keeps ordering and backpressure in Rust, where a foreign callback would stall the producer and need its own serial queue.
	- **Cancellation is explicit.**
		Cancelling a Swift `Task` does not reach the Rust future, so long-running calls are cancelled by another command or by a cancel token raced against the work.
- **One observable store on the main actor, folded once per display frame**
	- Views never call the core directly; they dispatch commands.
	- Events are buffered off the main actor and folded once per display frame, with at most one frame of latency.
		One main-actor hop per event falls seconds behind instead.
	- Only leaf views observe high-frequency state.
		A root view that reads streaming state re-evaluates the whole window on every fold.
- **The terminal is libghostty, through Ghostty's internal embedding API**
	- **It uses the internal API, which Ghostty documents as tailored to its own macOS app and not meant for external embedders.**
		It is chosen deliberately: it is complete and works today, with Ghostty's Metal renderer, the PTY, input encoding, scrollback read-back and config hot-reload.
	- **It is pinned and isolated.**
		Ghostty is pinned to one commit and built from source.
		One module is the only one that imports libghostty, so swapping the implementation doesn't touch the rest of Sapphire.
		`libghostty-vt`, Ghostty's sanctioned but still unstable embedding library with no renderer or PTY of its own, is the long-term path; it is re-evaluated periodically, along with version upgrades.
	- **libghostty owns the PTY and the child process.**
		Restoring a terminal therefore means relaunching in the saved cwd and re-displaying the saved text, until `libghostty-vt`'s snapshot API is an option.
	- **Sapphire generates libghostty's whole config, never loading the user's Ghostty config.**
		The host's chords are routed first (ADR-003).
- **The prompt editor is `nvim --embed`, drawn natively**
	- The RPC client, the grid model and rendering live in Swift, so redraws reach the renderer without an FFI hop.
		The core owns the spawn spec, draft persistence and the completion sources.
	- **It runs a config vendored in Sapphire, never the user's.**
		The vendored config is curated from the maintainer's own, and is isolated in Sapphire's own config, data and state directories, with its plugins pinned in the bundle.
		The user's config made the embedded editor fragile: a plugin manager and tree-sitter parsers under the user's data directory, plugins that act on startup (session restore, handing buffers to a parent Neovim through an inherited `$NVIM`), and messages that block on prompts.
	- **Sapphire draws the editor's grid, command line, popup menu and messages itself.**
		Drawing the messages is required rather than cosmetic: otherwise any burst of messages raises a press-enter prompt that blocks every RPC request.
		Multigrid is deferred; until then, plugins that draw their own floating windows render into the grid.
	- **Startup and shutdown assume Neovim can hang.**
		The host doesn't touch the buffer until the editor's config has finished, and dismisses blocking prompts meanwhile.
		Shutdown kills Neovim after a grace period, because one stuck at a prompt on its way out ignores both EOF and SIGTERM.
	- **Drafts survive a crash with their cursor and undo history.**
		The core keeps a draft's text; Neovim keeps its undo history and cursor together, in its own state directory under the draft's key, so the two always describe the same buffer.
		The prompt buffer never has a swap file, since a killed editor would leave an ATTENTION prompt behind.
	- `Ctrl-h/j/k/l` moves between Neovim windows first, and hands off to Sapphire's panes at the edge.
- **Web panes are `WKWebView`**, with a persistent per-profile data store.
- **The build is SwiftPM modules plus a generated app target**
	- All Swift code lives in SwiftPM modules, each pane kind a deep module with one view entry point.
	- A thin app target is generated by XcodeGen, and the `.xcodeproj` is gitignored.
	- The Rust core is a static library in an xcframework, with Swift bindings generated by `uniffi-bindgen` in library mode, from a bin target in the core so versions always match.
		All generated output is gitignored.
	- `mise` tasks drive Rust → bindings → generation → `xcodebuild` → notarization → DMG, without opening Xcode.
- **Signing uses the hardened runtime and no sandbox**
	- No `com.apple.security.cs.*` exceptions are needed: spawning `claude`, `nvim`, `zsh` and `git`, Metal, and `WKWebView` all work under the hardened runtime.
	- The `NS*UsageDescription` strings cover the privacy prompts that child processes trigger, since Sapphire becomes their responsible process.
- **The system's appearance, with no user themes**
	- Sapphire's colors come from the system: semantic colors and materials in native views, following the effective appearance (light or dark).
		Surfaces Sapphire draws itself follow the same appearance with native-looking colors.
	- There is no theme choice: one look per appearance keeps Sapphire simple, and a themed surface beside native controls reads as two apps in one window.
	- The one exception is the embedded Neovim editor, which keeps its own colorscheme and follows the appearance.
	- The terminals are a second exception. The user chooses among the terminal palettes Devora ships, each with a light and a dark variant that follows the appearance. Devora takes no custom or imported palettes, and nothing but the terminals draws from them.
	- Ember keeps its themes, and the core keeps loading them for Ember; Sapphire stops reading them as each surface moves to the system's colors.
- **Native controls first**
	- A surface that macOS has a control for uses that control: a sheet for a window-modal dialog, a popover for details anchored to a control, an alert for a confirmation, a menu for a dropdown.
		They look and behave as the platform's do, and they handle their own keys (Escape, Tab, Return).
	- Sapphire's own layers, which borrow ADR-003's routing model, are for what has no native form: full-window pages (the hubs, the User Guide, the Command Palette) and surfaces over a single tab (task-creation progress).
	- The key router stays: app-wide shortcuts still have to be handled before libghostty sees a key.
	- Besides the main window, which renders the core's one window state, Sapphire opens only Little Dev windows: small ordinary windows (not panels, which hide when the app deactivates), each showing one thing, kept in no state across launches.
	- Surfaces that are still built as layers move to native controls over time.

## Alternatives considered

- **A pure-Rust GPU UI (GPUI-style) or objc2 AppKit bindings.** Rejected: less native, and the newest macOS APIs arrive late.
- **SwiftTerm or `alacritty_terminal`.** Not chosen: libghostty is the fastest available and Metal-native, and covers everything Sapphire needs. SwiftTerm stays as a fallback that isn't needed.
- **`libghostty-vt` with Sapphire's own renderer.** Not now: it means building a renderer, font shaping and PTY integration, and its API isn't stable either. Revisit, especially once terminal restore is in scope.
- **Neovim in a terminal pane.** Rejected: no native popups or IME, and clumsy text handoff to the agent.
- **Running the user's own Neovim config in the embedded editor**, either copied under its own `NVIM_APPNAME` or sourced in place from a Sapphire-owned `-u` init. Rejected after the embedded-editor spike: a copy loses the plugin manager and parsers, which live under the data directory `NVIM_APPNAME` moves, and breaks configs that resolve their own path; sourcing in place works, but every user config brings its own startup hazards. A vendored config makes the editor predictable.
- **The Neovim RPC client and grid in the Rust core.** Rejected: an extra hop and an FFI-shaped redraw model for no gain.
- **Pure SwiftPM with a hand-rolled bundling script, or a checked-in `.xcodeproj`.** Rejected: the first means maintaining bundling and signing ourselves; the second is merge-hostile and painful for agents.
- **Foreign callbacks for events (a Rust-called Swift `EventSink`).** Rejected after the UniFFI spike: equally fast once batched, but a slow sink stalls the producer, ordering needs a hand-rolled serial queue, and Rust holds a strong reference that has to be cleared explicitly.
- **Folding every event, or every Rust-side batch, on the main actor.** Rejected after the UniFFI spike: one hop per event falls seconds behind at 10,000 events/s, and roughly 1 ms batches keep up but cost about 88% CPU.

## Consequences

- Building Sapphire requires Xcode with the macOS 27 SDK.
	CI needs a macOS 27 runner, hosted or self-hosted.
- Reaching the screen takes one to two frames of Core Animation's pipeline on top of the editor's own drawing, which no out-of-process editor avoids.
- Sapphire's prompt editor does not follow the user's own Neovim setup; changing its keys or plugins means changing the vendored config.
- Building libghostty needs a heavy extra toolchain (Zig, Xcode's Metal Toolchain, GNU gettext) and is slow, so CI caches it by the pinned commit.
- Each Ghostty upgrade is manual work until upgrades can be automated.
