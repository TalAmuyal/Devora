import XCTest

/// The agent's prompt in Neovim (`agent.prompt-editor`), with real AppKit input: typing, sending with `:wq`,
/// Control+Return and Command+Return, discarding with `:q`, `u` bringing a sent or discarded prompt back, and the draft
/// kept across a relaunch. A send is told from a discard by the prompt reaching the transcript.
final class NeovimComposerUITests: XCTestCase {
	@MainActor
	func testSendDiscardUndoAndDraftRestore() throws {
		continueAfterFailure = false
		let nvimDir = try XCTUnwrap(
			ProcessInfo.processInfo.environment["SAPPHIRE_NVIM_DIR"], "scripts/test-ui.sh names the pinned nvim's directory")
		let (app, editor, _) = try launchWithANewAgent(
			self, scratchName: "sapphire-neovim-uitest", environment: ["PATH": "\(nvimDir):/usr/bin:/bin:/usr/sbin:/sbin"],
			configEntries: #""agent":{"prompt-editor":"neovim"},"#)
		XCTAssertFalse(
			app.staticTexts["agent-prompt-neovim-failure"].exists, "Neovim must start: \(app.debugDescription)")
		editor.click()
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
}
