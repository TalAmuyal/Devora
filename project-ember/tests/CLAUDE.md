## Acceptance Testing

### Testing philosophy

All acceptance tests must replicate user actions as closely as possible.
When tests run, UI changes should look as though a real user is interacting with the app.
For example, Claude Code must be launched via `ccc` interactively, no shortcuts (like `--print`) that bypass the real user flow; And use `/exit` (not Ctrl+C or Ctrl+D) to shut down Claude Code in tests -- this is the only consistent way to ensure the process exits cleanly.

### Scenarios shared with Sapphire

The suite also runs `../acceptance/features/`, the scenarios Sapphire runs too (see `../acceptance/CLAUDE.md`), minus those tagged `@sapphire-only`.
Changing the wording of a step those scenarios use means changing Sapphire's step (`project-sapphire/acceptance/steps/`) as well.

### One UI-test run at a time on a shared Mac

The e2e runs (`test-e2e`, through `_cucumber`, and `stress-e2e`) launch the app and bring its window forward, so they take a host-wide lock through `../scripts/with-ui-lock.sh`: agents share one Mac, and two such runs at once (Sapphire's included) break each other.
A run that finds it held says what holds it (worktree, command, since when) and waits; it never fails for it, and the holder's exit, kill -9 included, frees it at once.
The lock is `/tmp/devora-ui-tests.lock`, which assumes every agent runs as the same macOS user (if not, it would need to be group-writable). In CI it's always free.

### New or changed scenarios run under load first

A PR that adds or changes an e2e scenario or step runs those scenarios 10 times under load first, and its description reports the tally ("10 of 10 passed under load"), or says why it couldn't: flakes are cheapest to catch when they're written.
`mise run stress-e2e --name <regex>` does it: it rebuilds the bundle if stale, then runs the matching scenarios `--times` times (10 by default) under `taskpolicy -c background`, which confines the harness and the app it spawns to the efficiency cores, as a CI runner's contention does (`../acceptance/stress.sh`). A failed run's captures are moved to `test-results/stress-e2e/run-<n>-<start>-failures/`, since each run deletes the last one's.
It fails when no scenario matches, and nothing retries. For a changed shared step, run the scenarios that use it, up to its feature file, not the whole suite.

### App bundle freshness

Acceptance tests run a **prebuilt** `.app` bundle — the frontend is embedded at build time, so a stale bundle silently tests stale code.
`mise test-e2e` guards against this: it compares the bundle's `BUILD_FINGERPRINT` resource to a content hash of the working tree and rebuilds (`build-ember-app`) on mismatch.
`mise test-e2e -- --force` rebuilds unconditionally (the flag must come after the `--` separator, or mise's task shorthand swallows it).
The fingerprint has a single implementation, owned by the bundler: `bundler/macos-ember/bundle-fingerprint.sh`, whose input list is derived from `populate-app-resources.sh --list-sources`.
Never reimplement the hash — invoke the script (see `scripts/app-bundle.ts`).
The harness (`tests/support/hooks.ts`) independently refuses stale/incomplete bundles and raw binaries, so even direct `_cucumber` runs are protected.
`EMBER_E2E_PREBUILT=1` skips all of this and tests exactly the artifact that exists (raw binaries allowed; bundle-dependent scenarios will fail).

### Failure captures

When a step fails, `tests/support/failure-capture.ts` saves a screenshot of the screen and the active terminal's text to `test-results/failures/`, at the moment of failure.
With them, `tests/support/hooks.ts` saves the app's evidence (`<name>.app.txt`): its stderr since its last launch, and the end of the log it named there.
The suite shares one app. A launch has one budget for all its waits (60 s; the hooks and steps that launch run under a longer Cucumber timeout), and a failed one names the wait it was in. Before each scenario the app must still run and answer: if it doesn't, that scenario fails saying so and the app is launched again for the next ones; after a failed launch, the rest fail at once with its error.
A hang Cucumber's step timeouts can't catch (a synchronous spawn that blocks the main thread, a hook with no timeout, a run that doesn't exit after its last scenario) names itself: `_cucumber` runs `../acceptance/hang-watchdog-formatter.ts`, whose watchdog thread stops the run after 5 minutes without a scenario, step or hook starting or finishing (the longest step timeout is 120 s).
It first writes `test-results/failures/hang.txt`: what was running, the processes under the run and the few above it, the main thread's stack (`sample`), a screenshot and the end of the app's stderr; then it stops what the run started, then the run. `test-results/test-outcomes/e2e-progress.txt` lists each scenario as it starts; `test-all` checks the watchdog with Ember's own Cucumber and tsx (`test-hang-watchdog`).
In CI they are uploaded as the `e2e-failure-captures` artifact of the failed run (`gh run download <run-id> -n e2e-failure-captures`): look there before trying to reproduce a CI-only failure.
Screenshots need macOS Screen Recording permission for the process running the tests; without it locally, only the terminal text is saved and the `@screen-capture` scenario is skipped (it always runs in CI).

### Cassette recording

To record new cassettes for `@real-claude` tests:
1. Authenticate with the real Anthropic API using one of:
   - **OAuth (account login)**: Log in to Claude Code normally — the OAuth token is forwarded automatically
   - **API key**: Export `ANTHROPIC_API_KEY` with a real API key
2. Run `mise record-claude` (this sets `RECORD_MODE=1` automatically)
3. Inspect with `mise cassette-inspect <path-to-cassette.json.gz>`
4. Review and commit the compressed cassette file

Cassettes are stored as gzip-compressed JSON at `tests/support/fixtures/cassettes/`.

### Step definition conventions

- Steps should be readable as documentation
- Use `window.__test.*` for accessing app internals via the eval bridge
- Use `waitForTerminalContent()` for terminal output assertions (polling with timeout)
- Use `driver.pollFor()` for async state assertions
- Inside `driver.eval()` scripts, look up UI elements with `need(value, what)` (for example, instead of `if (!x) throw`): the UI renders asynchronously, and `need` makes `eval` re-run the script until the element exists (or times out with "waiting for <what>").
	Call `need` before any side effect, since a re-run repeats everything before it.
	`UIDriver.click`/`typeIntoInput`/`dispatchKeyToFocused` already wait this way.
- Use `driver.ipcPost()` to simulate external tool communication
- Steps that change application state and are followed by another step that depends on that state (to further change it or to assert it) must block until the state mutation is complete.
	For example, a step that clicks a button to start a procedure must await that procedure's completion and verify it succeeded before returning control to the next step.
- The last step of a scenario does not need to wait for background loading: teardown waits until no backend command is in flight (`window.__test.invokesInFlight()`, counted by the `invoke` wrappers) before deleting fixtures.

### UI interaction conventions

- Use `UIDriver` (`tests/support/ui-driver.ts`) for generic DOM interaction: `pressKey`, `click`, `typeIntoInput`, `getTextContent`, `getElementCount`, `waitForElement`
- Use `ws-hub-helper.ts` for Workspace Hub operations: `ensureWsHubOpen`, `reloadWsHub`, `getFocusedWorkspaceId`, `waitForWorkspaceItems`, `selectCategory`, `filterWorkspaces`
- Prefer hub-specific helpers over raw UIDriver calls when they exist

### Fixture conventions

- Use `fixture-helper.ts` to create test profiles, workspaces, and repos on disk
- `createTestFixtureRoot()` returns a temp directory; clean up with `cleanupFixtures()`
- `createTestProfile()` creates the profile directory structure (config.json, workspaces/, repos/)
- `createTestWorkspaces()` creates workspaces (`ws-1`..`ws-N`) with optional active/inactive split
- `writeTestConfig()` writes a config file pointing at the test profile paths
- Set `DEVORA_CONFIG_PATH` env var to point the Rust backend at the fixture config file instead of the real one
- All fixture setup steps (profile creation, workspace creation, repo state modifications) must come **before** the `And the Workspace Hub is open` step.
	This step triggers a fresh load from the backend, so placing it after all setup ensures the Hub renders correct, up-to-date data.
- `createSingleActiveWorkspace()` adds a single active workspace with an explicit id/title (real worktree) alongside existing ones — for tests that add a workspace out-of-band (e.g. verifying refresh)
- `createInvalidWorkspaces()` creates `initialized` workspaces with no repo subdirs; the hub renders these as invalid
