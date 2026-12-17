# Devora Core

- A UI depends on `devora-core` alone, never on the crates behind it, so that what a UI can do stays one surface (ADR-007).
- No UI framework types (Tauri, UniFFI) below `devora-core`, and `devora-ffi` maps the records Swift sees; a crate here must build and test on Linux, since the Linux track reuses them.
- Platform-specific behavior goes behind a trait in `devora-platform`, so the Linux track only adds implementations.
- The facade's UniFFI side follows ADR-010's rules: every export returns `Result` (a panic in an infallible export is an uncatchable crash in Swift), events are pulled in batches through a subscription object, and cancellation is an explicit command.
- A child process that can be stopped or time out is run with `devora-platform`'s `child::ChildRun`, and a file lock is taken with its `lock::FileLock`, since each handles a race that a plain `Command` or a bare `flock` gets wrong (a kill after the PID was reused; a lock inherited by a forked child).
- The Claude Code command a profile runs is decided only by the config's shared launch resolution (`config::claude_launch`, and `config::claude_command` for its command alone), so that agents, the model list and `ccc` can't disagree on it.
- Each workspace belongs to exactly one profile, the one whose `workspaces/` holds it.
  Profile-scoped settings (Claude settings, `terminal.default-app`, git shortcuts, the prepare-command, and Debi's profile through `DEBI_PROFILE_PATH`) resolve through the workspace's own profile, carried by its session (`Session::profile_path`), never through the active profile.
- Claude setting choices belong to `devora-config::config`, which both UIs read rather than keeping their own copy.
- A test that writes or copies a program and then runs it does so with `devora-test-programs`, since a child another test thread forks while the test process has the file open for writing keeps it open, and exec'ing it then fails on Linux with "Text file busy".
- A value shown to the user in a form Devora settles on is shown by the core's one function for it, in `devora-core`'s `format` (exported through the FFI), never built in a view, so the two UIs show it the same.
- A test's wait for something it expects to happen (an event, a report, a file) gets a generous budget, a minute rather than seconds, since a deadline costs time only when the test fails: on a busy machine, or the efficiency cores alone, the work is late rather than stuck (devora-ffi's chat events came up to 18.6 s apart, and the repo updater's background-priority worker took over 5 s), and tight 5–15 s waits made those tests fail there.
