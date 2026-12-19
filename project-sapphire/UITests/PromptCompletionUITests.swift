import XCTest

/// The plain prompt editor's completion menu with real keys and clicks, in each place it opens: the agent chat, the
/// inbox reply and a new inbox message. The keys stay in the prompt while it's open, and Escape closes the menu before it
/// does anything else.
final class PromptCompletionUITests: XCTestCase {
	/// A file and a project command in the agent's space, which `@` and `/` complete to (the fake CLI lists the commands
	/// in its working directory's `.claude/commands`).
	private func seedTheSpace(_ scratch: URL) throws {
		let spaces = scratch.appending(path: "Work/agent-spaces")
		let space = try XCTUnwrap(
			FileManager.default.contentsOfDirectory(at: spaces, includingPropertiesForKeys: nil, options: .skipsHiddenFiles).first,
			"The agent's space")
		try "Notes".write(to: space.appending(path: "notes-for-test.md"), atomically: true, encoding: .utf8)
		let commands = space.appending(path: ".claude/commands")
		try FileManager.default.createDirectory(at: commands, withIntermediateDirectories: true)
		try "Plan a review".write(to: commands.appending(path: "review-plan.md"), atomically: true, encoding: .utf8)
	}

	@MainActor private func row(_ word: String, in app: XCUIApplication) -> XCUIElement {
		app.descendants(matching: .any)["prompt-completion-\(word)"].firstMatch
	}

	@MainActor
	func testTheChatsPromptCompletesACommandAndAPath() throws {
		continueAfterFailure = false
		let (app, editor, scratch) = try launchWithANewAgent(self, scratchName: "sapphire-completion-chat")
		try seedTheSpace(scratch)
		editor.click()

		editor.typeText("/rev")
		let command = row("review-plan", in: app)
		XCTAssertTrue(command.waitToExist(timeout: 30), "`/` at the prompt's start must offer the space's commands")
		XCTAssertFalse(row("clear", in: app).exists, "Claude Code's own commands aren't offered")
		editor.typeKey(.tab, modifierFlags: [])
		waitUntil("Tab must take the command", timeout: 10) { editor.value as? String == "/review-plan" }
		XCTAssertTrue(command.waitToDisappear(timeout: 10), "Taking it closes the menu")

		editor.typeText(" @notes")
		let path = row("notes-for-test.md", in: app)
		XCTAssertTrue(path.waitToExist(timeout: 15), "`@` must offer the space's files")
		// Clicked at its point: a row of a window that isn't key may not report itself hittable.
		path.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).click()
		waitUntil("A click must take the path", timeout: 10) { editor.value as? String == "/review-plan @notes-for-test.md" }
		XCTAssertTrue(editor.matches("hasKeyboardFocus == true"), "The keys stay in the prompt")

		editor.typeText(" @notes")
		XCTAssertTrue(path.waitToExist(timeout: 15), "`@` must offer the files again")
		editor.typeKey(.escape, modifierFlags: [])
		XCTAssertTrue(path.waitToDisappear(timeout: 10), "Escape must close the menu")
		XCTAssertEqual(editor.value as? String, "/review-plan @notes-for-test.md @notes", "and leave the prompt as typed")
	}

	@MainActor
	func testTheInboxReplyCompletesAPathAndEscapeClosesTheMenuFirst() throws {
		continueAfterFailure = false
		let (app, editor, scratch) = try launchWithANewAgent(self, scratchName: "sapphire-completion-reply")
		try seedTheSpace(scratch)
		let send = app.buttons["Send"]
		editor.click()
		// The fake CLI calls Devora's `message_user` tool with a question (`fake_cli.py`'s `SHORTHANDS`).
		editor.typeText("ask-user")
		waitUntil("The agent must be ready for its first turn", timeout: 15) { send.isEnabled }
		editor.typeKey(.return, modifierFlags: .command)
		let button = app.buttons["user-inbox-button"].firstMatch
		waitUntil("The inbox button must count the question", timeout: 15) { button.exists && button.label == "Inbox, 1 unread" }
		button.click()
		let thread = app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH 'user-inbox-row-'")).firstMatch
		XCTAssertTrue(thread.waitToExist(timeout: 10), "The inbox must list the question's conversation")
		thread.click()
		let reply = app.textViews["user-inbox-reply"].firstMatch
		XCTAssertTrue(reply.waitToExist(timeout: 10), "The conversation must offer a reply")
		reply.click()

		reply.typeText("See @notes")
		let path = row("notes-for-test.md", in: app)
		XCTAssertTrue(path.waitToExist(timeout: 15), "`@` in the reply must offer the agent's files")
		reply.typeKey(.escape, modifierFlags: [])
		XCTAssertTrue(path.waitToDisappear(timeout: 10), "Escape must close the menu")
		XCTAssertTrue(reply.exists, "and only the menu: the conversation stays open")

		reply.typeText("-")
		reply.typeKey(.delete, modifierFlags: [])
		XCTAssertTrue(path.waitToExist(timeout: 15), "Typing in the word asks again")
		reply.typeKey(.return, modifierFlags: [])
		waitUntil("Return must take the path, not send", timeout: 10) { reply.value as? String == "See @notes-for-test.md" }
	}

	@MainActor
	func testANewMessageCompletesOnceToNamesAnAgent() throws {
		continueAfterFailure = false
		let (app, _, scratch) = try launchWithANewAgent(self, scratchName: "sapphire-completion-new-message")
		try seedTheSpace(scratch)
		app.buttons["user-inbox-button"].firstMatch.click()
		let newMessage = app.buttons["user-inbox-new-message"].firstMatch
		XCTAssertTrue(newMessage.waitToExist(timeout: 10), "The inbox must offer a new message")
		newMessage.click()
		let to = app.textFields["user-inbox-new-message-to"].firstMatch
		XCTAssertTrue(to.waitToExist(timeout: 10), "The new message must have To")
		waitUntil("The new message must start in To", timeout: 10) { to.matches("hasKeyboardFocus == true") }
		app.typeText("Ec")
		// The suggestion chosen, as `UserInboxUITests` does: no click into the pane while the suggestions window is up.
		let echo = app.buttons["Echo, Work"].firstMatch
		XCTAssertTrue(echo.waitToExist(timeout: 10), "To must suggest the agent")
		echo.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).click()
		waitUntil("Choosing the suggestion must complete To", timeout: 10) { to.value as? String == "Echo" }
		XCTAssertTrue(echo.waitToDisappear(timeout: 10), "The suggestions must close once one is chosen")
		let body = app.textViews["user-inbox-new-message-body"].firstMatch
		body.click()

		body.typeText("@notes")
		let path = row("notes-for-test.md", in: app)
		XCTAssertTrue(path.waitToExist(timeout: 15), "`@` must offer the files of the agent To names")
		body.typeKey(.tab, modifierFlags: [])
		waitUntil("Tab must take the path", timeout: 10) { body.value as? String == "@notes-for-test.md" }
	}
}
