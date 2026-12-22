# Devora Sapphire

- `Packages/TranscriptKit` and `Packages/NeovimKit` are local packages of their own, not targets of the root one, because SwiftPM checks the binary targets (the core's and Ghostty's xcframeworks) of every target of a package: a separate package builds and tests (`mise run test-transcript`, `mise run test-neovim`) without them.
- Ask before running `mise run ghostty-prereqs` on a developer's Mac: it installs Homebrew packages system-wide, and is meant for CI.
- App logic never starts from a view's `onChange` or `task(id:)`: it follows the store from the object that owns it (`Following`), because SwiftUI can skip a view's last change, and a handler that only keeps something in step then stays wrong until the value changes again (a held quit that never finished). A view's own handlers adjust only the view: its scroll, its highlight, its own state.
- `Store(configPath:)` overrides `DEVORA_CONFIG_PATH` for tests, except in terminal specs, whose settings `devora-config` reads through `DEVORA_CONFIG_PATH` alone.

## Testing

- A test that waits decides on what it waits for, never on the clock: the unit tests share the one main actor with every other suite, so on a busy machine a deadline in time expires with the work still queued. Await the event when there is one, else use `eventually` (its budget is looks, not time).
- Never `Task.sleep` to let work happen, nor to show that something doesn't: assert the synchronous state that would show it (nothing asked for, nothing queued), or wait for a later event that would have come after it, since a sleep that expires under load proves nothing.
- A wait for a state equal to the one before it (a second menu with the same items) is met by the old one, since its removal arrives later: wait for the old one to go first. A completion test typed into a menu that wasn't there yet and failed only in CI.
- Load reproduces CI's contention: `taskpolicy -c background swift test --filter AppShellTests` runs on the efficiency cores only, where a wall-clock wait fails within a run or two.
- A PR that adds or changes an XCUITest, or an acceptance scenario or step, runs those tests 10 times under load first (`mise run stress-ui`, `mise run stress-acceptance`), and its description reports the tally ("10 of 10 passed under load"), or says why it couldn't: flakes are cheapest to catch when they're written.
	`stress-acceptance` holds the whole Mac near 90 % CPU at normal priority while it runs, so others' work, a `taskpolicy -c background` test run above all, slows down meanwhile: expect it, and don't read a slow run of your own then as a regression.
	For a changed shared step, run the scenarios that use it, up to its feature file, not the whole suite.
	A change to every XCUITest can't take 10 runs of the whole suite: under load it took about an hour per run, so 10 would hold the host-wide UI-test lock for most of a day, blocking everyone's stress runs (one did); agree on which tests to run with the reviewer first.
- A failed `#expect(await f() == x)` shows `→ <not evaluated>` for `await f()`, since Swift Testing doesn't capture an awaited operand: it doesn't mean the call hung (a flake was chased as a hang for hours that way), so bind the value with `let` first when its value matters.
