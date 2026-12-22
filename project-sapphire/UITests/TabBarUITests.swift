import XCTest

/// A tab takes its click at the press: even when the app handles the release late, as a busy main thread makes it, and only the tab's own press, not its close button's.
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

	/// The press that selects a tab is the tab's, not its close button's: closing an inactive tab leaves the active one active.
	@MainActor
	func testClosingAnInactiveTabLeavesTheActiveOneActive() throws {
		let config = try writeConfigWithAProfile(in: scratch)
		let app = XCUIApplication.underTest()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		app.launch()
		app.openFirstShell()
		app.openShell()
		app.openShell()
		let tabs = app.groups.matching(identifier: "tab")
		let active = tabs.element(boundBy: 2)
		XCTAssertTrue(active.isSelected, "the third shell, opened last, is the active tab")

		tabs.element(boundBy: 0).buttons["Close"].click()
		waitUntil("the first tab closes", timeout: 10) { tabs.count == 2 }
		// Had the press selected the first tab before closing it, the tab beside it would be active now, not the last.
		XCTAssertTrue(tabs.element(boundBy: 1).isSelected, "the tab that was active stays active")
		XCTAssertFalse(tabs.element(boundBy: 0).isSelected, "the closed tab's neighbour isn't selected instead")
	}

	/// A shell that exits closes its tab, as Ember does, leaving the other tab active.
	@MainActor
	func testAShellThatExitsClosesItsTab() throws {
		let config = try writeConfigWithAProfile(in: scratch)
		let app = XCUIApplication.underTest()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		app.launch()
		app.openFirstShell()
		app.openShell()
		let tabs = app.groups.matching(identifier: "tab")
		waitUntil("two tabs are open", timeout: 10) { tabs.count == 2 }

		app.typeText("exit\n")
		waitUntil("the exited shell's tab closes", timeout: 20) { tabs.count == 1 }
		XCTAssertTrue(tabs.element(boundBy: 0).isSelected, "the remaining tab is the active one")
	}
}
