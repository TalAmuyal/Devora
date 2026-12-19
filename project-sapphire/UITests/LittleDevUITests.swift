import XCTest

/// Quick Open from the palette, and the file it opens in a Little Dev window, with real keys.
final class LittleDevUITests: XCTestCase {
	private var scratch: URL!
	private var app: XCUIApplication!

	override func setUpWithError() throws {
		continueAfterFailure = false
		scratch = FileManager.default.temporaryDirectory.appending(path: "sapphire-little-dev-\(UUID().uuidString.prefix(8))")
		try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
	}

	override func tearDownWithError() throws {
		try? FileManager.default.removeItem(at: scratch)
	}

	private var littleDevWindows: XCUIElementQuery { app.windows.matching(identifier: "little-dev-window") }

	@MainActor
	private func launch() throws {
		let config = try writeConfigWithAProfile(in: scratch)
		app = XCUIApplication.underTest()
		app.launchEnvironment["DEVORA_TEST_MODE"] = "1"
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		// `~` is the scratch folder, so the test types `~/notes.md`, not the runner's long container path.
		app.launchEnvironment["HOME"] = scratch.path
		app.allowSlowShiftDoubleTaps()
		app.launch()
		addTeardownBlock { @MainActor [app] in app?.terminate() }
		XCTAssertTrue(app.hubHeader.waitToExist(timeout: 10), "The Workspace Hub shows at launch")
		// The palette opens only with no window surface up: the launch's Workspace Hub closes first.
		app.typeKey(.escape, modifierFlags: [])
		XCTAssertTrue(app.hubHeader.waitToDisappear(timeout: 5), "Escape closes the launch's Workspace Hub")
	}

	/// Opens Quick Open from the palette, types the file's path (`~/<name>`) and opens it with Return; with
	/// `toggling`, presses ⌘I there first, with the focus in the query field, and back.
	@MainActor
	private func quickOpen(_ file: URL, toggling: Bool = false) {
		let query = app.descendants(matching: .any)["quick-open-query"].firstMatch
		if !query.exists {
			shiftShift(
				in: app, typing: "Open File", opens: app.descendants(matching: .any)["command-palette-search"].firstMatch,
				failure: "Shift-Shift must open the command palette")
			app.typeKey(.return, modifierFlags: [])
		}
		XCTAssertTrue(query.waitToExist(timeout: 10), "Open File opens Quick Open")
		XCTAssertTrue(app.descendants(matching: .any)["quick-open-legend"].firstMatch.exists, "Quick Open shows its keys")
		let typed = "~/\(file.lastPathComponent)"
		app.typeText(typed)
		let hit = app.descendants(matching: .any)["quick-open-hit-\(typed)"].firstMatch
		XCTAssertTrue(hit.waitToExist(timeout: 10), "The path's file is found")
		if toggling {
			let show = app.staticTexts["Show hidden"].firstMatch
			let hide = app.staticTexts["Hide hidden"].firstMatch
			XCTAssertTrue(show.waitToExist(timeout: 5), "The legend offers to show a path's hidden files")
			app.typeKey("i", modifierFlags: .command)
			XCTAssertTrue(hide.waitToExist(timeout: 10), "⌘I from the query field shows them, and the legend says so")
			app.typeKey("i", modifierFlags: .command)
			XCTAssertTrue(show.waitToExist(timeout: 10), "⌘I again hides them")
			XCTAssertTrue(hit.waitToExist(timeout: 10), "The file is still found")
		}
		app.typeKey(.return, modifierFlags: [])
	}

	/// The file shows in a Little Dev window as text, even text that would be markup; a change on disk shows; opening it
	/// again brings the same window forward; Esc and ⌘W close it, and the main window stays.
	@MainActor
	func testQuickOpenShowsAFileInLittleDevThatFollowsItsChanges() throws {
		try launch()
		let file = scratch.appending(path: "notes.md")
		try "# First version\n\n</script><img src=x onerror=alert(1)>\n".write(to: file, atomically: true, encoding: .utf8)
		quickOpen(file, toggling: true)

		XCTAssertTrue(littleDevWindows.firstMatch.waitToExist(timeout: 10), "Return opens the file in a Little Dev window")
		let window = littleDevWindows.firstMatch
		window.webViews.firstMatch.waitForText("# First version", timeout: 15, "the file's text, as source")
		// Highlighted, the markup shows in pieces (the tag's name, its attributes), as text.
		window.webViews.firstMatch.waitForText("onerror", timeout: 5, "markup in the file shows as text")
		XCTAssertEqual(window.webViews.firstMatch.images.count, 0, "nothing of the file became an element")

		try "# Second version\n".write(to: file, atomically: true, encoding: .utf8)
		window.webViews.firstMatch.waitForText("# Second version", timeout: 30, "a change on disk shows")

		// Opening the shown file again brings its window forward rather than a second one.
		app.windows["main"].firstMatch.click()
		quickOpen(file)
		XCTAssertTrue(window.waitToExist(timeout: 5), "the window stays")
		XCTAssertEqual(littleDevWindows.count, 1, "one window per file")

		app.typeKey(.escape, modifierFlags: [])
		XCTAssertTrue(window.waitToDisappear(timeout: 5), "Esc closes the Little Dev window")
		XCTAssertTrue(app.windows["main"].firstMatch.exists, "and only it")

		quickOpen(file)
		XCTAssertTrue(littleDevWindows.firstMatch.waitToExist(timeout: 10), "the file opens again")
		app.typeKey("w", modifierFlags: .command)
		XCTAssertTrue(littleDevWindows.firstMatch.waitToDisappear(timeout: 5), "⌘W closes the Little Dev window")
		XCTAssertTrue(app.windows["main"].firstMatch.exists, "⌘W there never reaches the main window")
	}

	/// Closing the main window quits, Little Dev windows and all.
	@MainActor
	func testClosingTheMainWindowWithLittleDevOpenQuits() throws {
		try launch()
		let file = scratch.appending(path: "quit.txt")
		try "Still here\n".write(to: file, atomically: true, encoding: .utf8)
		quickOpen(file)
		XCTAssertTrue(littleDevWindows.firstMatch.waitToExist(timeout: 10), "the file opens in Little Dev")
		app.windows["main"].firstMatch.click()
		app.typeKey("w", modifierFlags: .command)
		XCTAssertTrue(app.wait(for: .notRunning, timeout: 15), "closing the main window quits, its Little Dev window too")
	}
}
