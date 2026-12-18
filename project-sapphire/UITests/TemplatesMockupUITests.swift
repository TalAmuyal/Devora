import XCTest

// TEMPORARY: the Template v2 mock-ups' captures. Removed before the PR leaves draft.
final class TemplatesMockupUITests: XCTestCase {
	@MainActor var app: XCUIApplication!
	var scratch: URL!

	override func setUpWithError() throws {
		continueAfterFailure = true
		scratch = FileManager.default.temporaryDirectory.appending(path: "templates-mockup-\(UUID().uuidString)")
		try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
	}

	@MainActor
	private func launch(dark: Bool) throws {
		let config = try writeConfigWithAProfile(in: scratch, appearance: dark ? "dark" : "light")
		let scratch: URL = self.scratch
		let work = scratch.appending(path: "Work")
		for (folder, name, text) in [
			(work, "sections/Review", "## Review\n\nRead every diff whole before you comment.\n"),
			(work, "sections/Style", "## Style\n\nShort sentences. No filler.\n"),
			(scratch, "sections/Team rules", "## Team rules\n\nWe ship on Thursdays.\n"),
		] {
			let file = folder.appending(path: "\(name).md")
			try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
			try text.write(to: file, atomically: true, encoding: .utf8)
		}
		for (folder, name, text) in [
			(work, "Devora + Review", "extends: built-in/Devora\nReview\n"),
			(work, "Reviewer", "built-in/Introduction\nStyle\nbuilt-in/The Workspace\nbuilt-in/Memory\nReview\nbuilt-in/Version Control\n"),
			(scratch, "Team", "extends: built-in/Devora\nTeam rules\n"),
		] {
			let file = folder.appending(path: "templates/\(name).template")
			try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
			try text.write(to: file, atomically: true, encoding: .utf8)
		}
		app = XCUIApplication.underTest()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		try app.useTheFakeClaude(reportingIn: scratch)
		app.launch()
		addTeardownBlock { @MainActor [app] in app?.terminate() }
		XCTAssertTrue(app.hubHeader.waitToExist(timeout: 10))
	}

	@MainActor
	private func capture(_ name: String) {
		let shot = XCTAttachment(screenshot: app.windows.firstMatch.screenshot())
		shot.name = name
		shot.lifetime = .keepAlways
		add(shot)
	}

	@MainActor
	private func element(_ identifier: String) -> XCUIElement {
		app.descendants(matching: .any)[identifier].firstMatch
	}

	@MainActor
	func testMockupSettingsLight() throws { try settings(dark: false) }

	@MainActor
	func testMockupSettingsDark() throws { try settings(dark: true) }

	@MainActor
	private func settings(dark: Bool) throws {
		try launch(dark: dark)
		let mode = dark ? "dark" : "light"
		app.openSettingsFromHubMenu()
		app.openSettingsSection("Agent Prompt")
		let templates = element("settings-agent-prompt-templates")
		XCTAssertTrue(templates.waitToExist(timeout: 10))
		app.scrollSettingsDetail(to: templates)
		element("prompt-template-builtin-Devora").click()
		XCTAssertTrue(element("prompt-template-sections").waitToExist(timeout: 5))
		capture("1-\(mode)-built-in-template")
		element("prompt-template-Devora + Review").click()
		XCTAssertTrue(element("prompt-template-section-Review").waitToExist(timeout: 5))
		capture("2-\(mode)-extending-template")
		element("prompt-template-Reviewer").click()
		XCTAssertTrue(element("prompt-template-section-Style").waitToExist(timeout: 5))
		capture("3-\(mode)-copied-template")
		element("prompt-templates-add").click()
		capture("4-\(mode)-add-menu")
		app.typeKey(.escape, modifierFlags: [])
		let card = element("agent-input-template")
		XCTAssertTrue(card.waitToExist(timeout: 5))
		app.scrollSettingsDetail(to: card)
		capture("5-\(mode)-agent-card-default-template")
	}

	@MainActor
	func testMockupNewAgentLight() throws { try newAgent(dark: false) }

	@MainActor
	func testMockupNewAgentDark() throws { try newAgent(dark: true) }

	@MainActor
	private func newAgent(dark: Bool) throws {
		try launch(dark: dark)
		let mode = dark ? "dark" : "light"
		app.typeKey("s", modifierFlags: .control)
		XCTAssertTrue(app.buttons["+ New Agent"].waitToExist(timeout: 10))
		app.typeKey("n", modifierFlags: [])
		let name = app.textFields["new-agent-name"]
		XCTAssertTrue(name.waitToExist(timeout: 10))
		name.click()
		name.typeText("Golf")
		XCTAssertTrue(element("new-agent-template-sections").waitToExist(timeout: 10))
		capture("6-\(mode)-new-agent-template-picker")
		element("new-agent-template").click()
		capture("7-\(mode)-new-agent-template-menu")
		app.typeKey(.escape, modifierFlags: [])
	}
}
