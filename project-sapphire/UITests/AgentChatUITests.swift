import XCTest

/// Real AppKit input over the fake CLI and shared WKWebView transcript.
final class AgentChatUITests: XCTestCase {
	@MainActor
	func testMultilineSendPermissionKeysAndDraftRestore() throws {
		continueAfterFailure = false
		let scratch = FileManager.default.temporaryDirectory.appending(
			path: "sapphire-chat-uitest-\(UUID().uuidString)")
		try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
		let config = try writeConfigWithAProfile(in: scratch)
		let app = XCUIApplication()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		try app.useTheFakeClaude(reportingIn: scratch)
		app.launch()
		addTeardownBlock { @MainActor in
			if app.state != .notRunning {
				app.typeKey("q", modifierFlags: .command)
				XCTAssertTrue(
					app.wait(for: .notRunning, timeout: 10),
					"Quit must reap the fake agent before fixture removal")
			}
			if app.state == .notRunning { try? FileManager.default.removeItem(at: scratch) }
		}
		XCTAssertTrue(app.hubHeader.waitForExistence(timeout: 10), "The launch hub must appear")
		app.typeKey("s", modifierFlags: .control)
		XCTAssertTrue(app.buttons["+ New Agent"].waitForExistence(timeout: 10), "The Workspace Hub must show the agents")
		app.typeKey("n", modifierFlags: [])
		let name = app.textFields["new-agent-name"]
		XCTAssertTrue(name.waitForExistence(timeout: 10), "The New Agent dialog must open")
		name.click()
		name.typeText("Echo")
		app.buttons["Create"].click()
		let editor = app.textViews["agent-prompt"]
		XCTAssertTrue(editor.waitForExistence(timeout: 15), "Creating an agent must open its editor")
		capture(app, "Agent chat before its first turn")
		editor.click()
		editor.typeText("first")
		editor.typeKey(.return, modifierFlags: [])
		editor.typeKey(.return, modifierFlags: .shift)
		XCTAssertEqual(editor.value as? String, "first\n\n")
		let send = app.buttons["Send"]
		// The editor is usable while the agent's CLI is still starting.
		waitUntil("The agent must be ready to send the first draft. \(app.debugDescription)", timeout: 15) { send.isEnabled }
		editor.typeKey(.return, modifierFlags: .command)
		waitUntil("Sending clears the editor", timeout: 10) { editor.value as? String == "" }
		editor.typeText("permission")
		// Draft acknowledgement can arrive before the preceding turn finishes.
		waitUntil("The preceding turn must finish before the permission prompt is sent. \(app.debugDescription)", timeout: 15) {
			send.isEnabled
		}
		let context = app.descendants(matching: .any)["agent-context"]
		// The value holds "<used> / <window> tokens" once the finished turn has reported both.
		waitUntil("The context shows the finished turn's usage and window", timeout: 10) {
			(context.value as? String)?.contains(" / ") == true
		}
		capture(app, "Agent chat with a known context")
		let window = app.windows.firstMatch
		let corner = window.coordinate(withNormalizedOffset: CGVector(dx: 1, dy: 1)).withOffset(CGVector(dx: -2, dy: -2))
		corner.click(forDuration: 0.1, thenDragTo: corner.withOffset(CGVector(dx: -2000, dy: 0)))
		XCTAssertLessThan(window.frame.width, 1000, "Dragging the corner must shrink the window to its minimum width")
		XCTAssertTrue(send.isHittable, "Send must stay visible in the narrowest chat")
		XCTAssertLessThanOrEqual(send.frame.maxX, window.frame.maxX, "Send must stay inside the narrowest chat")
		capture(app, "Agent chat at its narrowest")
		app.typeKey(.return, modifierFlags: .control)
		XCTAssertTrue(app.buttons["Allow ⌘Y"].waitForExistence(timeout: 10), "The permission turn must request approval")
		editor.click()
		editor.typeKey("y", modifierFlags: .command)
		XCTAssertTrue(app.buttons["Allow ⌘Y"].waitForNonExistence(timeout: 10), "Command+Y must answer the permission")
		let messagesOnly = app.descendants(matching: .any)["agent-messages-only"].firstMatch
		func messagesOnlyIsOn() -> Bool? { (messagesOnly.value as? NSNumber)?.boolValue }
		// A system message's row is labelled "System, <time>"; the permission turn has two (its request and its answer).
		let systemRow = app.descendants(matching: .any).matching(NSPredicate(format: "label BEGINSWITH 'System, '")).firstMatch
		XCTAssertEqual(messagesOnlyIsOn(), true, "A new agent's chat shows messages only")
		XCTAssertFalse(systemRow.exists, "Messages only hides the permission turn's system messages")
		messagesOnly.click()
		XCTAssertTrue(systemRow.waitForExistence(timeout: 10), "Turning Messages only off shows them")
		waitUntil("The switch reads off once the chat shows its system messages", timeout: 10) { messagesOnlyIsOn() == false }
		capture(app, "Agent chat with Messages only off")
		editor.typeText("keep this unsent")
		editor.typeKey(.escape, modifierFlags: [])
		XCTAssertEqual(editor.value as? String, "keep this unsent")
		app.typeKey("q", modifierFlags: .command)
		XCTAssertTrue(app.wait(for: .notRunning, timeout: 10), "Quit must flush the draft and stop the agent")
		app.launch()
		XCTAssertTrue(editor.waitForExistence(timeout: 15), "Relaunch must restore the agent tab")
		XCTAssertEqual(editor.value as? String, "keep this unsent")
		// The draft and the agent's view setting come back through the restored state, not necessarily together.
		waitUntil("The agent keeps its choice across a relaunch", timeout: 10) { messagesOnlyIsOn() == false }
	}

	@MainActor
	private func capture(_ app: XCUIApplication, _ name: String) {
		let screenshot = XCTAttachment(screenshot: app.windows.firstMatch.screenshot())
		screenshot.name = name
		screenshot.lifetime = .keepAlways
		add(screenshot)
	}
}
