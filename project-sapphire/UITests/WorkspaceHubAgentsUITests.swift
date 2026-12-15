import XCTest

final class WorkspaceHubAgentsUITests: XCTestCase {
	private var scratch: URL!

	override func setUpWithError() throws {
		continueAfterFailure = false
		scratch = FileManager.default.temporaryDirectory.appending(path: "sapphire-hub-agents-ui-\(UUID().uuidString)")
	}

	override func tearDownWithError() throws {
		try? FileManager.default.removeItem(at: scratch)
	}

	/// With more agents than the hub shows, moving the cursor past the last one in view scrolls the list to it.
	@MainActor
	func testTheListScrollsToTheCursor() throws {
		try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
		let config = try writeConfigWithAProfile(in: scratch)
		// Directories with no database list as invalid agents: rows to move through, without creating 40 agents.
		let names = (1...40).map { String(format: "agent-%02d", $0) }
		for name in names {
			try FileManager.default.createDirectory(
				at: scratch.appending(path: "Work/agent-spaces/\(name)"), withIntermediateDirectories: true)
		}
		let app = XCUIApplication.underTest()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		app.launch()
		addTeardownBlock { @MainActor in app.terminate() }

		app.typeKey("s", modifierFlags: .control)
		let list = app.scrollViews["hub-agent-list"]
		let first = list.staticTexts[names[0]]
		XCTAssertTrue(first.waitToExist(timeout: 10), "The Workspace Hub must list the agents")
		let last = list.staticTexts[names[names.count - 1]]
		XCTAssertFalse(
			last.exists && list.frame.contains(last.frame), "The window must be short enough that the list scrolls")

		for _ in 1..<names.count { app.typeKey("j", modifierFlags: []) }
		let capture = XCTAttachment(screenshot: app.windows.firstMatch.screenshot())
		capture.name = "The Workspace Hub's agents with the cursor on the last one"
		capture.lifetime = .keepAlways
		add(capture)
		// Read once, after the presses: the list scrolls as each key moves the cursor.
		XCTAssertTrue(
			last.exists && list.frame.contains(last.frame),
			"The last agent, at the cursor, must be in view: \(last.exists ? "\(last.frame)" : "not drawn"), in \(list.frame)")
	}
}
