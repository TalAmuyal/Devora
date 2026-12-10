# Devora Core

The shared Rust core (ADR-007): every non-UI behavior of Devora, used by Ember today and by Sapphire and the Rust `debi` later.
It is being extracted from Ember's `src-tauri/` area by area (TalAmuyal/Devora#209), so some non-UI code still lives in Ember.

## Layout

- `crates/debi`: the Rust `debi` CLI.
  It runs `repo`, `ccc` (also as a `ccc` symlink), and an agent's `gh` and `agent memory-core`, and hands every other command to the Go `debi-go` until each command group is ported (ADR-007).
- `crates/devora-agent`: Claude Code launch specs, the stream-json/control protocol and the UI-agnostic persistent session process (ADR-009, ADR-012). SessionOptions owns the settings/transport environment contract. Recorded contract fixtures and re-recording instructions live in `crates/devora-agent/tests/fixtures/README.md`. `devora_agent::version` owns the public minimum-version check for runtime and future Rust health consumers.
- `crates/devora-agent-space`: Agent Space directories, their versioned per-space SQLite database and their instructions, rendered again when what they're rendered from changes. Space owns the OS lock, and RunningSpace persists lifecycle state before forwarding session events. Worktrees use the shared creation/deletion stages in devora-workspace.
- `crates/devora-app`: the app process around the core: its per-app log file, error reporting (with a listener the UI surfaces errors through) and panic hook, and what its bundle ships (version, install suffix, user guide).
- `crates/devora-config`: the global and per-profile config files (replaced atomically on write), registered profiles, and the settings resolved from them (Claude settings, config fields, the prepare-command, git shortcuts). `config::claude_command` is the one place that decides the Claude Code command a profile runs.
- `crates/devora-core`: the facade. `agents` owns Agent Space creation, the subscriber-independent runtime registry, nonblocking tab close/pause barriers and generation-scoped controls. A UI depends on this crate alone, never on the crates behind it.
- `crates/devora-ffi`: the facade's UniFFI side, the `DevoraCore` object Sapphire binds; the records Swift sees are mapped here, so the other crates stay UniFFI-free.
- `crates/devora-health`: the cancellable in-app health check (runs `debi health --json` through a login shell and derives the typed report shared by both UIs).
- `crates/devora-ipc`: the app's local IPC server, through which tools in its terminals (`debi preview`) reach the UI, and agents' `debi gh` and memory core hook the agent registry (`/agent/github`, `/agent/memory-core`, proven by the agent's key); it runs on its own thread and hands each request to a callback.
- `crates/devora-platform`: operating-system services (the keychain, the process table and signals, and `child::ChildRun`, the one way the core runs a child process that can be stopped or time out: its spawn in a process group of its own, its output's readers, and killing the group, only while the child is unreaped; and `lock::FileLock`, the core's one file lock, which unlocks explicitly when dropped).
- `crates/devora-pty`: terminal sessions on pseudo-terminals, spawned from a `devora-terminal` spec, with output delivered through callbacks.
- `crates/devora-sqlite`: what the core's SQLite databases share (the app state, each agent space's): opening and configuring one, and its schema as one list of steps (`Migrator`), which a new database runs in full and an older one from its version on.
- `crates/devora-state`: the app-state model the UIs render (tabs, the session behind each, the active profile), changed only by named commands through one reducer, with events pulled from batched subscriptions; a store opened on a path holds that SQLite file exclusively and commits every command to it before its events go out.
- `crates/devora-terminal`: what a terminal session runs (program, arguments, cwd, the environment to set and to remove), built once for every PTY owner: Ember's `devora-pty` and Sapphire's libghostty.
- `crates/devora-test-programs`: for tests only: writing or copying a program a test then runs (`write_program`, `write_python_program`, `copy_program`).
- `crates/devora-workspace`: workspaces, their repos and status, worktree tasks, and cancellable workspace creation with streamed progress. `operation` is how every cancellable operation (task creation, adding and cloning a repo, Agent Space creation) ends: `run`'s rule (a cancel wins and rolls back; a failure rolls back where the operation says so), and the `Operations` registry a host cancels and shuts them down through, whose sink sends nothing after an operation's last event.
- `crates/devora-theme`: theme files to CSS custom properties.
- `crates/devora-user-inbox`: the user's inbox, what agents and subscriptions send the user, the user's replies and the conversations the user starts with an agent, and what the user is writing (a reply's draft per conversation, and the new message), across profiles, in `user-inbox.db` beside the app state's `state.db` (never in the app state, which stays the UI's layout); its module comment states the rules (conversations, the two flags, permanent deletion, the events). Not the agents' own inbox (`devora-core`'s `inbox`). The FFI opens it beside the state file, or in memory with an in-memory state, and one that can't be opened is reported and refuses every call for that run, saying why, rather than keeping messages in memory that a quit would lose (`devora-ffi`'s `user_inbox.rs`). It also stores the user's own subscriptions (their rows, the JSON their runner keeps, and the conversation each posts to, with a structured one's conversation per key), which `devora-core`'s `user_subscriptions` runs on `devora-agent-space`'s runner (`watch`), from the core's start to its shutdown; that module's comment states their rules.

## Rules

- No UI framework types (Tauri, UniFFI) below `devora-core`; a crate here must build and test on Linux.
- Platform-specific behavior goes behind a trait in `devora-platform`, so the Linux track only adds implementations.
- The facade's UniFFI side (for Sapphire) follows ADR-010's rules: every export returns `Result`, events are pulled in batches through a subscription object, and cancellation is an explicit command.
- Each workspace belongs to exactly one profile, the one whose `workspaces/` holds it, which `list_workspaces` records on each entry (`profile_path`).
  Profile-scoped settings (Claude settings, `terminal.default-app`, git shortcuts, the prepare-command, and Debi's profile through `DEBI_PROFILE_PATH`) resolve through the workspace's own profile, carried by its session (`Session::profile_path`), never through the active profile.
- The state persistence creation journal is internal recovery bookkeeping, outside the UI state and its Command/Event interface.
- Claude setting choices belong to `devora-config::config`; Ember reads their metadata with the settings response, and Sapphire uses the Result-returning FFI choices export.
- `devora-platform::credentials::TokenStore` separates token operations from the system keychain; `DEVORA_TEST_MODE=1` selects process-shared in-memory credentials for either app's acceptance harness, while production retains the Debi-compatible keychain service and encoding.
- Preview rows retain the terminal identity and ordered preview IDs, paths, revisions and preferred widths. OpenPreview replaces new paths, StackPreview appends them, and either refreshes an already-open path in place without removing siblings. ResizePreview validates the bounds exported to Sapphire; window-size constraints are a UI projection, not persisted writes.
- Tests live with the code they test; run them with `mise run test` (and `mise run lint`).
- A test that writes or copies a program and then runs it does so with `devora-test-programs`, since a child another test thread forks while the test process has the file open for writing keeps it open, and exec'ing it then fails on Linux with "Text file busy".
- A value shown to the user in a form Devora settles on is shown by the core's one function for it, in `devora-core`'s `format` (exported through the FFI), never built in a view. A duration is Devora's shorthand: whole seconds in its two largest units, the second not padded and a smaller unit dropped, not rounded ("45s", "3m 5s", "1h 4m", "2d 3h"; `format::duration`, `format_duration`).

## Where each part is documented

- `crates/devora-core/CLAUDE.md`: the Global Pause's state and subscription, and periodic repository updates.
- `crates/devora-core/src/agents/CLAUDE.md`: the agent registry: pausing agents, launch and the Claude Code command, the creation form, ownership, turns, the model, and the pause after a turn.
- `crates/devora-config/CLAUDE.md`: the Agent card's settings and the config write guard.
- `crates/devora-state/CLAUDE.md`: the chat projection, and an agent chat's drafts, scroll and system messages.
- `crates/devora-agent-space/CLAUDE.md`: the space actor, compaction, and the space's database.
- `crates/devora-agent/CLAUDE.md`: the session, the Claude Code command, models and effort.
- `crates/debi/CLAUDE.md`: the Rust `debi repo` commands.
