import Foundation
@testable import NeovimKit
import Testing
import TestSupport

/// Escape against a real Neovim: the host's (`onEscape`) only when Vim has nothing left to cancel, judged by Neovim in
/// the order the keys were typed, not by the mode the host last heard of.
@MainActor
@Suite(.enabled(if: realNeovimAvailable, "no nvim on PATH"), .timeLimit(.minutes(1)))
struct NeovimEscapeTests {
	let home = temporaryHome()

	@MainActor final class Escapes {
		var count = 0
	}

	func startedEditor() async throws -> (NeovimPromptEditor, Escapes) {
		let editor = NeovimPromptEditor(
			spec: try testSpec(home: home), text: "hello", draftKey: nil, noticeLifetime: .untilCleared)
		let escapes = Escapes()
		editor.onEscape = { escapes.count += 1 }
		editor.onFailure = { Issue.record("the editor failed: \($0)") }
		editor.resize(cols: 60, rows: 12)
		try await eventually { editor.isReady }
		return (editor, escapes)
	}

	/// Notifications arrive in order: an Escape that the keys before this passed on has arrived once the prompt ends with
	/// `marker`; its own Escape only leaves Insert mode. Not `<C-c>`: through `nvim_input` it is an interrupt, which drops
	/// the keys still queued before it.
	func settle(_ editor: NeovimPromptEditor, _ marker: String) async throws {
		editor.input("GA\(marker)<Esc>")
		try await eventually { editor.text.hasSuffix(marker) }
	}

	@Test func escapeIsTheHostsOnlyWithNothingLeftToCancel() async throws {
		let (editor, escapes) = try await startedEditor()
		// Typed in one go, faster than any mode report: Neovim still takes the first Escape as leaving Insert mode.
		editor.input("A!<Esc>")
		try await settle(editor, "1")
		#expect(escapes.count == 0, "Escape from Insert mode only leaves it")

		editor.input("v<Esc>3<Esc>d<Esc>g<Esc>")
		try await settle(editor, "2")
		#expect(escapes.count == 0, "Escape leaving Visual mode, or dropping a count or a pending command, is Vim's")
		#expect(editor.text == "hello!12", "the pending `d` was cancelled, not applied")

		// Another buffer's window (`:help`, say) keeps Escape: only the prompt's is the host's.
		editor.input(":new<CR><Esc>:quit!<CR>")
		try await settle(editor, "3")
		#expect(escapes.count == 0, "Escape outside the prompt's buffer is Vim's")

		editor.input("<Esc>")
		try await eventually { escapes.count == 1 }
		editor.input("A?<Esc><Esc>")
		try await eventually { escapes.count == 2 }
		#expect(editor.text == "hello!123?")
		await editor.shutdown()
	}
}
