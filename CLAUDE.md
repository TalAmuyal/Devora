@README.md

You can read `./USER_GUIDE.md` for high-level understanding of the project.

## Language

**Devora**: The name of the application we develop; it is published as the Sapphire build (see below).
**Devora Sapphire** / **Sapphire**: The native macOS build (SwiftUI + libghostty over the shared Rust core, `project-sapphire/`).
**Devora-Ember** / **Ember**: The Tauri + xterm.js build; deprecated: not built or published, kept in the codebase until Devora has a native Linux build (no ETA).
	- It keeps the "Ember" name internally (the `project-ember/` directory, the `devora-ember` binary, some `ember-*` mise tasks), and its local mise tasks and tests still work.
	- CI runs only its frontend unit tests and compiles its Tauri crate.

Below are terms that have a specific meaning in the context of Devora:
- **Workspace**: A directory that houses one or more git worktrees; it is the root directory from which work is being done in Devora (could be active or inactive) and is where Claude Code is invoked. Workspaces that failed initialization appear as Invalid in the Workspace Hub
- **Active Workspace**: A workspace that has git repos checked out for active work (appears as "Active" in the UI). The UI uses "New Task" as a shorthand for workspace activation. Not to be confused with Tracker Tasks
- **Tracker Task**: A task in an external project management system (e.g., Asana) created by `debi pr submit`; distinct from an Active Workspace
- **Session**: An active workspace that is currently open in Devora. Each session appears as a tab in the UI
- **Repo**: A git repository registered under a profile, or auto-discovered under `<profile-root>/repos/`
- **Profile**: A named, isolated configuration scope with its own root directory, registered repos, and workspaces
- **Worktree**: A git worktree checkout inside a workspace; each registered repo gets its own worktree directory
- **Prepare Command**: A user-configured shell command that runs after worktree creation (config key: `prepare-command`)
- **Agent Space**: A directory under a profile's `agent-spaces/` owned by one persistent agent (with a name, a role and one Claude session), holding its worktrees, its `memory/` and its own database (ADR-012). Not a Workspace: it has no task. A Sapphire feature
- **Agent Hub**: The Sapphire UI for listing, creating and deleting Agent Spaces
- **Knowledge base**: A repo of a profile or a folder, marked in a profile's Settings as where shared knowledge is kept; new agents' instructions list the ones they have.
- **Workspace Hub**: The UI for listing, filtering, creating, and managing workspaces; a tab-covering overlay
- **Settings Hub**: The Devora-Ember tab-covering overlay for managing profiles and editing settings — User Defaults, per-profile Claude models/effort, and registered repos. Reached from the Workspace Hub via `P`, the profile dropdown's "Manage Profiles…", or the burger menu's "Settings"
- **Terminal Pane** (Ember): An xterm.js terminal instance within a session
- **Tab Bar** (Ember): The strip at the bottom of the window showing open sessions
- **Judgess**: A Claude Code plugin that auto-manages permission requests to reduce permission fatigue (`./project-judgess/`)
- **Code-Cleanup**: A Claude Code plugin that defines and directs the post-task cleanup process (`./project-code-cleanup/`)
- **Debi**: Devora's CLI for workspace management and utilities. Being ported from Go (`./project-debi/`, bundled as `debi-go`) to Rust (`./project-core/crates/debi`, bundled as `debi`), which hands every not-yet-ported command to `debi-go`
- **CCC**: Customized Claude Code — the launcher that wraps Claude Code with Devora-specific configuration (`debi ccc`, also installed as a `ccc` command; built on `devora-agent` in `./project-core/`). Written as CCC when used as a name, `ccc` when referring to the shell command
- **CC Status Line**: A status line script for Claude Code that shows context-window usage and session cost (`./project-status-line/`)
- **Acceptance Test**: A test that verifies the functionality of Devora as a whole

## Development and Testing

Toolchains (Rust, Go, Python, ...) are pinned with Mise: run them through it (e.g. `mise exec -- go ...`) to get the project's versions.
Tasks live in the root `mise.toml` and in each project's own; a repeating task belongs there.

## CLAUDE.md files

A `CLAUDE.md` adds to the code; it never duplicates, rephrases or summarizes it.
Knowledge goes in a name first, then in a comment on the type or function that owns it, and only then in a `CLAUDE.md`, at the directory it applies to.

- A line belongs in a `CLAUDE.md` only if an agent working in that directory would get something wrong without it, and couldn't learn it from the code, its comments or its tests.
- What qualifies:
	- intent and design reasoning;
	- a constraint that comes from outside the code;
	- a trap, where the code misleads;
	- how to build, run or test there, when it isn't the directory's obvious `mise` task.
- What doesn't: what a feature does; lists of types, files, functions, constants or values; history.
- Each line says why, in a clause: a line without a reason can't be safely deleted later.
- A change doesn't touch a `CLAUDE.md` by default.
	Add a line when a review or a failure showed a mistake that the line would have prevented, and name that mistake in its reason.
	A change that makes a line untrue removes or corrects it.
- A rule that must always hold becomes a test, a lint or a hook, not a line.
- There is no size target: a file that grows is a signal to review it.

Claude Code loads a nested `CLAUDE.md` only when it works with files in that directory, and not again after a compaction until it next does, so nothing in one is always present.

## Architecture Decision Records

ADRs, stored in `docs/adrs/` and listed below, document significant architectural decisions.

An ADR is for a decision that is expensive to reverse, so that it isn't argued again; not every feature needs one, and nothing a `CLAUDE.md` or a code comment can say belongs in one.
The maintainer signs off an ADR before it is executed.
When making such a decision, create a new ADR file following the format of existing ones (context, decision, alternatives considered, consequences) and add it to this list.
A later change to a decision edits its ADR in place, so that the ADR states the decision as it stands, or is a new ADR that supersedes it. ADRs carry no dates and no amendment notes: git holds when each was written and how it changed.

An ADR records the *decision*, as it stands.
Knowledge that describes *current* behavior belongs where it is implemented (see "CLAUDE.md files" above).
Reference those homes rather than restating them.

- [ADR-001: Ember Acceptance Testing Framework](docs/adrs/ADR-001-ember-bdd-testing-framework.md) — Eval bridge + Gherkin acceptance tests + Fake Claude API for testing the Tauri app
- [ADR-002: Ember Centralized Error Reporting](docs/adrs/ADR-002-ember-centralized-error-reporting.md) — Single showError/report_error path, invoke wrapper with surfaced-by-default errors, ACL completeness test
- [ADR-003: Ember Layer System (Stacked Surfaces)](docs/adrs/ADR-003-ember-layer-system.md) — Surfaces routed and focused by stack position, with extent from which stack (one per tab, plus one for the window); shortcuts routed before any surface; paint order from DOM order. Ember's; Sapphire borrows only its key-routing model
- [ADR-004: Ember Vim-Inspired Navigation](docs/adrs/ADR-004-ember-vim-inspired-navigation.md) — Vim/Neovim as the explicit keyboard-navigation model; reusable primitives (`createVimScroll` for viewport scroll: j/k, Ctrl+D/U, gg/G; `createListCursor` for list selection)
- [ADR-005: Judgess](docs/adrs/ADR-005-judgess.md) — Rust rewrite of the permission hook: a real shell parser, a four-way verdict collapsed to three on the wire, and a raw → labelled → redacted-cases pipeline
- [ADR-006: Multiple Builds Side by Side](docs/adrs/ADR-006-two-builds-side-by-side.md) — Sapphire is the native macOS build and the published app; Ember, the previous Mac/Linux build, is frozen and not published, kept as a baseline until native macOS and Linux apps replace it; features land in the shared core first
- [ADR-007: Shared Rust Core and Debi in Rust](docs/adrs/ADR-007-shared-rust-core.md) — `project-core/` owns every non-UI behavior behind one `DevoraCore` facade (commands in, events out); Debi is ported to Rust by command group, starting with `ccc` as `debi ccc`
- [ADR-008: Core-Owned App State and Durability](docs/adrs/ADR-008-core-owned-state-and-durability.md) — the core owns tabs, splits, panes, drafts and agents; every mutation is a named command written through to SQLite; conversation history lives in a separate `conversations.db`
- [ADR-009: Agent Runtime](docs/adrs/ADR-009-agent-runtime.md) — one persistent `claude -p` stream-json process per agent session, driven over the control protocol, with Judgess linked in-process as a `PreToolUse` hook callback, and Devora's own tools served to its agents in-process
- [ADR-010: Sapphire UI Stack and Build](docs/adrs/ADR-010-sapphire-ui-stack.md) — SwiftUI on macOS 27 over UniFFI, libghostty terminal, natively drawn `nvim --embed` prompt editor, `WKWebView` panes, SwiftPM modules plus a generated app target; native controls (sheets, popovers, alerts, menus) first, layers only for full-window pages and single-tab surfaces; the system's appearance (Automatic, Light or Dark), with no user themes except a choice among the terminal palettes Devora ships
- [ADR-011: Sapphire Testing](docs/adrs/ADR-011-sapphire-testing.md) — unit tests against the real core, Gherkin over a test bridge shared with Ember, and XCUITests for real input and drawing, all under one `mise run test`; `project-sapphire/acceptance/PARITY.md` tracks what Sapphire doesn't share
- [ADR-012: Agent Spaces](docs/adrs/ADR-012-agent-spaces.md) — a persistent agent per `<profile>/agent-spaces/<name>/`, with its own `memory/` and SQLite database; opened from the Agent Hub as a tab with a chat panel; closing the tab pauses the agent and reopening resumes it
- [ADR-013: Global Pause](docs/adrs/ADR-013-global-pause.md) — a durable per-app hold with subscribed integrations and graceful work boundaries
- [ADR-014: Native Agent Transcript](docs/adrs/ADR-014-native-agent-transcript.md) — Sapphire's chat transcript as an `NSTableView` of hosted SwiftUI rows with estimated-then-measured heights, Markdown through `swift-markdown`, landing behind a switch first
- [ADR-015: One Module Map for CI Test Selection](docs/adrs/ADR-015-ci-module-map.md) — CI runs a module's tests only when its inputs changed: modules declared once (`scripts/ci/modules.toml`), their inputs derived from the build graphs and the bundler's list into a committed, checked lock; selection in bash and jq, conservative by rule, and a test that leaves no file unmapped

## Vision

When planning new features or changes, refer to the relevant vision documents to ensure alignment with the overall goals of the project.
Vision documents are stored at @docs/vision/

## Pull Request Guidelines

When submitting a PR, update the `## Unreleased` section in `CHANGELOG.md` with a brief description of the change.
Add plain bullet points under the right type/category heading of Unreleased.
Add the type/category sub-heading (Added, Changed, Fixed, ...) if it doesn't exist yet.
