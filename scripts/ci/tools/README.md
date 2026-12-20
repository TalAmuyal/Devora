# CI tools

`package.json` pins the tools CI installs, so that a new release can't change CI under an unchanged tree, and so that every reader takes the version from one place.
Today that's the Claude Code CLI (`@anthropic-ai/claude-code`), exact, which the real-Claude acceptance scenarios and the agent CLI tests run.

Every reader takes the version from here:

- `.github/workflows/ci.yml`'s "Install Claude Code CLI" step (`sapphire-acceptance`), which installs it globally, where the app's terminals find `claude`.
- `project-sapphire/scripts/test-agent-cli.ts`, which installs it into `project-sapphire/build/agent-cli/<version>` for the agent CLI tests.
- `project-core/crates/devora-agent/tests/session_cli.rs`'s `check_pin`, which checks that the CLI under test is this version.

## Bumps

Nothing bumps a pin automatically: a bump is made by hand, by changing the version here (and `package-lock.json`, with `npm install --package-lock-only` in this directory), in a PR labelled `skip-changelog`.
Each bump is a PR of its own, never batched with other work, so its CI is about the new version alone.
Its manifest is a build manifest, which the module map (`scripts/ci/modules.toml`) treats as affecting every app, so the bump runs both apps' CI, about 47 macOS minutes.

Before merging, look at what the new version can send that Devora hasn't seen: `mise run cli-system-subtypes <claude>`, with the new version's executable (`project-sapphire/build/agent-cli/<version>/node_modules/.bin/claude`, which `mise run -C project-sapphire test-agent-cli` installs).
It prints the `system` message subtypes the CLI declares that Devora neither decodes nor has looked at, since Devora only logs an unknown one and nothing tells a user about it.
For each one printed, add it to `cli-system-subtypes-reviewed.txt` in the bump's PR, or open an item to use it.

When a bump's CI is green, it's merged as it is.

When it's red, the PR becomes an item, rather than sitting open:

1. Tell a break from a flake. Run `mise run flake-report --test '<the failing test>'`: a test that fails on master too is a flake with its own item, and a re-run of the failed jobs shows whether the failure repeats. A failure that repeats, on a test that's green on master, is the new version.
2. For a break, fix what the new version needs on the bump's branch, or report it upstream and keep the old pin.
   The agent CLI tests replay recordings of one CLI version (`project-core/crates/devora-agent/tests/fixtures/claude-<version>/`); when the new version changes the protocol, re-record them as that directory's README describes.
3. Close a bump that can't land yet, saying why on its item, so that it doesn't sit open.
