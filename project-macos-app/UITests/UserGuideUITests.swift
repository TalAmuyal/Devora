import XCTest

/// F1 opens the real guide over a dialog and dismissal returns to it.
final class UserGuideUITests: XCTestCase {
	@MainActor
	func testGuideOverDialogWithRealKeys() throws {
		let scratch = FileManager.default.temporaryDirectory.appending(path: "devora-guide-\(UUID().uuidString)")
		try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
		defer { try? FileManager.default.removeItem(at: scratch) }
		let config = try writeConfigWithAProfile(in: scratch)
		let app = XCUIApplication.underTest()
		app.launchEnvironment["DEVORA_TEST_MODE"] = "1"
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		app.launch()
		defer { app.terminate() }
		XCTAssertTrue(app.hubHeader.waitToExist(timeout: 10), "the Workspace Hub shows at launch")
		app.typeText("n")
		let dialog = app.descendants(matching: .any)["new-task-dialog"].firstMatch
		XCTAssertTrue(dialog.waitToExist(timeout: 5), "n opens the New Task dialog")
		app.typeKey(.F1, modifierFlags: [])
		let guide = app.descendants(matching: .any)["user-guide"].firstMatch
		XCTAssertTrue(guide.waitToExist(timeout: 5), "F1 opens the User Guide over the dialog")
		let rendered = app.webViews.firstMatch.waitForText("Devora is a place to work with coding agents", timeout: 15, "the actual Markdown content renders")
		if !rendered {
			let capture = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
			capture.lifetime = .keepAlways
			add(capture)
		}
		app.typeKey(.escape, modifierFlags: [])
		XCTAssertTrue(guide.waitToDisappear(timeout: 5), "Escape closes the User Guide")
		XCTAssertTrue(dialog.exists, "closing the User Guide leaves the dialog open")
	}
}
