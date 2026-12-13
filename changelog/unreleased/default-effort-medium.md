### Changed

- Claude Code in a terminal (`ccc`) now starts at the `medium` effort level when no effort is set, globally or in the profile, instead of `xhigh`. An effort in `config.json` that isn't a valid level (only a hand edit can make one) is now ignored, as if it weren't set, instead of being passed to Claude Code, which refused it.

### Fixed

- An agent created before you chose its model and effort at creation now launches, at `medium`, when its profile sets the effort to None. It used to fail with "agent session requires explicit effort".
