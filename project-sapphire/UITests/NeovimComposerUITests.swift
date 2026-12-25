import XCTest

/// The agent's prompt in Neovim (`agent.prompt-editor`), with real AppKit input: typing, sending with `:wq`,
/// Control+Return and Command+Return, discarding with `:q`, `u` bringing a sent or discarded prompt back, and the draft
/// kept across a relaunch. A send is told from a discard by the prompt reaching the transcript.
final class NeovimComposerUITests: XCTestCase {
	/// Launches an agent whose prompt is in Neovim, and clicks into it.
	@MainActor
	private func launchWithNeovim() throws -> (XCUIApplication, XCUIElement) {
		continueAfterFailure = false
		let nvimDir = try XCTUnwrap(
			ProcessInfo.processInfo.environment["SAPPHIRE_NVIM_DIR"], "scripts/test-ui.sh names the pinned nvim's directory")
		let (app, editor, _) = try launchWithANewAgent(
			self, scratchName: "sapphire-neovim-uitest", environment: ["PATH": "\(nvimDir):/usr/bin:/bin:/usr/sbin:/sbin"],
			configEntries: #""agent":{"prompt-editor":"neovim"},"#)
		XCTAssertFalse(
			app.staticTexts["agent-prompt-neovim-failure"].exists, "Neovim must start: \(app.debugDescription)")
		editor.click()
		return (app, editor)
	}

	@MainActor
	func testSendDiscardUndoAndDraftRestore() throws {
		let (app, editor) = try launchWithNeovim()
		editor.typeText("ialpha")
		editor.typeKey(.escape, modifierFlags: [])
		waitUntil("Typing in Neovim reaches the draft", timeout: 10) { editor.value as? String == "alpha" }

		let send = app.buttons["Send"]
		/// Waits for the agent to take the prompt (Send is enabled once it can, with a draft), then for `keys` to send
		/// `prompt` into the transcript and empty the editor.
		func sends(_ prompt: String, _ how: String, keys: () -> Void) {
			waitUntil("The agent must be ready to send. \(app.debugDescription)", timeout: 15) { send.isEnabled }
			keys()
			XCTAssertTrue(app.staticTexts[prompt].firstMatch.waitToExist(timeout: 15), "\(how) sends the prompt into the chat")
			waitUntil("Sending empties the editor", timeout: 10) { editor.value as? String == "" }
		}
		sends("alpha", "`:wq`") { editor.typeText(":wq\r") }
		editor.typeText("u")
		waitUntil("`u` brings the sent prompt back", timeout: 10) { editor.value as? String == "alpha" }

		editor.typeText(":q\r")
		waitUntil("`:q` discards the draft", timeout: 10) { editor.value as? String == "" }
		XCTAssertTrue(
			app.staticTexts["Draft discarded. Press u to bring it back."].waitToExist(timeout: 10),
			"Discarding says how to bring the draft back")
		editor.typeText("u")
		waitUntil("`u` brings the discarded draft back", timeout: 10) { editor.value as? String == "alpha" }

		sends("alpha beta", "Control+Return in insert mode") {
			editor.typeText("A beta")
			editor.typeKey(.return, modifierFlags: .control)
		}
		editor.typeKey(.escape, modifierFlags: [])
		editor.typeText("igamma")
		editor.typeKey(.escape, modifierFlags: [])
		sends("gamma", "Command+Return in normal mode") { editor.typeKey(.return, modifierFlags: .command) }

		editor.typeText("ikeep this unsent")
		editor.typeKey(.escape, modifierFlags: [])
		waitUntil("The draft follows the editor", timeout: 10) { editor.value as? String == "keep this unsent" }
		app.typeKey("q", modifierFlags: .command)
		XCTAssertTrue(app.wait(for: .notRunning, timeout: 10), "Quit must flush the draft and stop the agent")
		app.launch()
		XCTAssertTrue(editor.waitToExist(timeout: 15), "Relaunch must restore the agent tab")
		waitUntil("Neovim starts again with the draft", timeout: 15) { editor.value as? String == "keep this unsent" }
	}

	/// Neovim's command line, messages and listings, drawn natively: the messages in a window over the app's, shown
	/// only while the editor is in front of the user with the focus.
	@MainActor
	func testCommandLineNoticesAndOutput() throws {
		let (app, editor) = try launchWithNeovim()
		func element(_ identifier: String) -> XCUIElement { app.descendants(matching: .any)[identifier].firstMatch }
		let cmdline = element("agent-prompt-cmdline")
		let output = element("agent-prompt-output")

		editor.typeText(":echo 'shown'")
		XCTAssertTrue(cmdline.waitToExist(timeout: 10), "`:` opens the command line bar")
		waitUntil("The bar shows what is typed, not \(cmdline.label)", timeout: 10) { cmdline.label == ":echo 'shown'" }
		editor.typeText("\r")
		XCTAssertTrue(cmdline.waitToDisappear(timeout: 10), "Return runs the command and closes the bar")
		let notice = app.staticTexts["shown"].firstMatch
		XCTAssertTrue(notice.waitToExist(timeout: 10), "The message shows as a notice")
		XCTAssertTrue(notice.waitToDisappear(timeout: 30), "The notice goes away by itself")

		editor.typeText(":ls\r")
		XCTAssertTrue(output.waitToExist(timeout: 10), "A listing shows in the output panel")
		app.typeKey("s", modifierFlags: .control)
		XCTAssertTrue(element("hub-header").waitToExist(timeout: 10), "Control+S opens the Workspace Hub")
		XCTAssertTrue(output.waitToDisappear(timeout: 10), "The hub covering the composer hides the output panel")
		app.typeKey(.escape, modifierFlags: [])
		XCTAssertTrue(element("hub-header").waitToDisappear(timeout: 10), "Escape closes the hub")
		editor.click()
		XCTAssertTrue(output.waitToExist(timeout: 10), "Back in the editor, the panel is still waiting for its key")
		// Finder, to make the app inactive: it is always running and needs no window. The app is activated again below,
		// before the test goes on.
		XCUIApplication(bundleIdentifier: "com.apple.finder").activate()
		XCTAssertTrue(output.waitToDisappear(timeout: 10), "Another app in front hides the output panel")
		app.activate()
		XCTAssertTrue(output.waitToExist(timeout: 10), "Back in the app, the panel shows again")
		editor.typeText("\r")
		XCTAssertTrue(output.waitToDisappear(timeout: 10), "Return closes the output panel")

		editor.typeText(":ls\r")
		XCTAssertTrue(output.waitToExist(timeout: 10), ":ls shows the output panel again")
		app.buttons["user-inbox-button"].firstMatch.click()
		XCTAssertTrue(output.waitToDisappear(timeout: 10), "Another tab hides the output panel")
		app.typeKey(.leftArrow, modifierFlags: .control)
		XCTAssertTrue(editor.waitToExist(timeout: 10), "Control+Left goes back to the agent's tab")
		editor.click()
		XCTAssertTrue(output.waitToExist(timeout: 10), "Back in the agent's tab, the panel shows again")
		app.typeKey("m", modifierFlags: .command)
		XCTAssertTrue(output.waitToDisappear(timeout: 10), "Minimising the window hides the output panel")
	}

	/// Escape in the inbox's editors: Neovim's while it leaves Insert mode, then the inbox's, which closes the conversation
	/// from the reply bar and cancels a new message from its body (asking first, as Cancel does).
	@MainActor
	func testEscapeInNormalModeIsTheInboxs() throws {
		let (app, editor) = try launchWithNeovim()
		// The fake CLI calls Devora's `message_user` tool with a question (`fake_cli.py`'s `SHORTHANDS`).
		editor.typeText("iask-user")
		editor.typeKey(.escape, modifierFlags: [])
		waitUntil("The agent must be ready for its first turn", timeout: 15) { app.buttons["Send"].isEnabled }
		editor.typeKey(.return, modifierFlags: .command)

		let button = app.buttons["user-inbox-button"].firstMatch
		waitUntil("The inbox button must count the question", timeout: 15) { button.exists && button.label == "Inbox, 1 unread" }
		button.click()
		let row = app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH 'user-inbox-row-'")).firstMatch
		XCTAssertTrue(row.waitToExist(timeout: 10), "The inbox must list the question")
		row.click()
		let reply = app.descendants(matching: .any)["user-inbox-reply"].firstMatch
		XCTAssertTrue(reply.waitToExist(timeout: 10), "Opening the conversation must show the reply bar")
		XCTAssertFalse(
			app.staticTexts["user-inbox-reply-neovim-failure"].exists, "Neovim must start: \(app.debugDescription)")
		reply.click()
		app.typeText("ihi")
		app.typeKey(.escape, modifierFlags: [])
		// `x` in Normal mode: the conversation is still open, its editor still has the keys, and Insert mode was left.
		app.typeText("x")
		waitUntil("Escape from Insert mode only leaves it", timeout: 10) { reply.value as? String == "h" }
		app.typeKey(.escape, modifierFlags: [])
		XCTAssertTrue(reply.waitToDisappear(timeout: 10), "Escape in Normal mode closes the conversation")

		let newMessage = app.buttons["user-inbox-new-message"].firstMatch
		XCTAssertTrue(newMessage.waitToExist(timeout: 10), "The empty pane must offer New Message…")
		newMessage.click()
		let body = app.descendants(matching: .any)["user-inbox-new-message-body"].firstMatch
		XCTAssertTrue(body.waitToExist(timeout: 10), "The new message must have its editor. \(app.debugDescription)")
		body.click()
		app.typeText("ihi")
		app.typeKey(.escape, modifierFlags: [])
		waitUntil("Typing reaches the message", timeout: 10) { body.value as? String == "hi" }
		app.typeKey(.escape, modifierFlags: [])
		// The alert's, not the Touch Bar's copy of its default button.
		let keep = app.sheets.buttons["Keep as Draft"].firstMatch
		XCTAssertTrue(keep.waitToExist(timeout: 10), "Escape in Normal mode cancels the new message, which asks first")
		keep.click()
		XCTAssertTrue(newMessage.waitToExist(timeout: 10), "Keeping the draft closes the new message")
	}

	/// Control+h/j/k/l at the editor's edge: in the agent's chat nothing is on the other side, so the key is spent and the
	/// focus stays; in a new message, Control+k goes up to Subject and Control+j comes back down.
	@MainActor
	func testControlHJKLLeaveTheEditorOnlyWhereSomethingIsOnThatSide() throws {
		let (app, editor) = try launchWithNeovim()
		editor.typeText("ialpha")
		editor.typeKey(.escape, modifierFlags: [])
		editor.typeKey("l", modifierFlags: .control)
		editor.typeText("x")
		waitUntil("After Control+l at the edge, the editor still has the keys", timeout: 10) { editor.value as? String == "alph" }

		app.buttons["user-inbox-button"].firstMatch.click()
		let newMessage = app.buttons["user-inbox-new-message"].firstMatch
		XCTAssertTrue(newMessage.waitToExist(timeout: 10), "The empty pane must offer New Message…")
		newMessage.click()
		let subject = app.textFields["user-inbox-new-message-subject"].firstMatch
		let body = app.descendants(matching: .any)["user-inbox-new-message-body"].firstMatch
		XCTAssertTrue(body.waitToExist(timeout: 10), "The new message must have its editor. \(app.debugDescription)")
		XCTAssertFalse(
			app.staticTexts["user-inbox-new-message-body-neovim-failure"].exists, "Neovim must start: \(app.debugDescription)")
		body.click()
		app.typeText("ihi")
		app.typeKey(.escape, modifierFlags: [])
		waitUntil("Typing reaches the message", timeout: 10) { body.value as? String == "hi" }

		app.typeKey("k", modifierFlags: .control)
		waitUntil("Control+k at the editor's top moves to Subject", timeout: 10) { subject.matches("hasKeyboardFocus == true") }
		app.typeText("Notes")
		waitUntil("Subject takes the typing", timeout: 10) { subject.value as? String == "Notes" }

		app.typeKey("j", modifierFlags: .control)
		app.typeText("A!")
		app.typeKey(.escape, modifierFlags: [])
		waitUntil("Control+j in Subject moves back into the editor", timeout: 10) {
			body.value as? String == "hi!" && subject.value as? String == "Notes"
		}
	}
}
