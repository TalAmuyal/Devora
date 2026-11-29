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
		waitFor("The agent must be running before its command is changed") { send.isEnabled }

		let more = app.descendants(matching: .any)["agent-more"]
		XCTAssertTrue(more.waitForExistence(timeout: 10), "The widget bar starts with the more widget")
		more.click()
		let entry = app.menuItems["Claude Code command"]
		XCTAssertTrue(entry.waitForExistence(timeout: 10), "Clicking the widget must open its menu")
		entry.click()
		let field = app.textFields["agent-command-field"]
		XCTAssertTrue(field.waitForExistence(timeout: 10), "The sub-menu holds the card")
		XCTAssertEqual(field.value as? String, "claude", "The field starts with the agent's command")

		// Typing goes to the field, in a menu, and a command that isn't there is refused where it's typed.
		field.typeKey("a", modifierFlags: .command)
		field.typeText("claude-missing\r")
		let refused = app.descendants(matching: .any)["agent-command-refused"]
		XCTAssertTrue(refused.waitForExistence(timeout: 15), "A command that isn't found is refused in the card")
		XCTAssertTrue(field.exists, "A refusal keeps the card open")

		field.typeKey("a", modifierFlags: .command)
		field.typeText("\(command)\r")
		let restart = app.buttons["agent-command-restart"]
		waitFor("Applying must end in the restart line, or in a refusal") { restart.exists || refused.exists }
		XCTAssertTrue(
			restart.exists,
			"An applied command closes the menu and offers the restart; refused with: \(refused.exists ? refused.label : "nothing"), the field holding: \(field.exists ? (field.value as? String ?? "?") : "no field")")
		XCTAssertFalse(field.exists, "Applying closes the menu")

		// The running CLI keeps its command until the restart, which launches it again.
		let before = launches()
		restart.click()
		waitFor("Restart Now must launch the agent again") { launches() > before }
		waitFor("The restart line goes once the agent runs the command") { !restart.exists }
	}

	private func waitFor(_ description: String, _ condition: @escaping () -> Bool) {
		let ready = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in condition() }, object: nil)
		XCTAssertEqual(XCTWaiter.wait(for: [ready], timeout: 20), .completed, description)
	}
}
