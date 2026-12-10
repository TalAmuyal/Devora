import AppKit
import XCTest

/// The user inbox with real clicks and keys: the toolbar button's count as VoiceOver reads it, the tab it opens, a row's
/// label, a reply typed and sent with Command+Return through the real composer, a message's "⋯" shown on hover and its
/// Mark “New” from Here, and the delete alert. Its screenshots
/// are in the Mac's appearance.
final class UserInboxUITests: XCTestCase {
	@MainActor
	func testTheUserReadsRepliesToAndDeletesAnAgentsQuestion() throws {
		continueAfterFailure = false
		// The hover's evidence (`hoverEvidence`): whether the message heard the pointer at all; beside the scratch
		// directories, in the runner's temporary directory, which the app writes to.
		let inputTrace = FileManager.default.temporaryDirectory.appending(path: "inbox-input-trace-\(UUID().uuidString).log")
		addTeardownBlock { try? FileManager.default.removeItem(at: inputTrace) }
		let (app, editor, _) = try launchWithANewAgent(
			self, scratchName: "sapphire-user-inbox", environment: ["DEVORA_INPUT_TRACE": inputTrace.path])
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

		// The "⋯" shows only while the pointer is over a message; its Mark “New” from Here marks the conversation unread
		// again, from the agent's message on.
		// The message in the open conversation, not the list's preview of it.
		let conversation = app.scrollViews["user-inbox-conversation"].firstMatch
		let question = conversation.staticTexts.matching(NSPredicate(format: "value BEGINSWITH '#349'")).firstMatch
		let hoverStart = ProcessInfo.processInfo.systemUptime
		question.hover()
		let more = app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH 'user-inbox-message-more-'")).firstMatch
		XCTAssertTrue(
			more.waitForExistence(timeout: 10),
			"The pointer over a message must show its \u{22EF}; \(hoverEvidence(app, over: question, in: conversation, trace: inputTrace, since: hoverStart))")
		more.click()
		let markNew = app.menuItems["user-inbox-mark-new"].firstMatch
		XCTAssertTrue(markNew.waitForExistence(timeout: 10), "\u{22EF} must open the message's menu")
		markNew.click()
		XCTAssertTrue(
			app.descendants(matching: .any)["user-inbox-new-divider"].firstMatch.waitForExistence(timeout: 10),
			"Mark \u{201C}New\u{201D} from Here must put the divider above the message")
		waitUntil("It must mark the conversation unread again", timeout: 10) { button.label == "Inbox, 1 unread" }
		capture(app.windows.firstMatch, "the conversation marked new from the agent's message")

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
		XCTAssertTrue(row.waitForExistence(timeout: 10), "The button must open the inbox, listing the message")
		// The row is one element, so its preview line (`UserInboxRow.preview`, unit-tested) is checked in the capture.
		capture(app.windows.firstMatch, "the list's preview of a Markdown message")
		row.click()
		let web = app.links["the run"].firstMatch
		XCTAssertTrue(web.waitForExistence(timeout: 10), "A Markdown link is drawn as its text, not its target")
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

	/// The user starts a conversation with an agent: To's suggestions (an agent picked from them), Cancel's choice to
	/// keep a draft, which New Message… brings back, and the conversation Send opens.
	@MainActor
	func testTheUserStartsAConversationWithAnAgent() throws {
		continueAfterFailure = false
		let (app, _, _) = try launchWithANewAgent(self, scratchName: "sapphire-user-inbox-new-message")
		app.buttons["user-inbox-button"].firstMatch.click()
		let newMessage = app.buttons["user-inbox-new-message"].firstMatch
		XCTAssertTrue(newMessage.waitForExistence(timeout: 10), "The empty pane must offer New Message…")
		capture(app.windows["main"].firstMatch, "the empty pane's cards")
		newMessage.click()

		let to = app.textFields["user-inbox-new-message-to"].firstMatch
		XCTAssertTrue(to.waitForExistence(timeout: 10), "New Message… must open the new message")
		// No click into the pane while the system's suggestions window is up: macOS 27 reports the main window disabled
		// meanwhile, with no hit point in it. Nothing is suggested until something is typed, nor once one is chosen.
		waitUntil("The new message must start in To", timeout: 10) { to.matches("hasKeyboardFocus == true") }
		app.typeText("Ec")
		// The suggestion row, a button named by the agent and its profile; clicked at its point, as a menu row may not
		// report itself hittable.
		let echo = app.buttons["Echo, Work"].firstMatch
		XCTAssertTrue(echo.waitForExistence(timeout: 10), "To must suggest the agent whose name starts with what's typed")
		capture(app.windows["main"].firstMatch, "To's suggestions")
		echo.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).click()
		waitUntil("Choosing the suggestion must complete To", timeout: 10) { to.value as? String == "Echo" }
		XCTAssertTrue(app.staticTexts["user-inbox-new-message-profile"].firstMatch.exists, "The chosen agent's profile shows")
		XCTAssertTrue(echo.waitForNonExistence(timeout: 10), "Choosing the suggestion must close the suggestions")

		let subject = app.textFields["user-inbox-new-message-subject"].firstMatch
		app.typeKey(.tab, modifierFlags: [])
		waitUntil("Tab must go from To to Subject", timeout: 10) { subject.matches("hasKeyboardFocus == true") }
		app.typeText("Notes")
		app.buttons["user-inbox-new-message-cancel"].firstMatch.click()
		// The alert's, not the Touch Bar's copy of its default button.
		let keep = app.sheets.buttons["Keep as Draft"].firstMatch
		XCTAssertTrue(keep.waitForExistence(timeout: 10), "Cancel with something written must ask")
		capture(app.windows["main"].firstMatch, "Cancel's question")
		keep.click()
		XCTAssertTrue(newMessage.waitForExistence(timeout: 10), "Keeping the draft closes the new message")
		newMessage.click()
		XCTAssertTrue(to.waitForExistence(timeout: 10))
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
		XCTAssertTrue(row.waitForExistence(timeout: 15), "Send must start the conversation")
		XCTAssertEqual(row.label, "To Echo, Notes", "Its row says who it's to")
		XCTAssertTrue(app.textViews["user-inbox-reply"].firstMatch.waitForExistence(timeout: 10), "It opens, with the reply bar")
		XCTAssertTrue(app.staticTexts["Draft them."].firstMatch.exists, "with the message in it")
		XCTAssertFalse(app.buttons["user-inbox-mark-unread"].firstMatch.isEnabled, "Nothing to mark unread until the agent writes")
		capture(app.windows["main"].firstMatch, "the conversation the user started")
	}

	private func capture(_ element: XCUIElement, _ name: String) {
		let screenshot = XCTAttachment(screenshot: element.screenshot())
		screenshot.name = name
		screenshot.lifetime = .keepAlways
		add(screenshot)
	}

	/// What tells a hover's failure apart: whether Devora was frontmost, where the pointer is against the message it
	/// hovered, the pane that holds the message, and what the app's trace says since the hover began: the pointer events
	/// it received (none: the move never reached Devora), which window was key (hover tracking needs it), and the hovers
	/// the messages heard (an enter with no "⋯": the button isn't in the accessibility tree).
	private func hoverEvidence(_ app: XCUIApplication, over element: XCUIElement, in pane: XCUIElement, trace: URL, since start: TimeInterval) -> String {
		let lines = ((try? String(contentsOf: trace, encoding: .utf8)) ?? "").split(separator: "\n")
		let since = lines.filter { Double($0.prefix { $0 != " " }).map { $0 >= start } ?? false }
		let pointer = since.filter { $0.contains(" pointer ") }
		let keys = lines.filter { $0.contains(" key") && $0.contains(" window ") && !$0.contains(" pointer ") }
		let hovers = since.filter { $0.contains("inbox hover:") }
		let frontmost = NSWorkspace.shared.frontmostApplication?.bundleIdentifier ?? "none"
		// AppKit's pointer is from the bottom of the main screen, XCUITest's frames from its top.
		let location = NSEvent.mouseLocation
		let at = CGPoint(x: location.x, y: (NSScreen.screens.first?.frame.height ?? 0) - location.y)
		let target = element.exists ? element.frame : .null
		return "frontmost \(frontmost), app state \(app.state.rawValue), pointer \(at), "
			+ "the message's text \(target) (pointer inside: \(target.contains(at))), the conversation \(pane.exists ? pane.frame : .null); "
			+ "since the hover: \(pointer.count) pointer events (last: \(pointer.last.map(String.init) ?? "none")), "
			+ "hovers heard: \(hovers.isEmpty ? "none" : hovers.joined(separator: "; ")); "
			+ "key window changes: \(keys.isEmpty ? "none" : keys.suffix(4).joined(separator: "; ")) (\(lines.count) trace lines)"
	}
}
