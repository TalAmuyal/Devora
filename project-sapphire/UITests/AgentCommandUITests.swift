import XCTest

/// The "more" menu's Claude Code command card with real clicks and keys: the field in the sub-menu takes the typing, a
/// command the agent couldn't launch through is refused there, and an applied one waits for Restart Now, which launches
/// the agent through it.
final class AgentCommandUITests: XCTestCase {
	@MainActor
	func testTheCommandCardRefusesABadCommandAndAnAppliedOneRunsAfterRestartNow() throws {
		continueAfterFailure = false
		let (app, editor, scratch) = try launchWithANewAgent(self, scratchName: "sapphire-command")
		// Another command that is Claude Code: the fake CLI by its full path, where the agent runs it as `claude`. Not a
		// wrapper script written here: the core refused one this sandboxed runner wrote.
		let command = try XCTUnwrap(ProcessInfo.processInfo.environment["DEVORA_TEST_CLAUDE_PROGRAM"])
		let report = scratch.appending(path: "fake-report.jsonl")
		let launches = {
			((try? String(contentsOf: report, encoding: .utf8)) ?? "").split(separator: "\n")
				.compactMap { try? JSONSerialization.jsonObject(with: Data($0.utf8)) as? [String: Any] }
				.filter { $0["kind"] as? String == "start" }.count
		}

		let send = app.buttons["Send"]
		editor.click()
		editor.typeText("first")
		waitUntil("The agent must be running before its command is changed", timeout: 20) { send.isEnabled }

		let more = app.descendants(matching: .any)["agent-more"]
		XCTAssertTrue(more.waitToExist(timeout: 10), "The widget bar starts with the more widget")
		more.click()
		let entry = app.menuItems["Claude Code command"]
		XCTAssertTrue(entry.waitToExist(timeout: 10), "Clicking the widget must open its menu")
		entry.click()
		let field = app.textFields["agent-command-field"]
		XCTAssertTrue(field.waitToExist(timeout: 10), "The sub-menu holds the card")
		XCTAssertEqual(field.value as? String, "claude", "The field starts with the agent's command")

		// Typing goes to the field, in a menu, and a command that isn't there is refused where it's typed.
		field.typeKey("a", modifierFlags: .command)
		field.typeText("claude-missing\r")
		let refused = app.descendants(matching: .any)["agent-command-refused"]
		XCTAssertTrue(refused.waitToExist(timeout: 15), "A command that isn't found is refused in the card")
		XCTAssertTrue(field.exists, "A refusal keeps the card open")

		field.typeKey("a", modifierFlags: .command)
		field.typeText("\(command)\r")
		let restart = app.buttons["agent-command-restart"]
		waitUntil("Applying must end in the restart line, or in a refusal", timeout: 20) { restart.exists || refused.exists }
		XCTAssertTrue(
			restart.exists,
			"An applied command closes the menu and offers the restart; refused with: \(refused.exists ? refused.label : "nothing"), the field holding: \(field.exists ? (field.value as? String ?? "?") : "no field")")
		// The restart line comes with the core's chat update, and the menu closes once the apply returns to the card, in
		// either order.
		XCTAssertTrue(field.waitToDisappear(timeout: 5), "Applying closes the menu")

		// The running CLI keeps its command until the restart, which launches it again.
		let before = launches()
		restart.click()
		waitUntil("Restart Now must launch the agent again", timeout: 20) { launches() > before }
		waitUntil("The restart line goes once the agent runs the command", timeout: 20) { !restart.exists }
	}

	/// A command that doesn't offer the agent's model (the fake as `claude-gateway`, without Opus) closes the menu for a
	/// sheet listing the models it does; picking one and Switch and Restart during a turn waits for the turn, whose sheet
	/// may close meanwhile, then launches the agent again through the command with that model.
	@MainActor
	func testACommandWithoutTheAgentsModelOffersItsModelsAndSwitchesWithOne() throws {
		continueAfterFailure = false
		let (app, editor, scratch) = try launchWithANewAgent(self, scratchName: "sapphire-command-switch")
		let gateway = try XCTUnwrap(ProcessInfo.processInfo.environment["SAPPHIRE_GATEWAY_CLAUDE"])
		let report = scratch.appending(path: "fake-report.jsonl")
		let starts = {
			((try? String(contentsOf: report, encoding: .utf8)) ?? "").split(separator: "\n")
				.compactMap { try? JSONSerialization.jsonObject(with: Data($0.utf8)) as? [String: Any] }
				.filter { $0["kind"] as? String == "start" && ($0["args"] as? [String])?.contains("--model") == true }
				.map { $0["args"] as? [String] ?? [] }
		}

		let send = app.buttons["Send"]
		editor.click()
		editor.typeText("permission")
		waitUntil("The agent must be running before its command is changed", timeout: 20) { send.isEnabled }
		// A turn in flight, waiting for an answer, when the switch is asked.
		editor.typeKey(.return, modifierFlags: .command)
		let allow = app.buttons["Allow ⌘Y"]
		XCTAssertTrue(allow.waitToExist(timeout: 15), "The permission turn must request approval")

		let more = app.descendants(matching: .any)["agent-more"]
		XCTAssertTrue(more.waitToExist(timeout: 10), "The widget bar starts with the more widget")
		more.click()
		let entry = app.menuItems["Claude Code command"]
		XCTAssertTrue(entry.waitToExist(timeout: 10), "Clicking the widget must open its menu")
		entry.click()
		let field = app.textFields["agent-command-field"]
		XCTAssertTrue(field.waitToExist(timeout: 10), "The sub-menu holds the card")
		field.typeKey("a", modifierFlags: .command)
		field.typeText("\(gateway)\r")

		// The menu closes for the sheet, which lists the models the command offers.
		let sheet = app.sheets.firstMatch
		XCTAssertTrue(sheet.waitToExist(timeout: 20), "A command without the agent's model opens the switch sheet")
		XCTAssertTrue(field.waitToDisappear(timeout: 5), "The menu closes for it")
		let sonnet = sheet.descendants(matching: .any)["agent-command-model-sonnet"].firstMatch
		XCTAssertTrue(sonnet.waitToExist(timeout: 10), "The sheet lists the models the command offers")
		let switchButton = sheet.buttons["agent-command-switch"].firstMatch
		XCTAssertEqual(switchButton.label, "Switch and Restart", "A running agent restarts to switch")
		XCTAssertFalse(switchButton.isEnabled, "Nothing is picked at first")
		XCTAssertFalse(sheet.descendants(matching: .any)["agent-command-model-opus"].exists, "The command doesn't offer Opus")
		capture(sheet, "the models a command without the agent's offers")

		sheet.typeKey(.downArrow, modifierFlags: [])
		waitUntil("The down arrow picks the first model", timeout: 10) { switchButton.isEnabled }

		let before = starts().count
		sonnet.click()
		waitUntil("A click picks the model", timeout: 10) { sonnet.value as? String == "selected" }
		capture(sheet, "a model picked")
		sheet.typeKey(.return, modifierFlags: [])
		// The switch waits for the turn, which can't be taken back: the sheet says so, and its Cancel is Close.
		let waiting = sheet.descendants(matching: .any)["agent-command-switch-waiting"].firstMatch
		XCTAssertTrue(waiting.waitToExist(timeout: 15), "The sheet says the switch waits for the turn")
		let close = sheet.buttons["agent-command-switch-cancel"].firstMatch
		XCTAssertEqual(close.label, "Close", "Cancel can't take the switch back while it waits")
		capture(sheet, "the switch waiting for the turn")
		close.click()
		XCTAssertTrue(sheet.waitToDisappear(timeout: 10), "Close closes the sheet")
		XCTAssertEqual(starts().count, before, "Nothing restarts while the turn runs")
		editor.click()
		editor.typeKey("y", modifierFlags: .command)
		XCTAssertTrue(allow.waitToDisappear(timeout: 10), "Command+Y answers the permission")
		waitUntil("Switch and Restart must launch the agent again", timeout: 30) { starts().count > before }
		let args = try XCTUnwrap(starts().last)
		let model = args.firstIndex(of: "--model").map { args[$0 + 1] }
		XCTAssertEqual(model, "sonnet", "The agent launches with the model picked: \(args)")
	}

	private func capture(_ element: XCUIElement, _ name: String) {
		let screenshot = XCTAttachment(screenshot: element.screenshot())
		screenshot.name = name
		screenshot.lifetime = .keepAlways
		add(screenshot)
	}
}

// PROBE, not for merging: on CI's screen, where the more menu is clipped and scrolls, does a click on "Claude Code
// command" with its sub-menu open (as XCUITest's click lands when its lookup is slow) close the menu? Five passes, each
// recorded as an activity with whether the menu was clipped and whether the card survived. It always fails at the end,
// so that CI keeps its result bundle (the screen recording and the hierarchies).
final class AgentCommandProbeUITests: XCTestCase {
	@MainActor
	func testProbeAClickOnTheOpenSubmenusItem() throws {
		let (app, editor, _) = try launchWithANewAgent(self, scratchName: "sapphire-command-probe")
		let send = app.buttons["Send"]
		editor.click()
		editor.typeText("permission")
		waitUntil("running", timeout: 20) { send.isEnabled }
		editor.typeKey(.return, modifierFlags: .command)
		XCTAssertTrue(app.buttons["Allow ⌘Y"].waitToExist(timeout: 15), "a permission turn in flight, as in CI")
		let more = app.descendants(matching: .any)["agent-more"]
		let entry = app.menuItems["Claude Code command"]
		let field = app.textFields["agent-command-field"]
		// In points, from the top, as XCUIElement frames are: where the menu has room down to (the Dock excluded).
		let display = NSScreen.screens[0]
		let room = display.frame.maxY - display.visibleFrame.minY
		var results: [String] = []
		for pass in 1...5 {
			XCTAssertTrue(more.waitToExist(timeout: 10))
			more.click()
			guard entry.waitToExist(timeout: 10) else { results.append("\(pass): no menu"); continue }
			entry.hover()
			guard field.waitToExist(timeout: 10) else { results.append("\(pass): hover opened no card"); continue }
			let last = app.menuItems.matching(NSPredicate(format: "title BEGINSWITH 'Currently'")).firstMatch
			let clipped = !last.exists || !last.isHittable || last.frame.maxY > room
			let hierarchy = XCTAttachment(string: app.debugDescription)
			hierarchy.name = "PROBE pass \(pass) hierarchy, sub-menu open"
			hierarchy.lifetime = .keepAlways
			add(hierarchy)
			Thread.sleep(forTimeInterval: 1.6)
			entry.click()
			Thread.sleep(forTimeInterval: 2)
			let kept = field.exists
			let line = "\(pass): clipped \(clipped) (last item \(last.exists ? "\(last.frame)" : "missing"), room down to \(room)), card kept \(kept)"
			XCTContext.runActivity(named: "PROBE pass \(line)") { _ in }
			results.append(line)
			for _ in 0..<2 where entry.exists { app.typeKey(.escape, modifierFlags: []) }
			_ = entry.waitToDisappear(timeout: 5)
		}
		editor.click()
		editor.typeKey("y", modifierFlags: .command)
		XCTFail("PROBE summary (always fails, to keep the bundle):\n" + results.joined(separator: "\n"))
	}
}
