## Acceptance Testing

- Acceptance tests replicate user actions as closely as possible, so that the UI changes look as if a real user is interacting with the app.
	Claude Code is launched through `ccc` interactively, with no shortcut like `--print` that bypasses the real user flow, and is shut down with `/exit` (not Ctrl+C or Ctrl+D), which is the only consistent way to make the process exit cleanly.
- Changing the wording of a step that the shared scenarios in `../acceptance/features/` use means changing Sapphire's step (`project-sapphire/acceptance/steps/`) as well, because both suites run those scenarios.
- A PR that adds or changes an e2e scenario or step runs those scenarios 10 times under load first (`mise run stress-e2e --name <regex>`), and its description reports the tally ("10 of 10 passed under load") or says why it couldn't, because flakes are cheapest to catch when they're written.
	For a changed shared step, run the scenarios that use it, up to its feature file, not the whole suite.
- Never reimplement the bundle fingerprint hash: invoke `bundler/macos-sapphire/bundle-fingerprint.sh` (see `scripts/app-bundle.ts`), because it has a single implementation, owned by the bundler.
- `mise test-e2e -- --force` rebuilds unconditionally (the flag must come after the `--` separator, or mise's task shorthand swallows it).
- Review a recorded cassette before committing it.

### Step definition conventions

- Inside `driver.eval()` scripts, look up UI elements with `need(value, what)` rather than `if (!x) throw`, and call it before any side effect, since the UI renders asynchronously and a re-run of the script repeats everything before it.
- Steps that change application state and are followed by another step that depends on that state (to further change it or to assert it) must block until the state mutation is complete.
	For example, a step that clicks a button to start a procedure must await that procedure's completion and verify it succeeded before returning control to the next step.
- Prefer hub-specific helpers over raw UIDriver calls when they exist.
- All fixture setup steps (profile creation, workspace creation, repo state modifications) must come before the `And the Workspace Hub is open` step.
	This step triggers a fresh load from the backend, so placing it after all setup ensures the Hub renders correct, up-to-date data.
