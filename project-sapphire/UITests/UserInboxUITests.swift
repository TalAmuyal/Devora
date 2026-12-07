import XCTest

/// The user inbox with real clicks and keys: the toolbar button's count as VoiceOver reads it, the tab it opens, a row's
/// label, a reply typed and sent with Command+Return through the real composer, and the delete alert. Its screenshots
/// are in the Mac's appearance.
final class UserInboxUITests: XCTestCase {
	@MainActor
	func testTheUserReadsRepliesToAndDeletesAnAgentsQuestion() throws {
		continueAfterFailure = false
		let (app, editor, _) = try launchWithANewAgent(self, scratchName: "sapphire-user-inbox")
		let send = app.buttons["Send"]
		editor.click()
		// The fake CLI calls Devora's `message_user` tool with a question (`fake_cli.py`'s `SHORTHANDS`).
		editor.typeText("ask-user")
		waitUntil("The agent must be ready for its first turn", timeout: 15) { send.isEnabled }
		editor.typeKey(.return, modifierFlags: .command)

		let button = app.buttons["user-inbox-button"].firstMatch
		waitUntil("The inbox button must count the question", timeout: 15) { button.exists && button.label == "Inbox, 1 unread" }
		button.click()
		let row = app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH 'user-inbox-row-'")).firstMatch
		XCTAssertTrue(row.waitForExistence(timeout: 10), "The button must open the inbox, listing the question")
		XCTAssertEqual(row.label, "Echo, Question, What next?, unread", "A row reads its sender, kind, subject and state")
		capture(app.windows.firstMatch, "the inbox with an unread question")

		row.click()
		let reply = app.textViews["user-inbox-reply"].firstMatch
		XCTAssertTrue(reply.waitForExistence(timeout: 10), "Opening an agent's conversation must show the reply bar")
		waitUntil("Opening it must mark it read", timeout: 10) { button.label == "Inbox" }
		reply.click()
		reply.typeText("Take 329")
		reply.typeKey(.return, modifierFlags: .command)
		let sent = app.staticTexts["Take 329"].firstMatch
		XCTAssertTrue(sent.waitForExistence(timeout: 15), "Command+Return must send the reply into the conversation")
		waitUntil("Sending must clear the reply bar", timeout: 10) { (reply.value as? String)?.isEmpty == true }
		capture(app.windows.firstMatch, "the conversation after the reply")

		app.buttons["user-inbox-delete"].firstMatch.click()
		// The alert's Delete, not the conversation's own Delete button that opened it.
		let delete = app.buttons.matching(NSPredicate(format: "label == 'Delete' AND identifier != 'user-inbox-delete'")).firstMatch
		XCTAssertTrue(delete.waitForExistence(timeout: 10), "Delete must ask first, in a native alert")
		capture(app.windows.firstMatch, "the delete alert")
		delete.click()
		XCTAssertTrue(row.waitForNonExistence(timeout: 10), "Confirming must delete the conversation")
		XCTAssertTrue(
			app.staticTexts["No messages"].firstMatch.waitForExistence(timeout: 10), "With nothing left, the pane says so")
	}

	/// An agent's message drawn as Markdown, and a link that isn't on the web staying shut when clicked (one that opened
	/// would bring Finder forward).
	@MainActor
	func testAnAgentsMarkdownMessageIsDrawnAndOnlyItsWebLinksOpen() throws {
		continueAfterFailure = false
		let (app, editor, _) = try launchWithANewAgent(self, scratchName: "sapphire-user-inbox-markdown")
		let send = app.buttons["Send"]
		editor.click()
		// The fake CLI tells the user of a failed build, in Markdown (`fake_cli.py`'s `SHORTHANDS`).
		editor.typeText("tell-user-markdown")
		waitUntil("The agent must be ready for its first turn", timeout: 15) { send.isEnabled }
		editor.typeKey(.return, modifierFlags: .command)

		let button = app.buttons["user-inbox-button"].firstMatch
		waitUntil("The inbox button must count the message", timeout: 15) { button.exists && button.label == "Inbox, 1 unread" }
		button.click()
		let row = app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH 'user-inbox-row-'")).firstMatch
		XCTAssertTrue(row.waitForExistence(timeout: 10), "The button must open the inbox, listing the message")
		// The row is one element, so its preview line (`UserInboxRow.preview`, unit-tested) is checked in the capture.
		capture(app.windows.firstMatch, "the list's preview of a Markdown message")
		row.click()
		let web = app.links["the run"].firstMatch
		XCTAssertTrue(web.waitForExistence(timeout: 10), "A Markdown link is drawn as its text, not its target")
		capture(app.windows.firstMatch, "an agent's message in Markdown")

		let file = app.links["the logs folder"].firstMatch
		XCTAssertTrue(file.exists, "A link that isn't on the web is still drawn")
		file.click()
		// Something the user does after the click, and its effect, so that a link that had opened would have taken the front.
		app.buttons["user-inbox-mark-unread"].firstMatch.click()
		waitUntil("Mark as Unread must count the message again", timeout: 10) { button.label == "Inbox, 1 unread" }
		XCTAssertEqual(app.state, .runningForeground, "A file: link must not open, so Devora stays in front")
	}

	private func capture(_ element: XCUIElement, _ name: String) {
		let screenshot = XCTAttachment(screenshot: element.screenshot())
		screenshot.name = name
		screenshot.lifetime = .keepAlways
		add(screenshot)
	}
}
