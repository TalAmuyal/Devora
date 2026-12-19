import XCTest

final class AgentPauseUITests: XCTestCase {
	@MainActor
	func testPauseStopAndKeepPausedThroughGlobalResume() throws {
		continueAfterFailure = false
		let scratch = FileManager.default.temporaryDirectory.appending(path: "sapphire-pause-widget-\(UUID().uuidString)")
		try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
		let config = try writeConfigWithAProfile(in: scratch)
		let app = XCUIApplication.underTest()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		try app.useTheFakeClaude(reportingIn: scratch)
		app.setPermissionClickDelay(seconds: 0)
		// Norway's region writes amounts as "US$ 0,00", wider than the US's "$0.00": the bar that pushed Stop out of the window
		// at its minimum width, which CI's US region drew a few points short of, so the check below fails anywhere it would.
		app.launchArguments += ["-AppleLocale", "en_US@rg=nozzzz"]
		app.launch()
		addTeardownBlock { @MainActor in
			if app.state != .notRunning {
				app.typeKey("q", modifierFlags: .command)
				XCTAssertTrue(app.wait(for: .notRunning, timeout: 10), "Quit must reap the fake agent")
			}
			if app.state == .notRunning { try? FileManager.default.removeItem(at: scratch) }
		}
		XCTAssertTrue(app.hubHeader.waitToExist(timeout: 10), "The Workspace Hub must show at launch")
		app.typeKey("s", modifierFlags: .control)
		XCTAssertTrue(app.buttons["+ New Agent"].waitToExist(timeout: 10), "Control-S must show the agents with + New Agent")
		app.typeKey("n", modifierFlags: [])
		let name = app.textFields["new-agent-name"]
		XCTAssertTrue(name.waitToExist(timeout: 10), "N must open the New Agent dialog")
		name.click()
		name.typeText("Echo")
		app.buttons["Create"].click()
		let editor = app.textViews["agent-prompt"]
		XCTAssertTrue(editor.waitToExist(timeout: 15), "Creating the agent must open its chat")
		let pause = app.buttons["agent-pause-control"]
		waitUntil("The running agent exposes Pause", timeout: 15) { pause.exists && pause.isEnabled && pause.label == "Pause agent" }

		func sendPermissionTurn() {
			editor.click()
			editor.typeText("permission")
			waitUntil("The draft is ready", timeout: 15) { app.buttons["Send"].isEnabled }
			app.buttons["Send"].click()
			XCTAssertTrue(app.buttons["Allow ⌘Y"].waitToExist(timeout: 10), "The permission turn must ask to allow its tool")
			XCTAssertTrue(app.buttons["agent-stop"].exists, "Stop must show while the turn waits for permission")
			XCTAssertFalse(app.buttons["Send"].exists, "Send must give way to Stop during the user's turn")
		}

		sendPermissionTurn()
		pause.click()
		waitUntil("Pause waits for the permission-held turn", timeout: 15) { pause.label == "Pausing after this turn" && !pause.isEnabled }
		XCTAssertTrue(app.buttons["agent-stop"].isEnabled, "Stop must stay enabled while Pause waits for the turn")
		app.buttons["Allow ⌘Y"].click()
		waitUntil("The completed turn exposes Resume", timeout: 15) { pause.label == "Resume agent" && pause.isEnabled }
		XCTAssertFalse(app.buttons["agent-stop"].exists, "Stop must go once the turn completes")
		pause.click()
		waitUntil("Resume exposes Pause", timeout: 15) { pause.label == "Pause agent" && pause.isEnabled }

		editor.click()
		editor.typeText("stream")
		waitUntil("The streaming draft is ready", timeout: 15) { app.buttons["Send"].isEnabled }
		app.buttons["Send"].click()
		XCTAssertTrue(app.buttons["agent-stop"].waitToExist(timeout: 10), "Stop must show while the streaming turn runs")
		app.buttons["agent-stop"].click()
		XCTAssertTrue(app.buttons["agent-stop"].waitToDisappear(timeout: 10), "Stop must end the streaming turn")
		XCTAssertTrue(app.buttons["Send"].exists, "Send must come back once the turn is stopped")
		XCTAssertTrue(app.buttons["Allow ⌘Y"].waitToDisappear(timeout: 10), "No permission request must be left after the stop")

		sendPermissionTurn()
		let window = app.windows.firstMatch
		let corner = window.coordinate(withNormalizedOffset: CGVector(dx: 1, dy: 1)).withOffset(CGVector(dx: -2, dy: -2))
		corner.click(forDuration: 0.1, thenDragTo: corner.withOffset(CGVector(dx: -2000, dy: 0)))
		app.buttons["global-pause-toggle"].click()
		let global = app.descendants(matching: .any)["agent-global-pause-status"].firstMatch
		waitUntil("The widget shows the draining global hold", timeout: 15) {
			global.exists && (global.value as? String) == "Pausing after this turn"
		}
		let keep = app.descendants(matching: .any)["agent-keep-paused"].firstMatch
		func keepValue() -> Int? {
			if let value = keep.value as? NSNumber { return value.intValue }
			return (keep.value as? String).flatMap(Int.init)
		}
		XCTAssertTrue(keep.isHittable, "Keep paused must be clickable at the window's minimum width")
		XCTAssertTrue(app.buttons["agent-stop"].isHittable, "Stop must be clickable at the window's minimum width")
		XCTAssertLessThanOrEqual(app.buttons["agent-stop"].frame.maxX, window.frame.maxX, "Stop must sit inside the window at its minimum width")
		keep.click()
		waitUntil("Keep paused becomes selected and stays reversible", timeout: 15) { keepValue() == 1 && keep.isEnabled }
		keep.click()
		waitUntil("Keep paused can be switched off", timeout: 15) { keepValue() == 0 }
		keep.click()
		waitUntil("Keep paused can be selected again", timeout: 15) { keepValue() == 1 }
		XCTAssertEqual(global.value as? String, "Pausing after this turn")
		app.buttons["Allow ⌘Y"].click()
		XCTAssertTrue(app.buttons["agent-stop"].waitToDisappear(timeout: 10), "Allowing the tool must let the held turn complete")
		XCTAssertFalse(pause.exists, "An individual Resume action is unavailable while globally held")
		app.buttons["global-pause-toggle"].click()
		waitUntil("Releasing Devora leaves this agent individually paused", timeout: 15) {
			pause.exists && pause.label == "Resume agent" && pause.isEnabled
		}
		XCTAssertTrue(pause.isHittable, "Resume must be clickable at the window's minimum width")
		let capture = XCTAttachment(screenshot: window.screenshot())
		capture.name = "Kept paused after global resume at minimum width"
		capture.lifetime = .keepAlways
		add(capture)
		pause.click()
		waitUntil("Individual Resume starts the agent", timeout: 15) { pause.label == "Pause agent" && pause.isEnabled }
	}
}
