### Changed

- A change to the Claude launch settings (effort, permission mode, default model, model tiers, Claude Code command) now reaches the next `ccc` run in a terminal that is already open.
  Until now it reached only terminals opened after the change.
- `ccc` now applies the launch settings of User Defaults wherever it runs, including in a terminal outside Devora, where it used to launch Claude Code without them.
