import AppKit
import XCTest

/// Writes a global config in `dir` with one empty profile, and returns its URL: with none, the Workspace Hub a launch opens is the first-run welcome, which can't be closed.
/// `appearance` (`"light"` or `"dark"`) fixes the app's Appearance, for captures of a look the Mac isn't in.
/// `entries` are added to the global config, as JSON members followed by a comma (`"agent":{…},`).
func writeConfigWithAProfile(in dir: URL, appearance: String? = nil, entries: String = "") throws -> URL {
	let profile = dir.appending(path: "Work")
	for subdirectory in ["repos", "workspaces"] {
		try FileManager.default.createDirectory(at: profile.appending(path: subdirectory), withIntermediateDirectories: true)
	}
	try #"{"name": "Work"}"#.write(to: profile.appending(path: "config.json"), atomically: true, encoding: .utf8)
	let config = dir.appending(path: "config.json")
	let appearanceEntry = appearance.map { #""appearance": "\#($0)","# } ?? ""
	try #"{\#(appearanceEntry)\#(entries)"repo-update":{"enabled":false},"profiles": ["\#(profile.path)"]}"#.write(to: config, atomically: true, encoding: .utf8)
	return config
}

/// Launches the app over the fake CLI with a profile and a scratch state of its own, creates the agent "Echo" from the
/// Workspace Hub's agents, and returns the app, the agent's prompt editor and the scratch directory (with the fake CLI's report).
/// Quitting in teardown reaps the fake agent before the scratch directory goes.
/// `environment` is added to the app's launch environment, and `configEntries` to its global config.
@MainActor
func launchWithANewAgent(
	_ test: XCTestCase, scratchName: String, environment: [String: String] = [:], configEntries: String = ""
) throws -> (XCUIApplication, XCUIElement, URL) {
	let scratch = FileManager.default.temporaryDirectory.appending(path: "\(scratchName)-\(UUID().uuidString)")
	try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
	let config = try writeConfigWithAProfile(in: scratch, entries: configEntries)
	let app = XCUIApplication.underTest()
	app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
	app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
	try app.useTheFakeClaude(reportingIn: scratch)
	app.launchEnvironment.merge(environment) { $1 }
	app.launch()
	test.addTeardownBlock { @MainActor in
		if app.state != .notRunning {
			app.typeKey("q", modifierFlags: .command)
			XCTAssertTrue(app.wait(for: .notRunning, timeout: 10), "Quit must reap the fake agent")
		}
		if app.state == .notRunning { try? FileManager.default.removeItem(at: scratch) }
	}
	XCTAssertTrue(app.hubHeader.waitToExist(timeout: 10), "The launch hub must appear")
	app.typeKey("s", modifierFlags: .control)
	XCTAssertTrue(app.buttons["+ New Agent"].waitToExist(timeout: 10), "The Workspace Hub must show the agents")
	app.typeKey("n", modifierFlags: [])
	let name = app.textFields["new-agent-name"]
	XCTAssertTrue(name.waitToExist(timeout: 10), "The New Agent dialog must open")
	name.click()
	name.typeText("Echo")
	app.buttons["Create"].click()
	let editor = app.textViews["agent-prompt"]
	XCTAssertTrue(editor.waitToExist(timeout: 15), "Creating an agent must open its editor")
	return (app, editor, scratch)
}

extension XCUIApplication {
	/// Runs the core's fake Claude CLI (`scripts/test-ui.sh` names it) wherever the app would run Claude: an agent's
	/// session, and the probe that lists the models Claude Code offers, which the New Agent dialog and the Claude card start.
	/// Without it, an agent can't run, and the model list stays empty: a test run that names no fake CLI looks up no models,
	/// so it never runs the user's own `claude`. Its report goes to `fake-report.jsonl` in `scratch`.
	func useTheFakeClaude(reportingIn scratch: URL) throws {
		launchEnvironment["DEVORA_TEST_MODE"] = "1"
		for key in ["DEVORA_TEST_CLAUDE_PROGRAM", "DEVORA_FAKE_FIXTURES"] {
			launchEnvironment[key] = try XCTUnwrap(ProcessInfo.processInfo.environment[key])
		}
		launchEnvironment["DEVORA_FAKE_REPORT"] = scratch.appending(path: "fake-report.jsonl").path
		// The fake lists a gateway's models when run as `claude-gateway` (`MACOS_APP_GATEWAY_CLAUDE`).
		launchEnvironment["DEVORA_FAKE_GATEWAY"] = "claude-gateway"
	}

	/// How long a permission card's buttons ignore clicks after they appear, in seconds (`DEVORA_TEST_PERMISSION_CLICK_DELAY`), in place of the app's half second; set before launching.
	/// XCUITest's clicks have no timing, so one right after a card appears could land inside the real delay and be dropped: a test that clicks a card's button sets 0, and one that shows a click dropped sets a delay no test outlasts.
	@MainActor
	func setPermissionClickDelay(seconds: Int) {
		launchEnvironment["DEVORA_TEST_PERMISSION_CLICK_DELAY"] = String(seconds)
	}

	/// Has the app take two lone Shift taps as a double tap however far apart they arrive (`DEVORA_TEST_SHIFT_TAP_WINDOW`), for a test that taps Shift-Shift; set before launching.
	/// XCUITest's synthesized taps can arrive seconds apart on a busy machine, past the 0.5 s a keyboard's double tap gets, which `ShiftDoubleTapTests` check on exact timestamps.
	@MainActor
	func allowSlowShiftDoubleTaps() {
		launchEnvironment["DEVORA_TEST_SHIFT_TAP_WINDOW"] = "60"
	}

	/// The Workspace Hub, which a launch with no tabs to restore opens.
	@MainActor
	var hubHeader: XCUIElement {
		descendants(matching: .any)["hub-header"].firstMatch
	}

	/// From the open Workspace Hub, opens the Settings Hub with a real click on its Settings button, the hub's way in, as it has no key for it.
	@MainActor
	func openSettingsFromHub(file: StaticString = #filePath, line: UInt = #line) {
		let settings = descendants(matching: .any)["hub-settings"].firstMatch
		XCTAssertTrue(settings.waitToExist(timeout: 5), "the hub offers Settings", file: file, line: line)
		settings.click()
	}

	/// Clicks a section of the open Settings Hub's list ("General", "Agent system prompt") and waits for the detail to show it.
	func openSettingsSection(_ name: String, file: StaticString = #filePath, line: UInt = #line) {
		let section = descendants(matching: .any)["settings-section-\(name)"].firstMatch
		XCTAssertTrue(section.waitToExist(timeout: 5), "the Settings Hub lists its \(name) section", file: file, line: line)
		section.click()
		let title = descendants(matching: .any)["settings-section-title"].firstMatch
		waitUntil("the detail shows \(name)", timeout: 5, file: file, line: line) { title.exists && (title.value as? String ?? title.label) == name }
	}

	/// From a launch on a fresh app state, which opens the Workspace Hub: closes it with Escape and opens a shell tab with `+`, as a user would.
	@MainActor
	func openFirstShell() {
		XCTAssertTrue(hubHeader.waitToExist(timeout: 10), "a launch with no tabs to restore opens the Workspace Hub")
		typeKey(.escape, modifierFlags: [])
		XCTAssertTrue(hubHeader.waitToDisappear(timeout: 5), "Escape closes the launch's Workspace Hub")
		openShell()
	}

	/// Opens a shell tab with `+` and waits for its label: from then on the tab is the active one, and its terminal has the keys, holding what is typed until its shell runs.
	@MainActor
	func openShell() {
		let shellTabs = staticTexts.matching(identifier: "Shell")
		let count = shellTabs.count
		buttons["New Shell"].click()
		XCTAssertTrue(shellTabs.element(boundBy: count).waitToExist(timeout: 10), "+ opens a shell tab")
	}
}

extension XCTestCase {
	/// Clicks a control that opens a menu, and waits for the menu's `item`.
	/// On a busy machine the click's release can come so long after its press that macOS takes it for the end of a
	/// press-and-hold, and closes the menu (measured: 0.5 s keeps it open, 1 s closes it), so without a menu it clicks once more.
	/// The retry is attached to the test itself: the test outcomes don't count an attachment added inside an activity.
	@MainActor
	func openMenu(of control: XCUIElement, showing item: XCUIElement, _ message: String, file: StaticString = #filePath, line: UInt = #line) {
		control.click()
		if item.waitToExist(timeout: 5) { return }
		let attachment = XCTAttachment(string: message)
		attachment.name = "Menu retry: \(message)"
		attachment.lifetime = .keepAlways
		add(attachment)
		control.click()
		XCTAssertTrue(item.waitToExist(timeout: 5), message, file: file, line: line)
	}
}

/// Wheel scrolls that go where they're aimed. XCUITest posts a scroll's events at the pointer's position, and its move to
/// the target can land after the first of them, or after all of them on a busy machine, which then go to wherever the
/// pointer was. So the pointer goes there first, and the scroll waits until the system reports it there.
extension XCUICoordinate {
	@MainActor
	func scrollWithPointer(byDeltaX deltaX: CGFloat, deltaY: CGFloat, file: StaticString = #filePath, line: UInt = #line) {
		hover()
		let target = screenPoint
		awaitPointer(in: CGRect(x: target.x - 1, y: target.y - 1, width: 2, height: 2), what: "\(target)", file: file, line: line)
		scroll(byDeltaX: deltaX, deltaY: deltaY)
	}
}

extension XCUIElement {
	/// Scrolls at XCUITest's own point for the element, the one `hover()` moves to, once the pointer is there.
	@MainActor
	func scrollWithPointer(byDeltaX deltaX: CGFloat, deltaY: CGFloat, file: StaticString = #filePath, line: UInt = #line) {
		hover()
		awaitPointer(in: frame, what: "\(frame)", file: file, line: line)
		scroll(byDeltaX: deltaX, deltaY: deltaY)
	}
}

/// Waits until the pointer is in `area` (screen points, origin top-left, as XCUITest's) and has stopped moving.
@MainActor
private func awaitPointer(in area: CGRect, what: String, file: StaticString, line: UInt) {
	func pointer() -> CGPoint {
		let location = NSEvent.mouseLocation  // origin bottom-left of the main screen
		return CGPoint(x: location.x, y: (NSScreen.screens.first?.frame.height ?? 0) - location.y)
	}
	var last = pointer()
	let deadline = Date().addingTimeInterval(10)
	while Date() < deadline {
		RunLoop.current.run(until: Date().addingTimeInterval(0.05))
		let now = pointer()
		if area.contains(now) && now == last { return }
		last = now
	}
	XCTFail("The pointer must reach \(what) before a scroll there; it is at \(last)", file: file, line: line)
}

extension XCUIApplication {
	/// Scroll the detail's margin so a nested prompt preview cannot consume the wheel events.
	@MainActor
	func scrollSettingsDetail(to control: XCUIElement) {
		let detail = scrollViews["settings-detail-scroll"].firstMatch
		for _ in 0..<30 {
			// Less than the 34 points under a page's last control (the detail's padding and its card's), which can't scroll further.
			let visible = detail.frame.insetBy(dx: 0, dy: 30)
			if visible.contains(control.frame) { return }
			let delta: CGFloat = control.frame.midY > visible.midY ? -200 : 200
			detail.coordinate(withNormalizedOffset: CGVector(dx: 0.01, dy: 0.5))
				.scrollWithPointer(byDeltaX: 0, deltaY: delta)
		}
		XCTFail("Settings control did not scroll into view: \(control.identifier)")
	}
}
