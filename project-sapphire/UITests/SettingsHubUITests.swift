import AppKit
import XCTest

/// The Settings Hub with real input: typing into a settings card's input, where Enter commits and letters type rather than act, none of which the test bridge can drive.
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
		app = XCUIApplication.underTest()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		try app.useTheFakeClaude(reportingIn: scratch)
		app.launch()
		addTeardownBlock { @MainActor [app] in app?.terminate() }
		XCTAssertTrue(app.hubHeader.waitToExist(timeout: 10), "the Workspace Hub shows at launch")

		app.openSettingsFromHub()
		let settings = element("settings-hub")
		XCTAssertTrue(settings.waitToExist(timeout: 5), "the hub's Settings button opens the Settings Hub")
		let segments = element("config-segments-terminal.default-app")
		XCTAssertTrue(segments.waitToExist(timeout: 5), "the active profile's cards load")
		app.scrollSettingsDetail(to: segments)
		segments.radioButtons["Set"].click()

		let input = element("config-input-terminal.default-app")
		XCTAssertTrue(input.waitToExist(timeout: 5), "Set reveals the input")
		waitUntil("and gives it the focus", timeout: 5) { input.matches("hasKeyboardFocus == true") }
		app.typeText("jdk")
		app.typeKey(.return, modifierFlags: [])

		let profileConfig = scratch.appending(path: "Work/config.json")
		waitUntil("j and d typed into the input stay in it", timeout: 5) { input.matches("value == 'jdk'") }
		XCTAssertFalse(element("confirmation-dialog").exists, "d typed into the input doesn't delete the profile")
		waitUntil("Enter commits the value to the profile's config", timeout: 5) {
			(try? String(contentsOf: profileConfig, encoding: .utf8))?.contains(#""default-app": "jdk""#) == true
		}
		XCTAssertTrue(input.exists, "the list's cursor stayed on the profile")

		app.typeKey(.escape, modifierFlags: [])
		waitUntil("Escape leaves the input", timeout: 5) { input.matches("hasKeyboardFocus == false") }
		XCTAssertTrue(settings.exists, "and doesn't close the Settings Hub")
		// The page has the keys again: q closes it rather than typing into the input.
		app.typeKey("q", modifierFlags: [])
		XCTAssertTrue(settings.waitToDisappear(timeout: 5), "out of the input, q closes the Settings Hub")
	}

	@MainActor
	func testASpellFileNeovimWouldRefuseSaysWhyUnderItsInput() throws {
		let config = try writeConfigWithAProfile(in: scratch)
		app = XCUIApplication.underTest()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		try app.useTheFakeClaude(reportingIn: scratch)
		app.launch()
		addTeardownBlock { @MainActor [app] in app?.terminate() }
		XCTAssertTrue(app.hubHeader.waitToExist(timeout: 10), "the Workspace Hub shows at launch")

		app.openSettingsFromHub()
		let segments = element("config-segments-agent.prompt-editor-spell-file")
		XCTAssertTrue(segments.waitToExist(timeout: 5), "the Agent chat card has the Spell file row")
		app.scrollSettingsDetail(to: segments)
		segments.radioButtons["Set"].click()
		let input = element("config-input-agent.prompt-editor-spell-file")
		waitUntil("Set gives the input the focus", timeout: 5) { input.matches("hasKeyboardFocus == true") }
		app.typeText("~/w.add")
		app.typeKey(.return, modifierFlags: [])

		let problem = element("config-problem-agent.prompt-editor-spell-file")
		XCTAssertTrue(problem.waitToExist(timeout: 5), "a name Neovim wouldn't read is flagged under the input")
		XCTAssertTrue((problem.value as? String ?? problem.label).contains(".utf-8.add"), "and says why: \(problem.label)")
		segments.radioButtons["Default"].click()
		XCTAssertTrue(problem.waitToDisappear(timeout: 5), "Devora's own list has no problem")
	}

	@MainActor
	func testTypingACustomClaudeModelCommitsToTheSelectedProfile() throws {
		let config = try writeConfigWithAProfile(in: scratch)
		app = XCUIApplication.underTest()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		try app.useTheFakeClaude(reportingIn: scratch)
		app.launch()
		addTeardownBlock { @MainActor [app] in app?.terminate() }
		XCTAssertTrue(app.hubHeader.waitToExist(timeout: 10), "the Workspace Hub shows at launch")
		app.openSettingsFromHub()
		app.openSettingsSection("Models")
		let segments = element("claude-segments-opus-model")
		XCTAssertTrue(segments.waitToExist(timeout: 5), app.debugDescription)
		app.scrollSettingsDetail(to: segments)
		segments.radioButtons["Custom"].click()
		let input = element("claude-input-opus-model")
		XCTAssertTrue(input.waitToExist(timeout: 5), "Custom shows the model input")
		waitUntil("Custom gives the model input the focus", timeout: 5) { input.matches("hasKeyboardFocus == true") }
		app.typeKey("a", modifierFlags: .command)
		app.typeText("custom-jdk-model")
		app.typeKey(.return, modifierFlags: [])
		let profileConfig = scratch.appending(path: "Work/config.json")
		waitUntil("Enter commits the custom model to the profile's config", timeout: 5) {
			guard let data = try? Data(contentsOf: profileConfig),
			      let config = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
			else { return false }
			return (config["claude"] as? [String: String])?["opus-model"] == "custom-jdk-model"
		}
		waitUntil("The input keeps the custom model", timeout: 5) { input.matches("value == 'custom-jdk-model'") }
		XCTAssertFalse(element("confirmation-dialog").exists, "j and d typed into the model id stay in the field")

		let command = element("claude-segments-command")
		app.scrollSettingsDetail(to: command)
		command.radioButtons["Custom"].click()
		let commandInput = element("claude-input-command")
		waitUntil("the other card's field gets the focus", timeout: 5) { commandInput.matches("hasKeyboardFocus == true") }
		app.scrollSettingsDetail(to: input)
		input.click()
		waitUntil("a click takes it back", timeout: 5) { input.matches("hasKeyboardFocus == true") }
		app.scrollSettingsDetail(to: commandInput)
		commandInput.click()
		waitUntil("and across again", timeout: 5) { commandInput.matches("hasKeyboardFocus == true") }
		app.typeText("jd")
		waitUntil("The focus stays for typing", timeout: 5) { (commandInput.value as? String)?.contains("jd") == true }
		let user = try JSONSerialization.jsonObject(with: Data(contentsOf: config)) as? [String: Any]
		XCTAssertNil(user?["claude"], "editing a profile leaves User Defaults alone")
		let screenshot = XCTAttachment(screenshot: app.screenshot())
		screenshot.name = "Tiers — custom model"
		screenshot.lifetime = .keepAlways
		add(screenshot)
	}

	@MainActor
	func testASectionOpensAtItsTop() throws {
		let config = try writeConfigWithAProfile(in: scratch)
		app = XCUIApplication.underTest()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		try app.useTheFakeClaude(reportingIn: scratch)
		app.launch()
		addTeardownBlock { @MainActor [app] in app?.terminate() }
		XCTAssertTrue(app.hubHeader.waitToExist(timeout: 10), "the Workspace Hub shows at launch")
		app.openSettingsFromHub()
		app.openSettingsSection("Models")
		let tiers = element("claude-tiers-card")
		XCTAssertTrue(tiers.waitToExist(timeout: 5), "the Tiers card is Models' first")
		let top = tiers.frame.minY
		app.scrollSettingsDetail(to: element("model-entry-add"))
		XCTAssertLessThan(tiers.frame.minY, top, "Models is scrolled")
		app.openSettingsSection("Repos")
		app.openSettingsSection("Models")
		waitUntil("Models opens at its top again", timeout: 5) { tiers.exists && tiers.frame.minY == top }
	}

	/// At the window's default size, its narrowest, the list starts at its set width and the detail takes the rest, as
	/// wide as its widest control needs: neither the card nor a page change moves the split.
	@MainActor
	func testTheDetailStaysInItsPaneWhenACustomFieldOpens() throws {
		let config = try writeConfigWithAProfile(in: scratch)
		app = XCUIApplication.underTest()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		try app.useTheFakeClaude(reportingIn: scratch)
		app.launch()
		addTeardownBlock { @MainActor [app] in app?.terminate() }
		XCTAssertTrue(app.hubHeader.waitToExist(timeout: 10), "the Workspace Hub shows at launch")
		app.openSettingsFromHub()
		app.openSettingsSection("Models")
		let segments = element("claude-segments-opus-model")
		XCTAssertTrue(segments.waitToExist(timeout: 5) && element("claude-picker-effort").exists, "the active profile's Claude cards load")
		let detail = element("settings-detail-scroll")
		let window = app.windows.firstMatch.frame
		let opened = detail.frame
		XCTAssertTrue(window.contains(opened), "The detail \(opened) must be inside the window \(window)")
		XCTAssertGreaterThanOrEqual(
			opened.width, element("claude-tiers-card").frame.width, "The Tiers card must fit its detail")

		app.scrollSettingsDetail(to: segments)
		segments.radioButtons["Custom"].click()
		XCTAssertTrue(element("claude-input-opus-model").waitToExist(timeout: 5), "Custom reveals the field")
		XCTAssertEqual(detail.frame, opened, "Opening a Custom field must not move or widen the detail")
		// The field's suggestions menu opens by itself once the field has the focus and the model list has loaded,
		// whichever comes second: on a cold lookup, seconds after Custom. While it's open, XCUITest clicks nothing in the
		// window, and only Escape closes it, so the test waits for it before the Escape. It is found by its section's title,
		// the menu's own content: XCUITest sees the menu as a window locally, but CI reported it as an `Other`. By label,
		// of any type: `staticTexts` doesn't match it, though the tree's description calls it a StaticText.
		// The budget is past the core's 30 s for the model lookup (`PROBE_TIMEOUT`).
		let menu = app.descendants(matching: .any).matching(NSPredicate(format: "label == %@", "Model IDs")).firstMatch
		XCTAssertTrue(menu.waitToExist(timeout: 35), "The Custom field's suggestions menu didn't open")
		app.typeKey(.escape, modifierFlags: [])
		XCTAssertTrue(menu.waitToDisappear(timeout: 5), "Escape closes the suggestions menu")
		segments.radioButtons["Default"].click()
		XCTAssertTrue(element("claude-input-opus-model").waitToDisappear(timeout: 5), "Default hides the field")
		XCTAssertEqual(detail.frame, opened, "Closing it must not either")

		// The New Profile page has no Claude card, and needs less room: the list keeps its width all the same.
		element("settings-row-new-profile").click()
		XCTAssertTrue(element("profile-form-name").waitToExist(timeout: 5), "the New Profile row opens its form")
		XCTAssertEqual(detail.frame, opened, "The New Profile page must keep the same split")
		element("settings-row-profile-Work").click()
		XCTAssertTrue(segments.waitToExist(timeout: 5), "the profile's row shows its settings again")
		XCTAssertEqual(detail.frame, opened, "And so must the profile, again")
	}

	/// Opened straight onto "New Profile…", the one page without a Claude card on screen first, the list has its set
	/// width already: moving to the profile keeps the split.
	@MainActor
	func testOpeningOnNewProfileGivesTheSplitAProfileNeeds() throws {
		let config = try writeConfigWithAProfile(in: scratch)
		app = XCUIApplication.underTest()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		app.allowSlowShiftDoubleTaps()
		try app.useTheFakeClaude(reportingIn: scratch)
		app.launch()
		addTeardownBlock { @MainActor [app] in app?.terminate() }
		XCTAssertTrue(app.hubHeader.waitToExist(timeout: 10), "the Workspace Hub shows at launch")
		// The palette opens only with no window surface up: the launch's Workspace Hub closes first.
		app.typeKey(.escape, modifierFlags: [])
		XCTAssertTrue(app.hubHeader.waitToDisappear(timeout: 5), "Escape closes the launch's Workspace Hub")
		shiftShift(
			in: app, typing: "New Profile", opens: element("command-palette-search"),
			failure: "Shift-Shift must open the command palette")
		app.typeKey(.return, modifierFlags: [])
		XCTAssertTrue(element("profile-form-name").waitToExist(timeout: 10), "The palette's New Profile opens its page")
		let detail = element("settings-detail-scroll")
		let window = app.windows.firstMatch.frame
		let opened = detail.frame
		XCTAssertTrue(window.contains(opened), "The detail \(opened) must be inside the window \(window)")

		element("settings-row-profile-Work").click()
		app.openSettingsSection("Models")
		XCTAssertTrue(element("claude-picker-effort").waitToExist(timeout: 5), "the profile shows its Claude cards")
		XCTAssertEqual(detail.frame, opened, "The profile's page must keep the split New Profile opened with")
		XCTAssertGreaterThanOrEqual(opened.width, element("claude-tiers-card").frame.width, "The Claude card must fit it")
	}

	/// The list starts at its set width, which is its minimum; the divider widens it only as far as the detail's content
	/// can spare, keeping the detail and its card inside the window; and the window's size never moves it. What a name
	/// gets isn't asserted: each row is one element for VoiceOver, so its name has no frame of its own here.
	@MainActor
	func testTheListStartsAtItsSetWidthAndTheDividerStopsWhereTheDetailNeedsIt() throws {
		let config = try writeConfigWithProfiles(["Work", "Client Projects — Payments Platform Team"])
		app = XCUIApplication.underTest()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		try app.useTheFakeClaude(reportingIn: scratch)
		app.launch()
		addTeardownBlock { @MainActor [app] in app?.terminate() }
		XCTAssertTrue(app.hubHeader.waitToExist(timeout: 10), "the Workspace Hub shows at launch")
		app.openSettingsFromHub()
		app.openSettingsSection("Models")
		XCTAssertTrue(element("claude-picker-effort").waitToExist(timeout: 5), "the active profile's Claude card loads")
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
		waitUntil("The divider drags the list wider", timeout: 5) { list() > started }
		let widened = list()
		XCTAssertTrue(window.frame.contains(detail.frame), "The detail \(detail.frame) stays inside the window \(window.frame)")
		XCTAssertLessThanOrEqual(
			element("claude-tiers-card").frame.maxX, detail.frame.maxX, "And so does its Claude card, at the divider's limit")

		// The window's edge is grabbed just outside it, so it must stay on the screen: a CI runner's screen leaves little
		// room beside the window.
		let narrowest = window.frame.width
		let screen = NSScreen.main?.frame ?? .zero
		let room = screen.maxX - window.frame.maxX - 10
		XCTAssertGreaterThan(room, 20, "The screen \(screen) must leave room to widen the window \(window.frame)")
		let edge = window.coordinate(withNormalizedOffset: CGVector(dx: 1, dy: 0.5)).withOffset(CGVector(dx: 2, dy: 0))
		edge.click(forDuration: 0.1, thenDragTo: edge.withOffset(CGVector(dx: min(200, room), dy: 0)))
		waitUntil("The window's edge widens it: \(window.frame) on \(screen)", timeout: 5) { window.frame.width > narrowest }
		XCTAssertEqual(list(), widened, "A wider window gives the detail the room, not the list")
		let back = window.coordinate(withNormalizedOffset: CGVector(dx: 1, dy: 0.5)).withOffset(CGVector(dx: 2, dy: 0))
		back.click(forDuration: 0.1, thenDragTo: back.withOffset(CGVector(dx: -min(200, room) - 100, dy: 0)))
		waitUntil("The window narrows back to its minimum, \(narrowest): \(window.frame) on \(screen)", timeout: 5) {
			window.frame.width == narrowest
		}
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

	/// The Custom models card's sheet is the Settings Hub's first: a window of its own, so the hub's keys (`j`, `k`, `d`, `n`,
	/// `q`) typed into its fields are text, Return saves it, and Escape closes the sheet and not the hub.
	@MainActor
	func testTheModelSheetKeepsTheHubsKeysAndReturnSavesAndEscapeClosesOnlyTheSheet() throws {
		let config = try writeConfigWithAProfile(in: scratch)
		app = XCUIApplication.underTest()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		try app.useTheFakeClaude(reportingIn: scratch)
		app.launch()
		addTeardownBlock { @MainActor [app] in app?.terminate() }
		XCTAssertTrue(app.hubHeader.waitToExist(timeout: 10), "the Workspace Hub shows at launch")

		app.openSettingsFromHub()
		let settings = element("settings-hub")
		XCTAssertTrue(settings.waitToExist(timeout: 5), "the hub's Settings button opens the Settings Hub")
		app.openSettingsSection("Models")
		let add = element("model-entry-add")
		XCTAssertTrue(add.waitToExist(timeout: 5), "the active profile's Custom models card loads")
		app.scrollSettingsDetail(to: add)
		add.click()

		let sheet = element("model-entry-sheet")
		XCTAssertTrue(sheet.waitToExist(timeout: 5), "Add opens the sheet")
		let id = element("model-entry-id")
		waitUntil("with the focus in Model ID", timeout: 5) { id.matches("hasKeyboardFocus == true") }
		app.typeText("jdk.qn")
		waitUntil("the hub's keys typed into the field stay in it", timeout: 5) { id.matches("value == 'jdk.qn'") }
		XCTAssertTrue(settings.exists, "q doesn't close the Settings Hub")
		XCTAssertFalse(element("confirmation-dialog").exists, "d doesn't delete the profile")
		XCTAssertFalse(element("profile-form-name").exists, "n and j don't go to the New Profile form")
		for (field, text) in [("model-entry-name", "Dq"), ("model-entry-family", "kj"), ("model-entry-version", "2")] {
			app.typeKey(.tab, modifierFlags: [])
			waitUntil("Tab moves to \(field)", timeout: 5) { element(field).matches("hasKeyboardFocus == true") }
			app.typeText(text)
		}
		app.typeKey(.return, modifierFlags: [])

		waitUntil("Return saves and closes the sheet", timeout: 5) { !sheet.exists }
		let row = element("model-entry-row-jdk.qn")
		XCTAssertTrue(row.waitToExist(timeout: 5), "the saved model is listed")
		let profileConfig = scratch.appending(path: "Work/config.json")
		XCTAssertEqual(
			try String(contentsOf: profileConfig, encoding: .utf8).contains(#""id": "jdk.qn""#), true, "and written to the profile's config")

		app.scrollSettingsDetail(to: row)
		row.doubleClick()
		XCTAssertTrue(sheet.waitToExist(timeout: 5), "a double click edits the model")
		app.typeKey(.escape, modifierFlags: [])
		waitUntil("Escape closes the sheet", timeout: 5) { !sheet.exists }
		XCTAssertTrue(settings.exists, "and not the Settings Hub")
		XCTAssertTrue(row.exists, "with the model as it was")
	}

	@MainActor
	private func element(_ identifier: String) -> XCUIElement {
		app.descendants(matching: .any)[identifier].firstMatch
	}
}
