import XCTest

/// The agent's prompt in Neovim (`agent.prompt-editor`), with real AppKit input: typing, sending with `:wq` and
/// Control+Return, discarding with `:q`, `u` bringing a sent or discarded prompt back, and the draft kept across a
/// relaunch.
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
		editor.typeText("ihello")
		editor.typeKey(.escape, modifierFlags: [])
		waitUntil("Typing in Neovim reaches the draft", timeout: 10) { editor.value as? String == "hello" }

		let send = app.buttons["Send"]
		waitUntil("The agent must be ready to send. \(app.debugDescription)", timeout: 15) { send.isEnabled }
		editor.typeText(":wq\r")
		waitUntil("`:wq` sends the prompt, which empties it", timeout: 10) { editor.value as? String == "" }
		editor.typeText("u")
		waitUntil("`u` brings the sent prompt back", timeout: 10) { editor.value as? String == "hello" }

		editor.typeText(":q\r")
		waitUntil("`:q` discards the draft", timeout: 10) { editor.value as? String == "" }
		XCTAssertTrue(
			app.staticTexts["Draft discarded. Press u to bring it back."].waitToExist(timeout: 10),
			"Discarding says how to bring the draft back")
		editor.typeText("u")
		waitUntil("`u` brings the discarded draft back", timeout: 10) { editor.value as? String == "hello" }

		waitUntil("The first turn must finish before the next send. \(app.debugDescription)", timeout: 15) { send.isEnabled }
		editor.typeText("A again")
		editor.typeKey(.return, modifierFlags: .control)
		waitUntil("Control+Return sends from insert mode", timeout: 10) { editor.value as? String == "" }

		editor.typeKey(.escape, modifierFlags: [])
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
