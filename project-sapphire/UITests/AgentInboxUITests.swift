import XCTest

/// The inbox widget's popover, with real clicks and keys: an ID copied with its toast, a subscription removed through
/// its form, the agent's notice of it dropped from the queue, and Escape. Its screenshots are in the Mac's appearance.
final class AgentInboxUITests: XCTestCase {
	@MainActor
	func testTheInboxPopoverCopiesAnIDRemovesASubscriptionWithAMessageAndDropsItsNotice() throws {
		continueAfterFailure = false
		// The toast stays up long enough for a busy machine's first look after the click (`DEVORA_TEST_TOAST_SECONDS`).
		let (app, editor, _) = try launchWithANewAgent(
			self, scratchName: "sapphire-inbox", environment: ["DEVORA_TEST_TOAST_SECONDS": "60"])
		let send = app.buttons["Send"]
		editor.click()
		// The fake CLI calls Devora's `subscribe` tool for "Nightly build" (`sleep 600`), as an agent would (`fake_cli.py`'s
		// `SHORTHANDS`: a long line typed can time out on a busy machine).
		editor.typeText("subscribe-nightly")
		waitUntil("The agent must be ready for its first turn", timeout: 15) { send.isEnabled }
		editor.typeKey(.return, modifierFlags: .command)
		let widget = app.descendants(matching: .any)["agent-inbox"].firstMatch
		waitUntil("The widget must show the subscription", timeout: 15) {
			widget.exists && (widget.value as? String)?.contains("1 subscribed") == true
		}

		widget.click()
		let popover = app.popovers.firstMatch
		XCTAssertTrue(popover.waitToExist(timeout: 10), "Clicking the widget must open its popover")
		// The row's Remove names it, as VoiceOver reads it.
		let row = app.buttons["Remove subscription #1, Nightly build"].firstMatch
		XCTAssertTrue(row.waitToExist(timeout: 10), "The popover must list the subscription")
		capture(popover, "the inbox popover")

		app.buttons["#1, copy"].firstMatch.click()
		XCTAssertTrue(
			app.staticTexts["Copied #1"].firstMatch.waitToExist(timeout: 10),
			"A click on the ID must say it was copied")
		capture(popover, "the inbox popover after copying #1")

		row.click()
		let message = popover.textFields.firstMatch
		XCTAssertTrue(message.waitToExist(timeout: 10), "Remove must open its form")
		message.click()
		message.typeText("not needed any more")
		capture(popover, "the removal form")
		// Return is the form's Remove, which closes the popover.
		message.typeKey(.return, modifierFlags: [])
		XCTAssertTrue(popover.waitToDisappear(timeout: 10), "Removing must close the popover")
		// The agent's notice of the removal waits in its queue for the countdown (half a minute outside the acceptance runs).
		waitUntil("The widget must show the notice queued for the agent", timeout: 15) {
			(widget.value as? String)?.contains("1 queued") == true
		}
		widget.click()
		XCTAssertTrue(popover.waitToExist(timeout: 10), "The popover opens again")
		XCTAssertTrue(
			app.staticTexts["The agent has no subscriptions."].firstMatch.waitToExist(timeout: 10), "The subscription must be gone")
		capture(popover, "the inbox popover with the notice queued")
		// The user drops the notice: the agent never gets it.
		let drop = popover.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Drop notification Nightly build'")).firstMatch
		XCTAssertTrue(drop.waitToExist(timeout: 10), "The queued notice must have its drop button")
		drop.click()
		XCTAssertTrue(
			app.staticTexts["Nothing is waiting for the agent."].firstMatch.waitToExist(timeout: 10), "The dropped notice must be gone")
		// Escape on the form is Cancel, and on the list closes the popover.
		app.typeKey(.escape, modifierFlags: [])
		XCTAssertTrue(popover.waitToDisappear(timeout: 10), "Escape must close the popover")
	}

	@MainActor
	private func capture(_ element: XCUIElement, _ name: String) {
		let screenshot = XCTAttachment(screenshot: element.screenshot())
		screenshot.name = name
		screenshot.lifetime = .keepAlways
		add(screenshot)
	}
}
