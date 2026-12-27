import AppKit
import XCTest

/// The sections editor, in the Settings Hub's Agent system prompt section, with real input: keys typed into its name field and
/// its editor stay text there, and leaving asks before discarding what isn't saved, none of which the test bridge can drive.
final class PromptSectionsUITests: XCTestCase {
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
	func testASectionTypedOnThePageIsAskedAboutOnEscapeAndSaved() throws {
		let config = try writeConfigWithAProfile(in: scratch)
		app = XCUIApplication.underTest()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		try app.useTheFakeClaude(reportingIn: scratch)
		app.launch()
		addTeardownBlock { @MainActor [app] in app?.terminate() }
		XCTAssertTrue(app.hubHeader.waitToExist(timeout: 10), "the launch opens the Workspace Hub")

		openAgentPrompt()
		let add = element("prompt-sections-add")
		XCTAssertTrue(add.waitToExist(timeout: 5), "the profile's sections editor loads")
		app.scrollSettingsDetail(to: add)
		waitUntil("Add can be clicked", timeout: 5) { add.isHittable }
		add.click()
		// The menu's second "Write a Section…" is the profile's, under the global inventory's.
		let write = app.menuItems.matching(NSPredicate(format: "title == %@", "Write a Section…")).element(boundBy: 1)
		if !write.waitToExist(timeout: 5) {
			// The one retry, for a measured case: on a busy machine the click's release can come so long after its press that macOS takes it for the end of a press-and-hold, and closes the menu.
			let attachment = XCTAttachment(string: "Clicked Add again: its menu wasn't open 5 seconds after the first click")
			attachment.name = "Menu retry: Add"
			attachment.lifetime = .keepAlways
			self.add(attachment)
			add.click()
		}
		XCTAssertTrue(write.waitToExist(timeout: 5), "Add offers to write a section in the profile")
		write.click()

		let name = element("prompt-section-name")
		XCTAssertTrue(name.waitToExist(timeout: 5), "Add opens the page on a new section")
		app.scrollSettingsDetail(to: name)
		name.click()
		waitUntil("the name field has the focus", timeout: 5) { name.matches("hasKeyboardFocus == true") }
		app.typeText("Style")
		let content = element("prompt-section-content")
		// Its top, just under the name: the whole of it may not fit a small window.
		content.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.05)).click()
		waitUntil("the editor has the focus", timeout: 5) { content.matches("hasKeyboardFocus == true") }
		// j and d are a list's keys elsewhere; here they're text.
		app.typeText("Be brief. jd")
		waitUntil("what was typed is in the name and the editor", timeout: 5) {
			name.matches("value == 'Style'") && content.matches("value == 'Be brief. jd'")
		}

		app.typeKey(.escape, modifierFlags: [])
		waitUntil("Escape leaves the editor", timeout: 5) { content.matches("hasKeyboardFocus == false") }
		app.typeKey(.escape, modifierFlags: [])
		let dialog = element("confirmation-dialog")
		XCTAssertTrue(dialog.waitToExist(timeout: 5), "closing Settings asks before discarding the unsaved section")
		app.typeKey(.escape, modifierFlags: [])
		XCTAssertTrue(dialog.waitToDisappear(timeout: 5), "a second Escape closes the question, keeping the section")
		XCTAssertTrue(content.matches("value == 'Be brief. jd'"), "keeping it keeps what was typed")

		let save = element("prompt-section-save")
		app.scrollSettingsDetail(to: save)
		save.click()
		let file = scratch.appending(path: "Work/sections/Style.md")
		waitUntil("Save writes the section into the profile's inventory", timeout: 5) {
			(try? String(contentsOf: file, encoding: .utf8)) == "Be brief. jd"
		}
		XCTAssertTrue(element("prompt-section-Style").waitToExist(timeout: 5), "and lists it")
	}

	/// The sections Devora ships are listed in a group of their own and can only be read: one selected shows its
	/// text, with no editor and nothing to save, and the remove button stays off for it.
	@MainActor
	func testBuiltinSectionsAreListedAndCanOnlyBeRead() throws {
		let config = try writeConfigWithAProfile(in: scratch)
		app = XCUIApplication.underTest()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		try app.useTheFakeClaude(reportingIn: scratch)
		app.launch()
		addTeardownBlock { @MainActor [app] in app?.terminate() }
		XCTAssertTrue(app.hubHeader.waitToExist(timeout: 10), "The Workspace Hub must show at launch")
		openAgentPrompt()

		for name in ["Introduction", "The Workspace", "Memory", "Our relationship", "Proactiveness", "Devora's tools", "Version Control"] {
			XCTAssertTrue(element("prompt-section-builtin-\(name)").waitToExist(timeout: 5), "\(name) is listed")
		}
		let memory = element("prompt-section-builtin-Memory")
		memory.click()
		let shown = element("prompt-section-builtin-content")
		XCTAssertTrue(shown.waitToExist(timeout: 5), "a built-in section shows its text")
		XCTAssertTrue((shown.value as? String ?? "").contains("Each kind of knowledge has one home"), "its text, as it is")
		XCTAssertFalse(element("prompt-section-content").exists, "with no editor")
		XCTAssertFalse(element("prompt-section-save").exists, "and nothing to save")
		XCTAssertFalse(element("prompt-sections-remove").isEnabled, "and nothing to remove it with")
	}

	/// Opens Settings from the hub's Settings button, on the active profile's row, and its Agent system prompt section.
	@MainActor
	private func openAgentPrompt() {
		app.openSettingsFromHub()
		app.openSettingsSection("Agent system prompt")
		XCTAssertTrue(element("settings-agent-prompt-editor").waitToExist(timeout: 5), "Agent system prompt shows the sections editor")
	}

	private func element(_ identifier: String) -> XCUIElement {
		app.descendants(matching: .any)[identifier].firstMatch
	}
}
