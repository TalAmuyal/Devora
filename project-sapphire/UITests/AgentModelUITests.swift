import XCTest

/// The Model widget's popover with real input: the search field has the focus when it opens, the arrows move the
/// highlight, Return picks it, Escape closes, and a click picks a row. What the pick sends is read from the fake CLI's report.
final class AgentModelUITests: XCTestCase {
	@MainActor
	func testTheModelPopoverIsDrivenFromTheKeyboardAndAPickReachesTheCLI() throws {
		continueAfterFailure = false
		let (app, editor, scratch) = try launchWithANewAgent(self, scratchName: "sapphire-model")
		let send = app.buttons["Send"]
		editor.click()
		editor.typeText("first")
		// Send is enabled once the agent runs (and has been offered its models) and the draft isn't empty.
		waitUntil("The agent must be ready for its first turn", timeout: 15) { send.isEnabled }

		let widget = app.descendants(matching: .any)["agent-model"]
		widget.click()
		let popover = app.popovers.firstMatch
		XCTAssertTrue(popover.waitToExist(timeout: 10), "Clicking the widget must open its popover")
		let search = app.textFields["agent-model-search"]
		waitUntil("The search field has the focus when the popover opens", timeout: 15) {
			NSPredicate(format: "hasKeyboardFocus == true").evaluate(with: search)
		}
		let anchored = popover.frame
		// Typed without a click: "son" leaves the Sonnet alias, then Sonnet 5.5, 5 and 4.6, the first highlighted.
		app.typeText("son")
		waitUntil("Typing narrows the list", timeout: 15) {
			!app.descendants(matching: .any)["agent-model-row-opus"].exists
				&& app.descendants(matching: .any)["agent-model-row-claude-sonnet-4-6"].exists
		}
		XCTAssertEqual(popover.frame, anchored, "Narrowing must not move or resize the popover")
		app.typeKey(.downArrow, modifierFlags: [])
		app.typeKey(.downArrow, modifierFlags: [])
		app.typeKey(.upArrow, modifierFlags: [])
		app.typeKey(.return, modifierFlags: [])
		XCTAssertTrue(popover.waitToDisappear(timeout: 10), "Return must pick the highlighted model and close the popover")

		let report = scratch.appending(path: "fake-report.jsonl")
		/// The models the fake CLI was told to switch to, in order.
		func told() -> [String]? {
			(try? String(contentsOf: report, encoding: .utf8))?
				.split(separator: "\n")
				.compactMap { try? JSONSerialization.jsonObject(with: Data($0.utf8)) as? [String: Any] }
				.filter { $0["kind"] as? String == "set_model" }
				.compactMap { $0["model"] as? String }
		}
		waitUntil("The pick must reach the CLI, the agent being idle", timeout: 15) { told() == ["claude-sonnet-5-5"] }
		waitUntil("The widget names the pick, marked until it answers", timeout: 15) {
			(widget.value as? String) == "Sonnet 5.5, no reply from it yet"
		}

		widget.click()
		XCTAssertTrue(popover.waitToExist(timeout: 10), "The popover opens again")
		app.typeKey(.escape, modifierFlags: [])
		XCTAssertTrue(popover.waitToDisappear(timeout: 10), "Escape must close the popover")

		// A model's full ID typed exactly shows every row (as a model field does for the value it holds): Return picks the typed model, not the first row.
		widget.click()
		XCTAssertTrue(popover.waitToExist(timeout: 10), "The popover opens again")
		waitUntil("The search field has the focus when the popover opens", timeout: 15) {
			NSPredicate(format: "hasKeyboardFocus == true").evaluate(with: search)
		}
		app.typeText("claude-sonnet-4-6")
		app.typeKey(.return, modifierFlags: [])
		XCTAssertTrue(popover.waitToDisappear(timeout: 10), "Return must pick the typed model and close the popover")
		waitUntil("A second pick must reach the CLI", timeout: 15) { told()?.count == 2 }
		XCTAssertEqual(told(), ["claude-sonnet-5-5", "claude-sonnet-4-6"], "Return must pick the model whose ID was typed")

		// A click on a row picks it, on release, and closes the popover; nothing beneath acts on the click (no second pick,
		// no popover reopened), and the app still takes Command-Q, which teardown sends.
		widget.click()
		XCTAssertTrue(popover.waitToExist(timeout: 10), "The popover opens again")
		let opus = app.descendants(matching: .any)["agent-model-row-opus"].firstMatch
		XCTAssertTrue(opus.waitToExist(timeout: 15), "The full list shows again")
		opus.click()
		XCTAssertTrue(popover.waitToDisappear(timeout: 10), "A click on a row must pick it and close the popover")
		waitUntil("The clicked pick must reach the CLI", timeout: 15) { told()?.count == 3 }
		XCTAssertEqual(told(), ["claude-sonnet-5-5", "claude-sonnet-4-6", "opus"], "The click must pick its row, once")
		XCTAssertFalse(popover.exists, "The release must not reopen the popover")
	}
}
