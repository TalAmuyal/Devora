# CI tools

`package.json` pins the tools CI installs, so that a new release can't change CI under an unchanged tree, and so that every reader takes the version from one place.
Today that's the Claude Code CLI (`@anthropic-ai/claude-code`), exact, which the real-Claude acceptance scenarios and the agent CLI tests run.

Every reader takes the version from here:

- `.github/workflows/ci.yml`'s "Install Claude Code CLI" step (`macos-app-acceptance`), which installs it globally, where the app's terminals find `claude`.
- `project-macos-app/scripts/test-agent-cli.ts`, which installs it into `project-macos-app/build/agent-cli/<version>` for the agent CLI tests.
- `project-core/crates/devora-agent/tests/session_cli.rs`'s `check_pin`, which checks that the CLI under test is this version.

## Changing the pin

Nothing bumps a pin automatically: change the version in `package.json`, and `package-lock.json` with `npm install --package-lock-only` in this directory.
The manifest is a build manifest, which the module map (`scripts/ci/modules.toml`) treats as affecting every app, so the change runs the app's whole CI.

`mise run cli-system-subtypes [<version>]` shows what a version (the pinned one by default) can send that Devora hasn't seen.
It prints the `system` message subtypes in the Agent SDK's type declarations for that version that Devora neither decodes nor has looked at, since Devora only logs an unknown one and nothing tells a user about it.
The CLI also sends some it doesn't document, which this can't show.
One that was looked at and left aside goes in `cli-system-subtypes-reviewed.txt`.

The agent CLI tests replay recordings of one CLI version (`project-core/crates/devora-agent/tests/fixtures/claude-<version>/`); when a new version changes the protocol, re-record them as that directory's README describes.
