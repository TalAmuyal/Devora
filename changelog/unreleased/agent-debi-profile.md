### Fixed

- An agent's `debi` commands, the pull requests it opens with `submit_pr` among them, now use the settings of the agent's profile, not only the global ones. When the task tracker was set in the profile, those pull requests had opened without a tracker task.
