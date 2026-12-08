import XCTest

/// The user's own subscriptions with real clicks and keys: the empty pane's card, the subscribe form in the Manage sheet
/// with a command typed in, its message in the inbox, and the removal from the conversation's footer through the native
/// alert. Its screenshots are in the Mac's appearance.
final class UserSubscriptionsUITests: XCTestCase {
	@MainActor
	func testTheUserSubscribesToACommandAndRemovesItFromItsConversation() throws {
		continueAfterFailure = false
		let (app, _, _) = try launchWithANewAgent(self, scratchName: "sapphire-user-subscriptions")
		app.buttons["user-inbox-button"].firstMatch.click()
		let manage = app.buttons["user-subscriptions-manage"].firstMatch
		XCTAssertTrue(manage.waitForExistence(timeout: 10), "The empty pane must show the subscriptions' card")
		capture(app.windows.firstMatch, "the inbox with the subscriptions card")
		manage.click()

		// With no subscription yet, the sheet opens on the form.
		let subject = app.textFields["user-subscribe-subject"].firstMatch
		XCTAssertTrue(subject.waitForExistence(timeout: 10), "Subscribe… must open the form")
		app.radioButtons["Command"].firstMatch.click()
		subject.click()
		subject.typeText("Nightly build")
		let command = app.textFields["user-subscribe-command"].firstMatch
		XCTAssertTrue(command.waitForExistence(timeout: 10), "A command subscription must ask for the command")
		command.click()
		command.typeText("/bin/echo https://ci.invalid/7")
		capture(app.windows.firstMatch, "the subscribe form")
		app.buttons["user-subscribe-confirm"].firstMatch.click()

		let row = app.descendants(matching: .any).matching(identifier: "user-subscription-1").firstMatch
		XCTAssertTrue(row.waitForExistence(timeout: 15), "Subscribing must list the subscription in the sheet")
		capture(app.windows.firstMatch, "the subscriptions sheet")
		app.buttons["user-subscriptions-done"].firstMatch.click()

		let conversation = app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH 'user-inbox-row-'")).firstMatch
		XCTAssertTrue(conversation.waitForExistence(timeout: 15), "The command's line must arrive as a conversation")
		conversation.click()
		// The line as it came, with its web URL a link (`LinkedText`).
		XCTAssertTrue(app.links["https://ci.invalid/7"].firstMatch.waitForExistence(timeout: 10), "The conversation must show the line, its URL a link")
		let remove = app.buttons["user-subscription-remove"].firstMatch
		XCTAssertTrue(remove.waitForExistence(timeout: 10), "A running subscription's conversation must offer its removal")
		capture(app.windows.firstMatch, "a subscription's conversation")
		remove.click()
		// The alert's Remove, not the footer's button that opened it.
		let confirm = app.buttons.matching(NSPredicate(format: "label == 'Remove' AND identifier != 'user-subscription-remove'")).firstMatch
		XCTAssertTrue(confirm.waitForExistence(timeout: 10), "Removing must ask first, in a native alert")
		capture(app.windows.firstMatch, "the removal alert")
		confirm.click()
		XCTAssertTrue(remove.waitForNonExistence(timeout: 10), "Once removed, the footer goes")
		XCTAssertTrue(app.links["https://ci.invalid/7"].firstMatch.exists, "What it sent stays")
	}

	private func capture(_ element: XCUIElement, _ name: String) {
		let screenshot = XCTAttachment(screenshot: element.screenshot())
		screenshot.name = name
		screenshot.lifetime = .keepAlways
		add(screenshot)
	}
}
