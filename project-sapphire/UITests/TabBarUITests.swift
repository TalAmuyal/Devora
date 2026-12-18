import XCTest

/// A click on a tab selects it even when the app handles its release late, as a busy main thread makes it.
final class TabBarUITests: XCTestCase {
	private var scratch: URL!

	override func setUpWithError() throws {
		continueAfterFailure = false
		scratch = FileManager.default.temporaryDirectory.appending(path: "sapphire-uitest-\(UUID().uuidString)")
		try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
	}

	override func tearDownWithError() throws {
		try? FileManager.default.removeItem(at: scratch)
	}

	@MainActor
	func testAClickWhoseReleaseComesLateStillSelectsTheTab() throws {
		let config = try writeConfigWithAProfile(in: scratch)
		let app = XCUIApplication.underTest()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		// BusyClick's held click is armed in test mode only.
		app.launchEnvironment["DEVORA_TEST_MODE"] = "1"
		app.launch()
		app.openFirstShell()
		app.openShell()
		let tabs = app.groups.matching(identifier: "tab")
		let first = tabs.element(boundBy: 0)
		XCTAssertTrue(first.waitToExist(timeout: 10), "the first shell's tab")
		XCTAssertFalse(first.isSelected, "the second shell, opened last, is the active tab")

		// With Fn held, the app holds its main thread for a second after the press, so it handles the release a second late.
		XCUIElement.perform(withKeyModifiers: .function) { first.click() }
		waitUntil("the clicked tab is selected", timeout: 10) { first.isSelected }
	}
}
