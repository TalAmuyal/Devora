import Foundation
@testable import NeovimKit
import Testing
import TestSupport

/// What a real Neovim shows through the native command line, popup menu and messages.
@MainActor
@Suite(.enabled(if: realNeovimAvailable, "no nvim on PATH"), .timeLimit(.minutes(1)))
struct NeovimMessagesTests {
	let home = temporaryHome()

	func startedEditor() async throws -> NeovimPromptEditor {
		let editor = NeovimPromptEditor(spec: try testSpec(home: home), text: "one\ntwo\nthree", draftKey: nil, noticeLifetime: .untilCleared)
		editor.onFailure = { Issue.record("the editor failed: \($0)") }
		editor.resize(cols: 40, rows: 10)
		try await eventually { editor.isReady }
		return editor
	}

	@Test func anErrorIsAnErrorNotice() async throws {
		let editor = try await startedEditor()
		editor.input(":echoerr 'bad'<CR>")
		try await eventually { editor.model.messages.notices.contains { $0.text == "bad" && $0.severity == .error } }
		await editor.shutdown()
	}

	@Test func aListingGoesToTheOutputPanelWhichReturnClosesWithoutMovingTheCursor() async throws {
		let editor = try await startedEditor()
		editor.input(":ls<CR>")
		try await eventually { editor.model.messages.output?.entries.first?.text.contains("Devora prompt") == true }
		editor.input("<CR>")
		#expect(editor.model.messages.output == nil)
		// Had the `<CR>` reached Neovim, it would have moved the cursor down a line first.
		editor.input("jAx<Esc>")
		try await eventually { editor.text == "one\ntwox\nthree" }
		await editor.shutdown()
	}

	@Test func anotherKeyClosesTheOutputPanelAndGoesOnAsACommand() async throws {
		let editor = try await startedEditor()
		editor.input(":ls<CR>")
		try await eventually { editor.model.messages.output != nil }
		editor.input("j")
		#expect(editor.model.messages.output == nil)
		editor.input("Ax<Esc>")
		try await eventually { editor.text == "one\ntwox\nthree" }
		await editor.shutdown()
	}

	@Test func theMessageHistoryGoesToTheOutputPanel() async throws {
		let editor = try await startedEditor()
		editor.input(":echomsg 'remembered'<CR>:messages<CR>")
		try await eventually { editor.model.messages.output?.entries.contains { $0.text == "remembered" } == true }
		await editor.shutdown()
	}

	@Test func commandLineCompletionIsAPopupAnchoredToTheCommandLine() async throws {
		let editor = try await startedEditor()
		editor.input(":set wrap<Tab>")
		try await eventually { editor.model.popup?.items.contains { $0.word == "wrapscan" } == true }
		#expect(editor.model.popup?.grid == -1)
		#expect(editor.model.popup?.col == 4, "under the start of the completed word")
		#expect(editor.model.cmdline?.firstc == ":")
		editor.input("<Esc>")
		try await eventually { editor.model.popup == nil && editor.model.cmdline == nil }
		await editor.shutdown()
	}

	@Test func aConfirmPromptKeepsItsQuestionUntilItIsAnswered() async throws {
		let editor = try await startedEditor()
		editor.input(":call confirm('Sure?', \"&Yes\\n&No\")<CR>")
		try await eventually { editor.model.cmdline?.prompt.contains("(N)o") == true }
		#expect(editor.model.messages.notices.map(\.text) == ["Sure?"])
		editor.input("y")
		try await eventually { editor.model.cmdline == nil }
		#expect(editor.model.messages.notices.isEmpty)
		await editor.shutdown()
	}
}
