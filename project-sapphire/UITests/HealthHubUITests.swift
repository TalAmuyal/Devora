import XCTest

/// Opens Health from the palette and re-runs it with actual keyboard input.
final class HealthHubUITests: XCTestCase {
	private var scratch: URL!
	private var app: XCUIApplication!

	override func setUpWithError() throws {
		continueAfterFailure = false
		scratch = FileManager.default.temporaryDirectory.appending(path: "sapphire-health-uitest-\(UUID().uuidString)")
		try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
	}

	override func tearDownWithError() throws {
		try? FileManager.default.removeItem(at: scratch)
	}

	@MainActor
	func testHealthOpensAndRerunsWithRealKeys() throws {
		let config = try writeConfigWithAProfile(in: scratch)
		let fixture = scratch.appending(path: "health-report.json")
		let json = try XCTUnwrap(ProcessInfo.processInfo.environment["DEVORA_HEALTH_FIXTURE_JSON"])
		try json.write(to: fixture, atomically: true, encoding: .utf8)
		app = XCUIApplication()
		app.launchEnvironment["DEVORA_TEST_MODE"] = "1"
		app.launchEnvironment["DEVORA_TEST_HEALTH_FIXTURE"] = fixture.path
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		let inputTrace = scratch.appending(path: "input-trace.log")
		app.launchEnvironment["DEVORA_INPUT_TRACE"] = inputTrace.path
		app.allowSlowShiftDoubleTaps()
		app.launch()
		addTeardownBlock { @MainActor [app] in app?.terminate() }
		XCTAssertTrue(app.hubHeader.waitForExistence(timeout: 10))
		// The palette opens only with no window surface up: the launch's Workspace Hub closes first.
		app.typeKey(.escape, modifierFlags: [])
		XCTAssertTrue(app.hubHeader.waitForNonExistence(timeout: 5), "Escape closes the launch's Workspace Hub")
		shiftShift(
			in: app, typing: "Health Hub", opens: app.descendants(matching: .any)["command-palette-search"].firstMatch, inputTrace: inputTrace,
			failure: "Shift-Shift must open the command palette")
		app.typeKey(.return, modifierFlags: [])
		XCTAssertTrue(app.staticTexts["0.0.0-test"].waitForExistence(timeout: 10), "The palette's Health Hub opens it and renders the report")
		try json.replacingOccurrences(of: "0.0.0-test", with: "0.0.1-test").write(to: fixture, atomically: true, encoding: .utf8)
		app.typeKey("r", modifierFlags: [])
		XCTAssertTrue(app.staticTexts["0.0.1-test"].waitForExistence(timeout: 10), "r loads the updated report")
	}
}
