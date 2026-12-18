### Added

- Claude Code's Artifact tools are now on by default, in agents and in `ccc`. Devora used to turn them off along with all of Claude Code's non-essential traffic. It now turns off only usage data, error reports, feedback and self-updates, each by its own switch. So Projects, cloud sessions, file uploads to Anthropic, Claude's GitHub tools and plugin downloads are no longer blocked by Devora either, each doing something only when used. To keep the old behaviour, Artifacts off included, set `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` in your own environment.

### Fixed

- An environment variable set to `0`, `false`, `no` or `off` to turn off one of Devora's Claude Code defaults now means off. Claude Code read some of them as on whenever they were set at all.
- An agent now keeps a Claude Code environment variable you set yourself, as `ccc` already did, instead of Devora's default for it.
