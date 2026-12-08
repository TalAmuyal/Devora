# Rust `debi`

## `debi gh`

An agent's `gh` (`src/gh.rs`, whose module comment says what it does; its shim is `agent-shims/gh`, which the bundle copies to `Resources/agent-shims` and an agent's launch puts first on its `PATH`). It finds the real `gh` past the shims (the launch's and the bundle's own), asks the app for the token over its IPC server, records what `gh` confirmed it posted, tells the app of a token GitHub refused (a 401), won't print the identity's token on its own commands (`auth token`, `auth status --show-token`; the agent, running as the user, could still obtain it), and answers git's credential requests for github.com. Its end-to-end tests (`tests/gh.rs`) run the shipped shim with a fake real `gh` and a fake app; nothing reaches GitHub.

## `debi agent memory-core`

Devora's SessionStart hook for an agent (`src/agent.rs`; `devora-agent-space`'s `memory_core` owns what it prints): it asks the app over the same IPC route and key as `debi gh` (`src/app.rs`) and prints the answer. Its test (`tests/agent.rs`) runs it against a fake app.

## Debi repo commands

Rust `debi repo list` prints distinct available repo names in sorted order.
`repo add <repo> [--postfix <postfix>]` uses the shared creation operation with an explicit workspace/Agent Space target kind.
Existing workspace callers retain the `add_repo` entry point.
Agent Space additions omit generated CLAUDE.md instructions.
Worktree-name validation belongs to the creation module and is shared by the CLI and operation.

`debi/src/repo.rs` resolves registered profiles, preferring valid `DEBI_PROFILE_PATH` over the canonical containing initialized workspace or valid Agent Space.
Adding refuses a selected/owning-profile mismatch and ambiguous repo names before mutation.
Read-only Agent Space listing permits use while its agent holds the ownership lock.
Progress and prepare warnings go to stderr, the completed worktree path to stdout.
Exit codes are 0/1/2/130 for success/operation/usage/cancellation.
Prepare warnings keep the successful worktree and exit 0.
The repo add runtime installs its SIGINT handler before starting the shared worker and awaits cancellation/rollback through CreationHandle.
The CCC exec path keeps its original signal behavior.
Real-Git integration coverage lives in `crates/debi/tests/repo.rs`.
