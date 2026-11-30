# Rust `debi`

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
