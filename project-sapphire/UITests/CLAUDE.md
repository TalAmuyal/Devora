# XCUITests

- A watchdog stop is not "the rest passed": the tests after the hung one never ran, so a test that is really too slow hides them until it is fixed.
- A test's own retry, for a case it measured, is attached with a name of the form `<Something> retry: …`: the test outcomes count attachments of that form (`scripts/ci/test-outcomes/xcresult.sh`), so a differently named retry would hide a flake from `mise run flake-report`.
- XCUITest's synthesized input has no timing guarantee: on a busy machine its events can arrive seconds apart, so a UI test never depends on how quickly two of them arrive. A timing rule of the app takes its window as a parameter, is unit-tested on exact timestamps, and is widened for the UI tests (as `allowSlowShiftDoubleTaps` does).
- No UI test taps Shift-Shift right after a relaunch: XCUITest sometimes doesn't post a Shift release, most often there, so the test would be testing XCUITest.
- A long line typed in one `typeText` can time out on a busy machine ("Failed to synthesize event"), so a test types a short cue the fake CLI expands (`fake_cli.py`'s `SHORTHANDS`).
- A test clicks a radio button or a segment rather than tabbing to it: Tab reaches them only with the system's keyboard navigation on, which a runner may not have.
- A wheel scroll goes through `scrollWithPointer`, never `scroll(byDeltaX:deltaY:)` directly: the raw call can land where the pointer was (the helper's comment in `Launch.swift` says why).
- A drag goes through the mouse API, `click(forDuration:thenDragTo:)`, never `press(forDuration:thenDragTo:)`: the press API synthesizes touch, which a divider, a window's edge or its title bar never sees on macOS, so the drag silently does nothing.
- An XCUITest clicks only what's already in view, and brings a control there itself first (`scrollSettingsDetail(to:)`): XCUITest's own "scroll element to visible" before a click is a wheel scroll posted where the pointer rests, and `scripts/check-ui-scrolls.sh` fails a run that relied on it.
- Every XCUITest action and query resolves through a snapshot of the app's accessibility tree, which is slow when the tree is big, so an element read more than once is queried with `.firstMatch`: without it, every read first checks the whole tree for a second match.
	Keep what a test shows small (fixtures in `build/ui-test-fixtures`, which `scripts/test-ui.sh` makes, rather than the runner's container), since an open panel listing a big directory has thousands of elements.
	Each read also holds the app's main thread for as long as the snapshot takes, so a test never polls a big tree while the app has to draw (reads in a loop took a transcript from 120 frames a second to 4).
- XCUITest's own idle wait after each action is short (milliseconds), so a second lost after an action is a test's wait.
- An uppercase key is typed as its lowercase letter with Shift (`typeKey("p", modifierFlags: .shift)`), so a search for a key's uses must include that spelling: a search for `"P"` missed eight tests that still opened the hubs with removed keys.
