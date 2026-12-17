import XCTest

/// Real key events, through AppKit's responder chain and libghostty's input path, reach the shell of the tab the user is looking at.
final class TerminalFocusUITests: XCTestCase {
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
	func testTypedKeysFollowTheActiveTab() throws {
		let config = try writeConfigWithAProfile(in: scratch)
		let app = XCUIApplication.underTest()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		// A fresh app state, so the developer's own tabs stay out of the test.
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		// The shells inherit it, which keeps the typed commands short.
		app.launchEnvironment["UITEST_OUT"] = scratch.path
		app.launch()
		app.openFirstShell()

		// Each tab's terminal has its own id, which its shell sees as DEVORA_PTY_ID.
		let first = try typeTerminalID(into: app, file: "first")
		app.openShell()
		let second = try typeTerminalID(into: app, file: "second")
		XCTAssertNotEqual(first, second, "the new tab's terminal should have the keys")

		app.staticTexts.matching(identifier: "Shell").element(boundBy: 0).click()
		XCTAssertEqual(try typeTerminalID(into: app, file: "back-to-first"), first, "the first tab's terminal should have the keys again")
	}

	/// A program that asked for focus events (DECSET 1004, as Neovim and tmux do) hears that the user left the app and
	/// came back: AppKit keeps the terminal its window's first responder meanwhile, so the window's key status decides.
	@MainActor
	func testAProgramHearsTheAppGoToTheBackgroundAndComeBack() throws {
		let config = try writeConfigWithAProfile(in: scratch)
		let app = XCUIApplication.underTest()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		app.launchEnvironment["UITEST_OUT"] = scratch.path
		app.launch()
		app.openFirstShell()

		// Without canonical mode, cat gets each report as it comes, with no newline after it; plain cat writes each read.
		app.typeText("printf '\\e[?1004h'; stty -icanon; cat >$UITEST_OUT/focus\n")
		let reports = scratch.appending(path: "focus")
		func received() -> String { (try? String(contentsOf: reports, encoding: .utf8)) ?? "" }
		XCTAssertTrue(waitUntil("the shell starts cat", timeout: 15) { FileManager.default.fileExists(atPath: reports.path) })

		// Finder, to put another app in front: it is always running and needs no window. Devora comes back to the front
		// even when the test fails, so that whatever runs after it starts with Devora in front.
		addTeardownBlock { @MainActor in if app.state != .notRunning { app.activate() } }
		XCUIApplication(bundleIdentifier: "com.apple.finder").activate()
		XCTAssertTrue(waitUntil("the program hears the focus go, not \(received().debugDescription)", timeout: 15) {
			received().hasSuffix("\u{1B}[O")
		})
		app.activate()
		XCTAssertTrue(waitUntil("the program hears the focus come back, not \(received().debugDescription)", timeout: 15) {
			received().hasSuffix("\u{1B}[O\u{1B}[I")
		})
	}

	/// Types a command that writes the focused terminal's id to a file, and reads it back.
	@MainActor
	private func typeTerminalID(into app: XCUIApplication, file: String) throws -> String {
		app.typeText("echo $DEVORA_PTY_ID >$UITEST_OUT/\(file)\n")
		let url = scratch.appending(path: file)
		let deadline = Date.now.addingTimeInterval(15)
		while Date.now < deadline {
			if let id = try? String(contentsOf: url, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines), !id.isEmpty {
				return id
			}
			Thread.sleep(forTimeInterval: 0.1)
		}
		XCTFail("no shell ran the command typed for \(file)")
		return ""
	}
}
