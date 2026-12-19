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
		XCTAssertTrue(row.waitToExist(timeout: 10), "The button must open the inbox, listing the question")
		XCTAssertEqual(row.label, "Echo, Question, What next?, unread", "A row reads its sender, kind, subject and state")
		capture(app.windows.firstMatch, "the inbox with an unread question")

		row.click()
		let reply = app.textViews["user-inbox-reply"].firstMatch
		XCTAssertTrue(reply.waitToExist(timeout: 10), "Opening an agent's conversation must show the reply bar")
		waitUntil("Opening it must mark it read", timeout: 10) { button.label == "Inbox" }
		reply.click()
		reply.typeText("Take 329")
		reply.typeKey(.return, modifierFlags: .command)
		let sent = message("Take 329", in: app)
		XCTAssertTrue(sent.waitToExist(timeout: 15), "Command+Return must send the reply into the conversation")
		waitUntil("Sending must clear the reply bar", timeout: 10) { (reply.value as? String)?.isEmpty == true }
		capture(app.windows.firstMatch, "the conversation after the reply")

		// The "⋯" and its Mark “New” from Here aren't driven here: on CI's runners the hover often didn't show it (no message
		// heard a hover), cause unknown, so the step was removed rather than re-run; the acceptance scenario covers Mark
		// “New” from Here.
		app.buttons["user-inbox-delete"].firstMatch.click()
		// The alert's Delete, not the conversation's own Delete button that opened it.
		let delete = app.buttons.matching(NSPredicate(format: "label == 'Delete' AND identifier != 'user-inbox-delete'")).firstMatch
		XCTAssertTrue(delete.waitToExist(timeout: 10), "Delete must ask first, in a native alert")
		capture(app.windows.firstMatch, "the delete alert")
		delete.click()
		XCTAssertTrue(row.waitToDisappear(timeout: 10), "Confirming must delete the conversation")
		XCTAssertTrue(
			app.staticTexts["No messages"].firstMatch.waitToExist(timeout: 10), "With nothing left, the pane says so")
	}

	/// An agent's message drawn as Markdown, and a click on each of its links: the one on the web opens, the `file:` one
	/// doesn't. The app records the links it opens (`DEVORA_TEST_OPENED_LINKS`) in place of opening them.
	@MainActor
	func testAnAgentsMarkdownMessageIsDrawnAndOnlyItsWebLinksOpen() throws {
		continueAfterFailure = false
		let opened = FileManager.default.temporaryDirectory.appending(path: "opened-links-\(UUID().uuidString)")
		addTeardownBlock { try? FileManager.default.removeItem(at: opened) }
		let (app, editor, _) = try launchWithANewAgent(
			self, scratchName: "sapphire-user-inbox-markdown", environment: ["DEVORA_TEST_OPENED_LINKS": opened.path])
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
		XCTAssertTrue(row.waitToExist(timeout: 10), "The button must open the inbox, listing the message")
		// The row is one element, so its preview line (`UserInboxRow.preview`, unit-tested) is checked in the capture.
		capture(app.windows.firstMatch, "the list's preview of a Markdown message")
		row.click()
		let web = app.links["the run"].firstMatch
		XCTAssertTrue(web.waitToExist(timeout: 10), "A Markdown link is drawn as its text, not its target")
		capture(app.windows.firstMatch, "an agent's message in Markdown")
		let file = app.links["the logs folder"].firstMatch
		XCTAssertTrue(file.exists, "A link that isn't on the web is still drawn")

		// Clicked at their points, not with `click()`: on macOS 27 a link inside selectable text reports itself not hittable,
		// so XCUITest would scroll for it first, though a click at its point does reach it.
		file.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).click()
		web.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).click()
		// The app decides each click as it comes, so once the web link is recorded, the file: link's click was decided too.
		let recorded = { (try? String(contentsOf: opened, encoding: .utf8)) ?? "" }
		waitUntil("A click on a web link must open it", timeout: 10) { recorded().contains("https://example.invalid/runs/7") }
		XCTAssertEqual(recorded(), "https://example.invalid/runs/7\n", "A file: link must not open")
	}

	/// A drag across an agent's message, from inside its first paragraph to inside its last, selects all between, list
	/// included, while the reply bar keeps the keys; Command+C copies it. The app copies to a pasteboard of this test's
	/// own, never the clipboard of whoever's Mac this runs on.
	@MainActor
	func testADragSelectsAcrossAMessageAndCommandCCopiesIt() throws {
		continueAfterFailure = false
		let copies = "devora-uitest-\(UUID().uuidString)"
		addTeardownBlock { NSPasteboard(name: NSPasteboard.Name(copies)).releaseGlobally() }
		let (app, editor, _) = try launchWithANewAgent(
			self, scratchName: "sapphire-user-inbox-select", environment: ["DEVORA_TEST_PASTEBOARD": copies])
		editor.click()
		// A paragraph, a two-item list and a paragraph (`fake_cli.py`'s `SHORTHANDS`).
		editor.typeText("tell-user-markdown")
		waitUntil("The agent must be ready for its first turn", timeout: 15) { app.buttons["Send"].isEnabled }
		editor.typeKey(.return, modifierFlags: .command)
		let button = app.buttons["user-inbox-button"].firstMatch
		waitUntil("The inbox button must count the message", timeout: 15) { button.exists && button.label == "Inbox, 1 unread" }
		button.click()
		let row = app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH 'user-inbox-row-'")).firstMatch
		XCTAssertTrue(row.waitToExist(timeout: 10), "The button must open the inbox, listing the message")
		row.click()
		let reply = app.textViews["user-inbox-reply"].firstMatch
		XCTAssertTrue(reply.waitToExist(timeout: 10), "Opening an agent's conversation must show the reply bar")
		reply.click()
		let message = app.textViews.matching(NSPredicate(format: "value BEGINSWITH %@", "Build 7 failed")).firstMatch
		XCTAssertTrue(message.waitToExist(timeout: 10), "The message must be drawn as text VoiceOver reads")

		// Inside its first line, to inside its last (four lines: a paragraph, two items, a paragraph).
		let origin = message.coordinate(withNormalizedOffset: .zero)
		let start = origin.withOffset(CGVector(dx: 30, dy: 8))
		let end = message.coordinate(withNormalizedOffset: CGVector(dx: 0, dy: 1)).withOffset(CGVector(dx: 60, dy: -8))
		start.click(forDuration: 0.2, thenDragTo: end)
		reply.typeText("x")
		waitUntil("Typing after a selection must still reach the reply bar", timeout: 10) { (reply.value as? String) == "x" }
		app.typeKey("c", modifierFlags: .command)
		let pasteboard = NSPasteboard(name: NSPasteboard.Name(copies))
		waitUntil("Command+C must copy the selection across the message, its list included", timeout: 10) {
			let copied = pasteboard.string(forType: .string) ?? ""
			return copied.contains("•\tone flaky test\n•\tone real failure\n\nThe") && !copied.hasPrefix("Build 7 failed")
		}
		XCTAssertNotNil(pasteboard.data(forType: .rtf), "and as rich text too")
	}

	/// The user starts a conversation with an agent: To's suggestions (an agent picked from them), Cancel's choice to
	/// keep a draft, which New Message… brings back, and the conversation Send opens.
	@MainActor
	func testTheUserStartsAConversationWithAnAgent() throws {
		continueAfterFailure = false
		let (app, _, _) = try launchWithANewAgent(self, scratchName: "sapphire-user-inbox-new-message")
		app.buttons["user-inbox-button"].firstMatch.click()
		let newMessage = app.buttons["user-inbox-new-message"].firstMatch
		XCTAssertTrue(newMessage.waitToExist(timeout: 10), "The empty pane must offer New Message…")
		capture(app.windows["main"].firstMatch, "the empty pane's cards")
		newMessage.click()

		let to = app.textFields["user-inbox-new-message-to"].firstMatch
		XCTAssertTrue(to.waitToExist(timeout: 10), "New Message… must open the new message")
		// No click into the pane while the system's suggestions window is up: macOS 27 reports the main window disabled
		// meanwhile, with no hit point in it. Nothing is suggested until something is typed, nor once one is chosen.
		waitUntil("The new message must start in To", timeout: 10) { to.matches("hasKeyboardFocus == true") }
		app.typeText("Ec")
		// The suggestion row, a button named by the agent and its profile; clicked at its point, as a menu row may not
		// report itself hittable.
		let echo = app.buttons["Echo, Work"].firstMatch
		XCTAssertTrue(echo.waitToExist(timeout: 10), "To must suggest the agent whose name starts with what's typed")
		capture(app.windows["main"].firstMatch, "To's suggestions")
		echo.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).click()
		waitUntil("Choosing the suggestion must complete To", timeout: 10) { to.value as? String == "Echo" }
		XCTAssertTrue(app.staticTexts["user-inbox-new-message-profile"].firstMatch.exists, "The chosen agent's profile shows")
		XCTAssertTrue(echo.waitToDisappear(timeout: 10), "Choosing the suggestion must close the suggestions")

		let subject = app.textFields["user-inbox-new-message-subject"].firstMatch
		app.typeKey(.tab, modifierFlags: [])
		waitUntil("Tab must go from To to Subject", timeout: 10) { subject.matches("hasKeyboardFocus == true") }
		app.typeText("Notes")
		app.buttons["user-inbox-new-message-cancel"].firstMatch.click()
		// The alert's, not the Touch Bar's copy of its default button.
		let keep = app.sheets.buttons["Keep as Draft"].firstMatch
		XCTAssertTrue(keep.waitToExist(timeout: 10), "Cancel with something written must ask")
		capture(app.windows["main"].firstMatch, "Cancel's question")
		keep.click()
		XCTAssertTrue(newMessage.waitToExist(timeout: 10), "Keeping the draft closes the new message")
		newMessage.click()
		XCTAssertTrue(to.waitToExist(timeout: 10), "New Message… opens the new message again")
		waitUntil("New Message… must bring the draft back", timeout: 10) {
			to.value as? String == "Echo" && subject.value as? String == "Notes"
		}

		let text = app.textViews["user-inbox-new-message-body"].firstMatch
		text.click()
		text.typeText("Draft them.")
		capture(app.windows["main"].firstMatch, "a new message ready to send")
		let send = app.buttons["user-inbox-new-message-send"].firstMatch
		waitUntil("Send must be enabled", timeout: 10) { send.isEnabled }
		send.click()

		let row = app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH 'user-inbox-row-'")).firstMatch
		XCTAssertTrue(row.waitToExist(timeout: 15), "Send must start the conversation")
		XCTAssertEqual(row.label, "To Echo, Notes", "Its row says who it's to")
		XCTAssertTrue(app.textViews["user-inbox-reply"].firstMatch.waitToExist(timeout: 10), "It opens, with the reply bar")
		XCTAssertTrue(message("Draft them.", in: app).exists, "with the message in it")
		XCTAssertFalse(app.buttons["user-inbox-mark-unread"].firstMatch.isEnabled, "Nothing to mark unread until the agent writes")
		capture(app.windows["main"].firstMatch, "the conversation the user started")
	}

	/// Tab through the new message by keyboard alone. Where the focus is, is told by where the next typed text lands: the
	/// main window reports itself disabled while the suggestions window shows, so a focus query isn't reliable then.
	@MainActor
	func testTabFillsInToAndMovesThroughTheNewMessage() throws {
		continueAfterFailure = false
		let (app, _, _) = try launchWithANewAgent(self, scratchName: "sapphire-user-inbox-new-message-tab")
		app.buttons["user-inbox-button"].firstMatch.click()
		let newMessage = app.buttons["user-inbox-new-message"].firstMatch
		XCTAssertTrue(newMessage.waitToExist(timeout: 10), "The empty pane must offer New Message…")
		newMessage.click()
		let to = app.textFields["user-inbox-new-message-to"].firstMatch
		let subject = app.textFields["user-inbox-new-message-subject"].firstMatch
		let body = app.textViews["user-inbox-new-message-body"].firstMatch
		XCTAssertTrue(to.waitToExist(timeout: 10), "New Message… must open the new message")
		waitUntil("The new message must start in To", timeout: 10) { to.matches("hasKeyboardFocus == true") }
		let echo = app.buttons["Echo, Work"].firstMatch

		// After an arrow, which row it highlighted isn't known, so Tab fills in nothing and moves on.
		app.typeText("Ec")
		XCTAssertTrue(echo.waitToExist(timeout: 10), "To must suggest Echo")
		app.typeKey(.downArrow, modifierFlags: [])
		app.typeKey(.tab, modifierFlags: [])
		app.typeText("N")
		waitUntil("Tab after an arrow must move to Subject, filling in nothing", timeout: 10) {
			subject.value as? String == "N" && to.value as? String == "Ec"
		}

		// Each move into a field selects its text: the right arrow keeps what's there, to type after it.
		app.typeKey(.tab, modifierFlags: .shift)
		app.typeKey(.rightArrow, modifierFlags: [])
		app.typeText("h")
		XCTAssertTrue(echo.waitToExist(timeout: 10), "Shift+Tab must go back to To, which suggests Echo again")
		app.typeKey(.tab, modifierFlags: [])
		waitUntil("Tab must fill in the top suggestion", timeout: 10) { to.value as? String == "Echo" }
		XCTAssertTrue(echo.waitToDisappear(timeout: 10), "Filling it in must close the suggestions")
		app.typeText("!")
		waitUntil("The focus must stay in To", timeout: 10) { to.value as? String == "Echo!" }
		app.typeKey(.delete, modifierFlags: [])

		app.typeKey(.tab, modifierFlags: [])
		app.typeKey(.rightArrow, modifierFlags: [])
		app.typeText("otes")
		waitUntil("Tab with no suggestions must move to Subject", timeout: 10) { subject.value as? String == "Notes" }
		app.typeKey(.tab, modifierFlags: [])
		app.typeText("Hi")
		waitUntil("Tab in Subject must move to the message", timeout: 10) { body.value as? String == "Hi" }
		app.typeKey(.tab, modifierFlags: .shift)
		app.typeKey(.rightArrow, modifierFlags: [])
		app.typeText("!")
		waitUntil("Shift+Tab in the message must go back to Subject", timeout: 10) {
			subject.value as? String == "Notes!" && body.value as? String == "Hi"
		}
		capture(app.windows["main"].firstMatch, "a new message written by keyboard")
	}

	/// A message in the conversation: selectable text, a text view whose value is its text, not a static text. Not the
	/// reply bar or the new message's body, which are text views too and hold the same text until it's sent.
	private func message(_ text: String, in app: XCUIApplication) -> XCUIElement {
		app.textViews.matching(NSPredicate(
			format: "value == %@ AND NOT (identifier IN %@)", text, ["user-inbox-reply", "user-inbox-new-message-body"])).firstMatch
	}

	private func capture(_ element: XCUIElement, _ name: String) {
		let screenshot = XCTAttachment(screenshot: element.screenshot())
		screenshot.name = name
		screenshot.lifetime = .keepAlways
		add(screenshot)
	}
}
