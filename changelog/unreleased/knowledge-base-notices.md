### Added

- An agent is told when a knowledge base it has a worktree of has new commits: a notification says how many, which files changed, and how to update and read the changes (with `grl` when the worktree has commits of the agent's own that are on no branch, so that they are rebased rather than left behind). Devora checks with each round of repo updates (hourly by default), tells an agent once for each new state of the base, and never updates its worktree itself.

### Changed

- Repo updates also fetch a knowledge base's clone that has local changes or a branch checked out, leaving its checkout as it is.
