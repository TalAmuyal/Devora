import XCTest

final class GlobalPauseUITests: XCTestCase {
	/// Resumes with the toolbar, not the palette: XCUITest sometimes doesn't post a Shift release right after a relaunch (the system still had Shift down seconds later), so Shift-Shift there would test XCUITest.
	/// Real Shift-Shift is in `KeyRoutingUITests`, and resuming from the palette after a relaunch in `global-pause.feature`.
	@MainActor
	func testToolbarHoldSurvivesRelaunchAndTheToolbarResumesIt() throws {
		continueAfterFailure = false
		let scratch = FileManager.default.temporaryDirectory.appending(path: "sapphire-global-pause-\(UUID().uuidString)")
		try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
		let config = try writeConfigWithAProfile(in: scratch)
		let app = XCUIApplication.underTest()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		app.launch()
		addTeardownBlock { @MainActor in
			app.terminate()
			try? FileManager.default.removeItem(at: scratch)
		}
		app.openFirstShell()
		let toggle = app.buttons["global-pause-toggle"]
		XCTAssertTrue(toggle.waitToExist(timeout: 10), "The toolbar shows the global pause toggle")
		toggle.click()
		// The pause status is a button, which opens who the hold still waits for.
		let paused = app.buttons["global-pause-indicator"]
		XCTAssertTrue(paused.waitToExist(timeout: 5), "Pausing shows the pause status")
		XCTAssertEqual(paused.label, "Paused", "No agent is running, so the hold is complete at once")
		app.terminate()
		app.launch()
		XCTAssertTrue(paused.waitToExist(timeout: 10), "The toolbar restores the persisted hold")
		XCTAssertTrue(toggle.label.contains("Resume Devora"), "The restored toolbar offers to resume")
		toggle.click()
		XCTAssertTrue(paused.waitToDisappear(timeout: 5), "Resuming removes the pause status")
		XCTAssertTrue(toggle.label.contains("Pause Devora"), "The resumed toolbar offers to pause again")
		let capture = XCTAttachment(screenshot: app.screenshot())
		capture.name = "Global Pause toolbar after resuming"
		capture.lifetime = .keepAlways
		add(capture)
	}
}
