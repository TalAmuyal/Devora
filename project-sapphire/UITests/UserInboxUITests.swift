import AppKit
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
		// DIAGNOSTIC (temporary, CI only): what is under each link's point, and whether a click there reaches it.
		let report = [diagnose(web), diagnose(file),
			"window \(app.windows.firstMatch.frame), screen \(NSScreen.screens.first?.frame ?? .zero), pointer \(NSEvent.mouseLocation)",
			"macOS \(ProcessInfo.processInfo.operatingSystemVersionString)"].joined(separator: "\n")
		print("DIAG-513\n\(report)")
		let attachment = XCTAttachment(string: report)
		attachment.name = "diag-513"
		attachment.lifetime = .keepAlways
		add(attachment)
		web.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).click()
		waitUntil("DIAG: a click at the web link's point must open it, taking Devora out of the front", timeout: 20) {
			app.state != .runningForeground
		}
		print("DIAG-513 web link opened: Devora left the front")
		app.activate()
		waitUntil("DIAG: Devora must come back to the front", timeout: 20) { app.state == .runningForeground }
		file.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).click()
		// Something the user does after the click, and its effect, so that a link that had opened would have taken the front.
		app.buttons["user-inbox-mark-unread"].firstMatch.click()
		waitUntil("Mark as Unread must count the message again", timeout: 10) { button.label == "Inbox, 1 unread" }
		XCTAssertEqual(app.state, .runningForeground, "A file: link must not open, so Devora stays in front")
	}

	/// DIAGNOSTIC (temporary): the element's hittability and the accessibility element at its middle.
	private func diagnose(_ element: XCUIElement) -> String {
		let frame = element.frame
		let point = CGPoint(x: frame.midX, y: frame.midY)
		var line = "\(element.label): hittable \(element.isHittable), frame \(frame), point \(point)"
		guard let pid = NSRunningApplication.runningApplications(withBundleIdentifier: "dev.devora.sapphire.dev").first?.processIdentifier
		else { return line + ", no pid" }
		var hit: AXUIElement?
		let result = AXUIElementCopyElementAtPosition(AXUIElementCreateApplication(pid), Float(point.x), Float(point.y), &hit)
		line += ", AX result \(result.rawValue)"
		var current = hit
		for depth in 0..<4 {
			guard let element = current else { break }
			func attribute(_ name: String) -> String {
				var value: CFTypeRef?
				AXUIElementCopyAttributeValue(element, name as CFString, &value)
				return value.map { "\($0)" } ?? "-"
			}
			line += "\n  [\(depth)] role \(attribute(kAXRoleAttribute)), subrole \(attribute(kAXSubroleAttribute)), "
				+ "description \(attribute(kAXDescriptionAttribute)), title \(attribute(kAXTitleAttribute)), "
				+ "value \(attribute(kAXValueAttribute).prefix(80)), identifier \(attribute("AXIdentifier"))"
			var parent: CFTypeRef?
			AXUIElementCopyAttributeValue(element, kAXParentAttribute as CFString, &parent)
			current = parent.map { $0 as! AXUIElement }
		}
		return line
	}

	private func capture(_ element: XCUIElement, _ name: String) {
		let screenshot = XCTAttachment(screenshot: element.screenshot())
		screenshot.name = name
		screenshot.lifetime = .keepAlways
		add(screenshot)
	}
}
