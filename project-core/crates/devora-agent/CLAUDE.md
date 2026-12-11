# The agent runtime

A new tool Devora serves to its agents needs its line in Judgess's `decide.rs` (`project-judgess`), because a tool it doesn't know is not approved.

## The Claude Code command

What Devora assumes of a wrapper the user sets in place of `claude`:
- It runs Claude Code with the arguments it is given, the inline `--settings` included, and passes stdin, stdout and signals through; `exec` is the simple way.
- It leaves Claude Code's saved sessions where Devora set them (`CLAUDE_CONFIG_DIR`, the working directory), since the restart notice's recovery reads the saved session; a wrapper that moves it makes a cut-short notice go out again, which is harmless as delivery is at least once.
- The process Devora spawned is the CLI it records (`CliProcess`), the wrapper itself when it runs Claude Code as a child, and `stop_tree` stops that process's tree, Claude Code with it.

## The pinned-CLI suite

The offline launch of `tests/session_cli.rs` (an API key, no network) is offered tools a real account may not be (`SendMessage` was, where a live launch wasn't), and it delivers no message between two sessions, even to one that accepts them: a claim about either needs a live check, since a test there can pass on what no user's launch has.
