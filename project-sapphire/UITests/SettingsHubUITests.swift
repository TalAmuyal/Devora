import AppKit
import XCTest

/// The Settings Hub with real input: typing into a settings card's input, where Enter commits and the list's keys (`j`, `d`) type rather than act, none of which the test bridge can drive.
final class SettingsHubUITests: XCTestCase {
	private var scratch: URL!
	private var app: XCUIApplication!

	override func setUpWithError() throws {
		continueAfterFailure = false
		scratch = FileManager.default.temporaryDirectory.appending(path: "sapphire-uitest-\(UUID().uuidString)")
		try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
	}

	override func tearDownWithError() throws {
		try? FileManager.default.removeItem(at: scratch)
	}

	@MainActor
	func testTypingIntoACardInputCommitsOnEnterAndNeverReachesTheList() throws {
		let config = try writeConfigWithAProfile(in: scratch)
		app = XCUIApplication()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		try app.useTheFakeClaude(reportingIn: scratch)
		app.launch()
		addTeardownBlock { @MainActor [app] in app?.terminate() }
		XCTAssertTrue(app.hubHeader.waitForExistence(timeout: 10))

		app.typeKey("p", modifierFlags: .shift)
		let settings = element("settings-hub")
		XCTAssertTrue(settings.waitForExistence(timeout: 5), "P opens the Settings Hub")
		let segments = element("config-segments-terminal.default-app")
		XCTAssertTrue(segments.waitForExistence(timeout: 5), "the active profile's cards load")
		app.scrollSettingsDetail(to: segments)
		segments.radioButtons["Set"].click()

		let input = element("config-input-terminal.default-app")
		XCTAssertTrue(input.waitForExistence(timeout: 5), "Set reveals the input")
		XCTAssertTrue(waitFor(input, "hasKeyboardFocus == true"), "and gives it the focus")
		app.typeText("jdk")
		app.typeKey(.return, modifierFlags: [])

		let profileConfig = scratch.appending(path: "Work/config.json")
		XCTAssertTrue(
			waitFor(input, "value == 'jdk'"), "j and d typed into the input stay in it")
		XCTAssertFalse(element("confirmation-dialog").exists, "d typed into the input doesn't delete the profile")
		let stored = XCTNSPredicateExpectation(
			predicate: NSPredicate { _, _ in
				(try? String(contentsOf: profileConfig, encoding: .utf8))?.contains(#""default-app": "jdk""#) == true
			}, object: nil)
		XCTAssertEqual(XCTWaiter.wait(for: [stored], timeout: 5), .completed, "Enter commits the value to the profile's config")
		XCTAssertTrue(input.exists, "the list's cursor stayed on the profile")

		app.typeKey(.escape, modifierFlags: [])
		XCTAssertTrue(waitFor(input, "hasKeyboardFocus == false"), "Escape leaves the input")
		XCTAssertTrue(settings.exists, "and doesn't close the Settings Hub")
		app.typeKey("j", modifierFlags: [])
		XCTAssertTrue(element("profile-form-name").waitForExistence(timeout: 5), "out of the input, j moves to the New Profile row")
	}

	@MainActor
	func testTypingACustomClaudeModelCommitsToTheSelectedProfile() throws {
		let config = try writeConfigWithAProfile(in: scratch)
		app = XCUIApplication()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		try app.useTheFakeClaude(reportingIn: scratch)
		app.launch()
		addTeardownBlock { @MainActor [app] in app?.terminate() }
		XCTAssertTrue(app.hubHeader.waitForExistence(timeout: 10))
		app.typeKey("p", modifierFlags: .shift)
		let segments = element("claude-segments-opus-model")
		XCTAssertTrue(segments.waitForExistence(timeout: 5), app.debugDescription)
		segments.radioButtons["Custom"].click()
		let input = element("claude-input-opus-model")
		XCTAssertTrue(input.waitForExistence(timeout: 5))
		XCTAssertTrue(waitFor(input, "hasKeyboardFocus == true"))
		app.typeKey("a", modifierFlags: .command)
		app.typeText("custom-jdk-model")
		app.typeKey(.return, modifierFlags: [])
		let profileConfig = scratch.appending(path: "Work/config.json")
		let saved = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
			guard let data = try? Data(contentsOf: profileConfig),
			      let config = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
			else { return false }
			return (config["claude"] as? [String: String])?["opus-model"] == "custom-jdk-model"
		}, object: nil)
		XCTAssertEqual(XCTWaiter.wait(for: [saved], timeout: 5), .completed)
		XCTAssertTrue(waitFor(input, "value == 'custom-jdk-model'"))
		XCTAssertFalse(element("confirmation-dialog").exists, "j and d typed into the model id stay in the field")
		let user = try JSONSerialization.jsonObject(with: Data(contentsOf: config)) as? [String: Any]
		XCTAssertNil(user?["claude"], "editing a profile leaves User Defaults alone")
		let screenshot = XCTAttachment(screenshot: app.screenshot())
		screenshot.name = "Claude Launch Settings — custom model"
		screenshot.lifetime = .keepAlways
		add(screenshot)
	}

	/// At the window's default size, its narrowest, the list starts at its set width and the detail takes the rest, as
	/// wide as its widest control needs: neither the card nor a page change moves the split.
	@MainActor
	func testTheDetailStaysInItsPaneWhenACustomFieldOpens() throws {
		let config = try writeConfigWithAProfile(in: scratch)
		app = XCUIApplication()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		try app.useTheFakeClaude(reportingIn: scratch)
		app.launch()
		addTeardownBlock { @MainActor [app] in app?.terminate() }
		XCTAssertTrue(app.hubHeader.waitForExistence(timeout: 10))
		app.typeKey("p", modifierFlags: .shift)
		let segments = element("claude-segments-opus-model")
		XCTAssertTrue(segments.waitForExistence(timeout: 5) && element("claude-segments-effort").exists, "the active profile's Claude card loads")
		let detail = element("settings-detail-scroll")
		let window = app.windows.firstMatch.frame
		let opened = detail.frame
		XCTAssertTrue(window.contains(opened), "The detail \(opened) must be inside the window \(window)")
		XCTAssertGreaterThanOrEqual(
			opened.width, element("claude-settings-card").frame.width, "The Claude card must fit its detail, Effort included")

		segments.radioButtons["Custom"].click()
		XCTAssertTrue(element("claude-input-opus-model").waitForExistence(timeout: 5), "Custom reveals the field")
		XCTAssertEqual(detail.frame, opened, "Opening a Custom field must not move or widen the detail")
		app.typeKey(.escape, modifierFlags: [])
		segments.radioButtons["Default"].click()
		XCTAssertTrue(element("claude-input-opus-model").waitForNonExistence(timeout: 5), "Default hides the field")
		XCTAssertEqual(detail.frame, opened, "Closing it must not either")

		// The New Profile page has no Claude card, and needs less room: the list keeps its width all the same.
		app.typeKey("j", modifierFlags: [])
		XCTAssertTrue(element("profile-form-name").waitForExistence(timeout: 5), "j moves to the New Profile row")
		XCTAssertEqual(detail.frame, opened, "The New Profile page must keep the same split")
		app.typeKey("k", modifierFlags: [])
		XCTAssertTrue(segments.waitForExistence(timeout: 5), "k moves back to the profile")
		XCTAssertEqual(detail.frame, opened, "And so must the profile, again")
	}

	/// Opened straight onto "New Profile…", the one page without a Claude card on screen first, the list has its set
	/// width already: moving to the profile keeps the split.
	@MainActor
	func testOpeningOnNewProfileGivesTheSplitAProfileNeeds() throws {
		let config = try writeConfigWithAProfile(in: scratch)
		app = XCUIApplication()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		let inputTrace = scratch.appending(path: "input-trace.log")
		app.launchEnvironment["DEVORA_INPUT_TRACE"] = inputTrace.path
		app.allowSlowShiftDoubleTaps()
		try app.useTheFakeClaude(reportingIn: scratch)
		app.launch()
		addTeardownBlock { @MainActor [app] in app?.terminate() }
		XCTAssertTrue(app.hubHeader.waitForExistence(timeout: 10))
		// The palette opens only with no window surface up: the launch's Workspace Hub closes first.
		app.typeKey(.escape, modifierFlags: [])
		XCTAssertTrue(app.hubHeader.waitForNonExistence(timeout: 5), "Escape closes the launch's Workspace Hub")
		shiftShift(
			in: app, typing: "New Profile", opens: element("command-palette-search"), inputTrace: inputTrace,
			failure: "Shift-Shift must open the command palette")
		app.typeKey(.return, modifierFlags: [])
		XCTAssertTrue(element("profile-form-name").waitForExistence(timeout: 10), "The palette's New Profile opens its page")
		let detail = element("settings-detail-scroll")
		let window = app.windows.firstMatch.frame
		let opened = detail.frame
		XCTAssertTrue(window.contains(opened), "The detail \(opened) must be inside the window \(window)")

		app.typeKey("k", modifierFlags: [])
		XCTAssertTrue(element("claude-segments-effort").waitForExistence(timeout: 5), "k moves to the profile, with its Claude card")
		XCTAssertEqual(detail.frame, opened, "The profile's page must keep the split New Profile opened with")
		XCTAssertGreaterThanOrEqual(opened.width, element("claude-settings-card").frame.width, "The Claude card must fit it")
	}

	/// The list starts at its set width, which is its minimum; the divider widens it only as far as the detail's content
	/// can spare, keeping the detail and its card inside the window; and the window's size never moves it. What a name
	/// gets isn't asserted: each row is one element for VoiceOver, so its name has no frame of its own here.
	@MainActor
	func testTheListStartsAtItsSetWidthAndTheDividerStopsWhereTheDetailNeedsIt() throws {
		let config = try writeConfigWithProfiles(["Work", "Client Projects — Payments Platform Team"])
		app = XCUIApplication()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		try app.useTheFakeClaude(reportingIn: scratch)
		app.launch()
		addTeardownBlock { @MainActor [app] in app?.terminate() }
		XCTAssertTrue(app.hubHeader.waitForExistence(timeout: 10))
		app.typeKey("p", modifierFlags: .shift)
		XCTAssertTrue(element("claude-segments-effort").waitForExistence(timeout: 5), "the active profile's Claude card loads")
		let window = app.windows.firstMatch
		let detail = element("settings-detail-scroll")
		let divider = app.splitters.allElementsBoundByIndex.first { abs($0.frame.maxX - detail.frame.minX) < 3 }
		let splitter = try XCTUnwrap(divider, "The Settings Hub's divider must be beside the detail")
		func list() -> CGFloat { detail.frame.minX - window.frame.minX }
		let started = list()

		// macOS needs the mouse API for a drag: XCUITest's press API synthesizes touch.
		splitter.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
			.click(forDuration: 0.1, thenDragTo: window.coordinate(withNormalizedOffset: CGVector(dx: 0.01, dy: 0.5)))
		XCTAssertEqual(list(), started, "The list's set width is also its minimum")

		splitter.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
			.click(forDuration: 0.1, thenDragTo: window.coordinate(withNormalizedOffset: CGVector(dx: 0.99, dy: 0.5)))
		XCTAssertTrue(waitUntil { list() > started }, "The divider drags the list wider")
		let widened = list()
		XCTAssertTrue(window.frame.contains(detail.frame), "The detail \(detail.frame) stays inside the window \(window.frame)")
		XCTAssertLessThanOrEqual(
			element("claude-settings-card").frame.maxX, detail.frame.maxX, "And so does its Claude card, at the divider's limit")

		// The window's edge is grabbed just outside it, so it must stay on the screen: a CI runner's screen leaves little
		// room beside the window.
		let narrowest = window.frame.width
		let screen = NSScreen.main?.frame ?? .zero
		let room = screen.maxX - window.frame.maxX - 10
		XCTAssertGreaterThan(room, 20, "The screen \(screen) must leave room to widen the window \(window.frame)")
		let edge = window.coordinate(withNormalizedOffset: CGVector(dx: 1, dy: 0.5)).withOffset(CGVector(dx: 2, dy: 0))
		edge.click(forDuration: 0.1, thenDragTo: edge.withOffset(CGVector(dx: min(200, room), dy: 0)))
		XCTAssertTrue(waitUntil { window.frame.width > narrowest }, "The window's edge widens it: \(window.frame) on \(screen)")
		XCTAssertEqual(list(), widened, "A wider window gives the detail the room, not the list")
		let back = window.coordinate(withNormalizedOffset: CGVector(dx: 1, dy: 0.5)).withOffset(CGVector(dx: 2, dy: 0))
		back.click(forDuration: 0.1, thenDragTo: back.withOffset(CGVector(dx: -min(200, room) - 100, dy: 0)))
		XCTAssertTrue(
			waitUntil { window.frame.width == narrowest },
			"The window narrows back to its minimum, \(narrowest): \(window.frame) on \(screen)")
		XCTAssertEqual(list(), widened, "And the list is where it was")
		XCTAssertTrue(window.frame.contains(detail.frame), "With the detail still inside the window")
	}

	/// A global config with one profile per name, each with no repos and no workspaces.
	private func writeConfigWithProfiles(_ names: [String]) throws -> URL {
		let paths = try names.enumerated().map { index, name in
			let profile = scratch.appending(path: "profile-\(index)")
			for subdirectory in ["repos", "workspaces"] {
				try FileManager.default.createDirectory(at: profile.appending(path: subdirectory), withIntermediateDirectories: true)
			}
			let config = try JSONSerialization.data(withJSONObject: ["name": name])
			try config.write(to: profile.appending(path: "config.json"))
			return profile.path
		}
		let config = scratch.appending(path: "config.json")
		try JSONSerialization.data(withJSONObject: ["repo-update": ["enabled": false], "profiles": paths]).write(to: config)
		return config
	}

	@MainActor
	private func waitUntil(_ condition: @escaping () -> Bool) -> Bool {
		XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in condition() }, object: nil)], timeout: 5) == .completed
	}

	/// The Models card's sheet is the Settings Hub's first: a window of its own, so the hub's keys (`j`, `k`, `d`, `n`,
	/// `q`) typed into its fields are text, Return saves it, and Escape closes the sheet and not the hub.
	@MainActor
	func testTheModelSheetKeepsTheHubsKeysAndReturnSavesAndEscapeClosesOnlyTheSheet() throws {
		let config = try writeConfigWithAProfile(in: scratch)
		app = XCUIApplication()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		try app.useTheFakeClaude(reportingIn: scratch)
		app.launch()
		addTeardownBlock { @MainActor [app] in app?.terminate() }
		XCTAssertTrue(app.hubHeader.waitForExistence(timeout: 10))

		app.typeKey("p", modifierFlags: .shift)
		let settings = element("settings-hub")
		XCTAssertTrue(settings.waitForExistence(timeout: 5), "P opens the Settings Hub")
		let add = element("model-entry-add")
		XCTAssertTrue(add.waitForExistence(timeout: 5), "the active profile's Models card loads")
		app.scrollSettingsDetail(to: add)
		add.click()

		let sheet = element("model-entry-sheet")
		XCTAssertTrue(sheet.waitForExistence(timeout: 5), "Add opens the sheet")
		let id = element("model-entry-id")
		XCTAssertTrue(waitFor(id, "hasKeyboardFocus == true"), "with the focus in Model ID")
		app.typeText("jdk.qn")
		XCTAssertTrue(waitFor(id, "value == 'jdk.qn'"), "the hub's keys typed into the field stay in it")
		XCTAssertTrue(settings.exists, "q doesn't close the Settings Hub")
		XCTAssertFalse(element("confirmation-dialog").exists, "d doesn't delete the profile")
		XCTAssertFalse(element("profile-form-name").exists, "n and j don't go to the New Profile form")
		for (field, text) in [("model-entry-name", "Dq"), ("model-entry-family", "kj"), ("model-entry-version", "2")] {
			app.typeKey(.tab, modifierFlags: [])
			XCTAssertTrue(waitFor(element(field), "hasKeyboardFocus == true"), "Tab moves to \(field)")
			app.typeText(text)
		}
		app.typeKey(.return, modifierFlags: [])

		XCTAssertTrue(waitFor(sheet, "exists == false"), "Return saves and closes the sheet")
		let row = element("model-entry-row-jdk.qn")
		XCTAssertTrue(row.waitForExistence(timeout: 5), "the saved model is listed")
		let profileConfig = scratch.appending(path: "Work/config.json")
		XCTAssertEqual(
			try String(contentsOf: profileConfig, encoding: .utf8).contains(#""id": "jdk.qn""#), true, "and written to the profile's config")

		app.scrollSettingsDetail(to: row)
		row.doubleClick()
		XCTAssertTrue(sheet.waitForExistence(timeout: 5), "a double click edits the model")
		app.typeKey(.escape, modifierFlags: [])
		XCTAssertTrue(waitFor(sheet, "exists == false"), "Escape closes the sheet")
		XCTAssertTrue(settings.exists, "and not the Settings Hub")
		XCTAssertTrue(row.exists, "with the model as it was")
	}

	@MainActor
	private func waitFor(_ element: XCUIElement, _ predicate: String) -> Bool {
		XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: NSPredicate(format: predicate), object: element)], timeout: 5) == .completed
	}

	@MainActor
	private func element(_ identifier: String) -> XCUIElement {
		app.descendants(matching: .any)[identifier].firstMatch
	}
}
