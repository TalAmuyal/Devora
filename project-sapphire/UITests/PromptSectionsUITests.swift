import AppKit
import XCTest

/// The Prompt Sections page with real input: keys typed into its name field and its editor stay text there, and
/// Escape asks before discarding what isn't saved, none of which the test bridge can drive.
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

		app.openSettingsFromHubMenu()
		let add = element("prompt-sections-card-add")
		XCTAssertTrue(add.waitToExist(timeout: 5), "the profile's Prompt Sections card loads")
		app.scrollSettingsDetail(to: add)
		add.click()
		let write = app.menuItems["Write a Section…"].firstMatch
		XCTAssertTrue(write.waitToExist(timeout: 5), "Add offers to write a section")
		write.click()

		let name = element("prompt-section-name")
		XCTAssertTrue(name.waitToExist(timeout: 5), "Add opens the page on a new section")
		name.click()
		waitUntil("the name field has the focus", timeout: 5) { name.matches("hasKeyboardFocus == true") }
		app.typeText("Style")
		let content = element("prompt-section-content")
		content.click()
		waitUntil("the editor has the focus", timeout: 5) { content.matches("hasKeyboardFocus == true") }
		// j and d are a list's keys elsewhere; here they're text.
		app.typeText("Be brief. jd")
		waitUntil("what was typed is in the name and the editor", timeout: 5) {
			name.matches("value == 'Style'") && content.matches("value == 'Be brief. jd'")
		}

		app.typeKey(.escape, modifierFlags: [])
		let dialog = element("confirmation-dialog")
		XCTAssertTrue(dialog.waitToExist(timeout: 5), "Escape asks before discarding the unsaved section")
		app.typeKey(.escape, modifierFlags: [])
		XCTAssertTrue(dialog.waitToDisappear(timeout: 5), "a second Escape closes the question, keeping the section")
		XCTAssertTrue(content.matches("value == 'Be brief. jd'"), "keeping it keeps what was typed")

		element("prompt-section-save").click()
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
		XCTAssertTrue(app.hubHeader.waitToExist(timeout: 10))
		app.openSettingsFromHubMenu()
		let open = element("prompt-sections-card-open")
		XCTAssertTrue(open.waitToExist(timeout: 5), "the profile's Prompt Sections card loads")
		app.scrollSettingsDetail(to: open)
		open.click()

		for name in ["The Workspace", "Memory", "Our relationship", "Proactiveness", "Devora's tools", "Version Control"] {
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

	private func element(_ identifier: String) -> XCUIElement {
		app.descendants(matching: .any)[identifier].firstMatch
	}
}
