import Foundation
@testable import NeovimKit
import Testing
import TestSupport

/// Control+h/j/k/l against a real Neovim: between Neovim's windows first, then out of the editor at its edge, in
/// Normal and Visual mode only, whatever the config maps them to.
@MainActor
@Suite(.enabled(if: realNeovimAvailable, "no nvim on PATH"), .timeLimit(.minutes(1)))
struct NeovimFocusMovementTests {
	let home = temporaryHome()

	@MainActor final class Edges {
		var directions: [NeovimDirection] = []
	}

	func startedEditor(
		text: String = "hello", extraArguments: [String] = [], completionSource: PromptCompletionSource? = nil
	) async throws -> (NeovimPromptEditor, Edges) {
		let editor = NeovimPromptEditor(
			spec: try testSpec(home: home, extraArguments: extraArguments), text: text, draftKey: nil, noticeLifetime: .untilCleared)
		let edges = Edges()
		editor.onEdge = { edges.directions.append($0) }
		editor.onFailure = { Issue.record("the editor failed: \($0)") }
		// Before Neovim starts: a source set later cancels the completions asked for meanwhile.
		editor.completionSource = completionSource
		editor.resize(cols: 60, rows: 12)
		try await eventually { editor.isReady }
		return (editor, edges)
	}

	func currentWindow(_ editor: NeovimPromptEditor) async -> Int? {
		try? await editor.session?.request("nvim_exec_lua", ["return vim.fn.winnr()", []]).int
	}

	/// Notifications arrive in order: an edge that the keys before this sent has arrived once the prompt shows the marker.
	func settle(_ editor: NeovimPromptEditor) async throws {
		editor.input("<Esc>GA<lt>end><Esc>")
		try await eventually { editor.text.hasSuffix("<end>") }
	}

	@Test func theKeysMoveBetweenWindowsAndLeaveOnlyAtTheEdge() async throws {
		let (editor, edges) = try await startedEditor()
		// `splitbelow`: the new window is the lower one, and has the focus.
		editor.input(":split<CR>")
		try await eventually { await currentWindow(editor) == 2 }
		editor.input("<C-k>")
		try await eventually { await currentWindow(editor) == 1 }
		editor.input("<C-j>")
		try await eventually { await currentWindow(editor) == 2 }
		try await settle(editor)
		#expect(edges.directions.isEmpty, "a move between windows stays in the editor")

		editor.input("<C-j>")
		try await eventually { edges.directions == [.down] }
		// A count moves as far as there are windows, as in Vim; the next key then leaves.
		editor.input("2<C-k>")
		try await eventually { await currentWindow(editor) == 1 }
		editor.input("<C-k>")
		try await eventually { edges.directions == [.down, .up] }
		editor.input("<C-h>v<C-l>")
		try await eventually { edges.directions == [.down, .up, .left, .right] }
		await editor.shutdown()
	}

	@Test func insertModeKeepsVimsOwnKeys() async throws {
		let (editor, edges) = try await startedEditor()
		editor.input("A<C-h><C-j>y")
		try await eventually { editor.text == "hell\ny" }
		#expect(edges.directions.isEmpty)
		await editor.shutdown()
	}

	@Test func theKeysDoNothingWithTheCompletionMenuOpen() async throws {
		let (editor, edges) = try await startedEditor(
			text: "", completionSource: { _ in [PromptCompletion(word: "deploy", description: "", hint: "")] })
		editor.input("i/")
		try await eventually { editor.model.popup?.items.map(\.word) == ["deploy"] }
		editor.input("<C-l>")
		try await settle(editor)
		#expect(edges.directions.isEmpty)
		await editor.shutdown()
	}

	@Test func theKeysDoNothingInAFloatingWindow() async throws {
		let (editor, edges) = try await startedEditor()
		_ = try await editor.session?.request("nvim_exec_lua", [
			"vim.api.nvim_open_win(vim.api.nvim_create_buf(false, true), true, { relative = 'editor', row = 1, col = 1, width = 10, height = 2 })",
			[],
		])
		// Had a key left the floating window, `<C-w>p` would go back into it, and the marker would miss the prompt.
		editor.input("<C-h><C-j><C-k><C-l><C-w>p")
		try await settle(editor)
		#expect(edges.directions.isEmpty)
		await editor.shutdown()
	}

	@Test func theConfigsOwnMappingLosesToDevoras() async throws {
		// After the host plugin's own VimEnter autocommand, as a config's would be.
		let (editor, edges) = try await startedEditor(extraArguments: [
			"--cmd", "autocmd VimEnter * nnoremap <C-h> :let g:config_mapping = 1<CR>",
		])
		editor.input("<C-h>")
		try await eventually { edges.directions == [.left] }
		let configMapping = try await editor.session?.request("nvim_exec_lua", ["return vim.g.config_mapping", []])
		#expect(configMapping == .nil)
		await editor.shutdown()
	}

	@Test func theFocusComingInLandsInTheWindowOnThatSide() async throws {
		let (editor, _) = try await startedEditor()
		editor.input(":split<CR>:split<CR>:wincmd b<CR>")
		try await eventually { await currentWindow(editor) == 3 }
		editor.enter(from: .up)
		try await eventually { await currentWindow(editor) == 1 }
		await editor.shutdown()
	}
}
