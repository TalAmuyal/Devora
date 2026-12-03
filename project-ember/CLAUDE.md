## Acceptance Testing

The acceptance tests' philosophy, conventions, fixtures and cassettes are in `tests/CLAUDE.md`.

## UI Conventions

### Keyboard navigation

- `q` should always close/dismiss the current layer — same as `Escape`. This is a vim-style convention that applies globally across the Ember UI.
- When an input field is focused, `q` is just `q`, and `Escape` should unfocus the input rather than closing the page.
- Exception: the Command Palette is type-first — its search field is focused on open, so `Esc` closes it directly (single press) and `q` is a literal search character (it does not close the palette).
- Pages and panels should document their keyboard shortcuts in a legend at the bottom of the page.

### Layer system

Every stacked UI surface must be pushed as a layer, using one of the presets in `src/ui/layers/presets.ts` — never given its own global key listener or ad-hoc focus handling, and never a hand-picked `z-index`.

Push it onto the **window stack** (`getWindowLayerStack()`) when it covers the app, or onto a **session's own stack** (`session.layers`) when it belongs to one tab. That choice is what decides the surface's extent.

Read [`src/ui/layers/CLAUDE.md`](src/ui/layers/CLAUDE.md) before changing keyboard routing, focus, modality, or stacking; it is the reference for the topology, the routing order, shortcut availability, and when a sub-view needs to be its own layer.

## Error Handling

There is ONE sanctioned path per side (see ADR-002); errors are surfaced to the user by default:

- **TS**: call `invoke` from `src/invoke.ts` (never `@tauri-apps/api/core` directly — a unit test enforces this). A rejected command automatically calls `showError` (`src/errors.ts`): the error is recorded for test scraping, written to the log file at `/tmp/devora-ember-<TS>.log`, and shown as a persistent banner the user must explicitly dismiss.
- **TS opt-out**: `invokeLogOnly` (same module) for high-frequency or gracefully-degrading commands — log-file WARN only, no banner. Fire-and-forget callers must append `.catch(() => {})`.
- **TS, non-invoke errors**: call `showError(message)` directly.
- **Rust**: call `logging::report_error(app, message)` — writes to the log file and emits the `app-error` event, which the frontend shows via the same banner. Pure functions in `workspace.rs` collect non-fatal failures into a `warnings: &mut Vec<String>` out-parameter; the command layer forwards them to `report_error`.

This keeps errors auditable (log file), visible (banner), and test-asserted (the BDD After-hook fails any scenario with unexpected recorded errors).

Every new Tauri command must be registered in `lib.rs`, `build.rs`, and `capabilities/main.json`; `src-tauri/tests/acl_completeness.rs` fails if the three lists drift.

## Reusable UI Components

Components live in `src/ui/components/`, styles in `src/styles/components.css`.
Re-use existing components where possible, and add new ones as needed.

### Pattern

Factory functions that return `HTMLElement` (or a handle object for stateful components). No framework, no Web Components — plain TypeScript + imperative DOM.

### Adding a new component

- Create the factory in `src/ui/components/` (with a TSDoc)
- Add CSS to `src/styles/components.css`
- Add unit test in `src/ui/components/__tests__/`

### Running unit tests

- `mise test-unit` (one-time)
- `mise test-unit-watch` (watch mode)

## Repository updates and Global Pause

`src-tauri/src/background.rs` owns Ember's shared `RepoUpdater` and `PauseSource` adapter.
Its single boolean in `global-paused.json` lives in the app-local data directory, replaced by `DEVORA_STATE_DIR` in tests.
A missing file starts running.
The saved hold loads before the updater starts, and a toggle atomically replaces the file before publishing committed changes under the same registration lock.
Persistence errors use the normal frontend invoke error path.
The User Defaults Repository Updates card uses core validation, defaults off with a sixty-minute interval, and reconfigures the live worker after a successful write.
Run Repo Updates runs manually even while periodic updates are disabled.
Pause Devora and Resume Devora share this hold, projected as the tab bar's Paused hint.
The shared worker checks continuous-clock deadlines at least every minute while enabled.
Quit holds the exit request while a background thread runs the core's bounded shutdown (first cancelling the task creations, add-repos and clones in flight and waiting up to ten seconds for them to undo their work), then exits with the requested code.
Acceptance launches use an isolated state directory and can restart the real app while retaining it.
Updater scenarios restore periodic updates off and resume the hold before teardown.
