import XCTest

final class AgentSettingsUITests: XCTestCase {
	/// The app on the "Work" profile's Agent system prompt section, and that profile's config file.
	@MainActor
	private func openAgentSystemPrompt() throws -> (app: XCUIApplication, profileConfig: URL) {
		let scratch = FileManager.default.temporaryDirectory.appending(path: "sapphire-agent-settings-\(UUID().uuidString)")
		try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
		let config = try writeConfigWithAProfile(in: scratch)
		let profileConfig = scratch.appending(path: "Work/config.json")
		let templates = scratch.appending(path: "Work/templates")
		try FileManager.default.createDirectory(at: templates, withIntermediateDirectories: true)
		try "extends: built-in/Devora\n".write(to: templates.appending(path: "Mine.template"), atomically: true, encoding: .utf8)
		let app = XCUIApplication.underTest()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		try app.useTheFakeClaude(reportingIn: scratch)
		app.launch()
		addTeardownBlock { @MainActor in
			app.terminate()
			try? FileManager.default.removeItem(at: scratch)
		}
		XCTAssertTrue(app.hubHeader.waitToExist(timeout: 10), "The initial hub must load")
		app.openSettingsFromHub()
		app.openSettingsSection("Agent system prompt")
		return (app, profileConfig)
	}

	@MainActor
	func testAMultilineInputIsSavedVerbatim() throws {
		continueAfterFailure = false
		let (app, profileConfig) = try openAgentSystemPrompt()
		let roleMode = app.descendants(matching: .any)["agent-mode-role"].firstMatch
		XCTAssertTrue(roleMode.waitToExist(timeout: 10), "The profile's Variables card must load")
		let preview = app.descendants(matching: .any)["agent-settings-preview-text"].firstMatch
		XCTAssertTrue(preview.waitToExist(timeout: 10), "The profile draws its saved prompt preview")
		XCTAssertTrue((preview.value as? String ?? preview.label).contains("/Work/agent-spaces/<name>"), "The preview uses this profile's space path")
		app.scrollSettingsDetail(to: roleMode)
		roleMode.radioButtons["Set"].click()
		let role = app.textViews["agent-input-role"]
		XCTAssertTrue(role.waitToExist(timeout: 5), "Set reveals the multiline editor")
		role.click()
		app.typeKey("a", modifierFlags: .command)
		app.typeText("jdk")
		app.typeKey(.return, modifierFlags: [])
		app.typeKey(.return, modifierFlags: .shift)
		app.typeText("next")
		let expected = "jdk\n\nnext"
		XCTAssertEqual(role.value as? String, expected, "Both Return keys insert newlines")
		XCTAssertNil(try agentConfig(profileConfig)["role"], "Typing and Return keep the draft unsaved")
		XCTAssertFalse(app.descendants(matching: .any)["confirmation-dialog"].firstMatch.exists, "d typed into the editor stays text")
		// Save is under the editor, below the detail's visible part: brought into view first, since XCUITest's own scroll is posted where the pointer rests, on the editor.
		let save = app.buttons["agent-save-role"]
		app.scrollSettingsDetail(to: save)
		save.click()
		waitUntil("Save writes multiline text verbatim", timeout: 10) {
			(try? self.agentConfig(profileConfig)["role"] as? String) == expected
		}
	}

	@MainActor
	func testTheTemplatesListSetsAndResetsTheDefault() throws {
		continueAfterFailure = false
		let (app, profileConfig) = try openAgentSystemPrompt()
		let mine = app.descendants(matching: .any)["prompt-template-Mine"].firstMatch
		XCTAssertTrue(mine.waitToExist(timeout: 10), "The list has the profile's template")
		app.scrollSettingsDetail(to: mine)
		mine.click()
		let makeDefault = app.buttons["prompt-templates-make-default"].firstMatch
		waitUntil("A template that isn't the default can become it", timeout: 5) { makeDefault.exists && makeDefault.isEnabled }
		app.scrollSettingsDetail(to: makeDefault)
		makeDefault.click()
		waitUntil("Make default writes the default template", timeout: 10) {
			(try? self.agentConfig(profileConfig)["template"] as? String) == "profile/Mine"
		}
		waitUntil("The default can't be made so again", timeout: 5) { !makeDefault.isEnabled }
		let builtin = app.descendants(matching: .any)["prompt-template-builtin-Devora"].firstMatch
		app.scrollSettingsDetail(to: builtin)
		builtin.click()
		waitUntil("The User Defaults' default can be made this profile's own", timeout: 5) { makeDefault.isEnabled }
		app.scrollSettingsDetail(to: makeDefault)
		makeDefault.click()
		waitUntil("Which stores it, though it's the same as the User Defaults'", timeout: 10) {
			(try? self.agentConfig(profileConfig)["template"] as? String) == "built-in/Devora"
		}
		let reset = app.buttons["prompt-templates-reset-default"].firstMatch
		app.scrollSettingsDetail(to: reset)
		reset.click()
		waitUntil("Reset has the profile follow the User Defaults again", timeout: 10) {
			(try? self.agentConfig(profileConfig))?["template"] == nil
		}
		XCTAssertFalse(app.descendants(matching: .any)["agent-mode-template-file"].firstMatch.exists, "A template file shows only while one is set")
	}

	private func agentConfig(_ file: URL) throws -> [String: Any] {
		let root = try JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [String: Any]
		return root?["agent"] as? [String: Any] ?? [:]
	}
}
