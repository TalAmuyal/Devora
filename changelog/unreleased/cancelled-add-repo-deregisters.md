### Fixed

- Cancelling "Add repo" (or a new task) while Git is creating the worktree no longer leaves the worktree registered in its repo.
  Until now, adding the same repo again with the same name failed with a Git error until the entry was cleared by hand.
  If a registration ever can't be removed, the cancel says so, with the Git command that clears it.
