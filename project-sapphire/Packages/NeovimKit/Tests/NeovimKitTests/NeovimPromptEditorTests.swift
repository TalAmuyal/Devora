import AppKit
import Foundation
@testable import NeovimKit
import Testing
import TestSupport

/// The prompt editor's commands, as decided for it: `:wq`, `ZZ`, Control+Return and Command+Return send; `:q`
/// discards, and `u` brings the draft back; `:w` does nothing; a quit command that would close one of several windows
/// closes just that window.
@MainActor
@Suite(.enabled(if: realNeovimAvailable, "no nvim on PATH"), .timeLimit(.minutes(1)))
struct NeovimPromptEditorTests {
	let home = temporaryHome()

	func startedEditor(text: String = "hello\nworld") async throws -> (NeovimPromptEditor, Sent) {
		let editor = NeovimPromptEditor(spec: try testSpec(home: home), text: text, draftKey: nil, noticeLifetime: .untilCleared)
		let sent = Sent()
		editor.onSend = { sent.texts.append($0) }
		editor.onFailure = { Issue.record("the editor failed: \($0)") }
		editor.resize(cols: 40, rows: 10)
		try await eventually { editor.isReady }
		return (editor, sent)
	}

	@MainActor final class Sent {
		var texts: [String] = []
	}

	@Test(arguments: [":wq<CR>", ":x<CR>", ":xit<CR>", "ZZ", ":wqa<CR>", "i<C-CR>", "<D-CR>", ":<C-CR>"])
	func sends(keys: String) async throws {
		let (editor, sent) = try await startedEditor()
		editor.input(keys)
		try await eventually { sent.texts == ["hello\nworld"] }
		#expect(editor.text == "hello\nworld", "a prompt is emptied only once the host has sent it")
		await editor.shutdown()
	}

	@Test func whatIsTypedJustBeforeASendChordIsSent() async throws {
		let (editor, sent) = try await startedEditor(text: "")
		editor.input("Gotyped<C-CR>")
		try await eventually { sent.texts == ["\ntyped"] }
		await editor.shutdown()
	}

	@Test(arguments: [":q<CR>", ":q!<CR>", "ZQ", ":qa<CR>", ":quitall!<CR>"])
	func discardsAndUndoBringsTheDraftBack(keys: String) async throws {
		let (editor, sent) = try await startedEditor()
		var changes: [String] = []
		editor.onTextChange = { changes.append($0) }
		editor.input(keys)
		try await eventually { editor.text == "" }
		#expect(changes == [""])
		// Waited for on its own: a message comes with Neovim's next redraw, after the lines event of the same change.
		try await eventually { editor.model.messages.notices.contains { $0.text == "Draft discarded. Press u to bring it back." } }
		editor.input("u")
		try await eventually { editor.text == "hello\nworld" }
		#expect(sent.texts.isEmpty)
		await editor.shutdown()
	}

	@Test func writingDoesNothing() async throws {
		let (editor, sent) = try await startedEditor()
		editor.input(":w<CR>:up<CR>:w!<CR>GAx<Esc>")
		try await eventually { editor.text == "hello\nworldx" }
		#expect(sent.texts.isEmpty)
		await editor.shutdown()
	}

	@Test func aQuitCommandWithSeveralWindowsClosesOnlyItsWindow() async throws {
		let (editor, sent) = try await startedEditor()
		let pid = editor.pid
		editor.input(":split<CR>:q<CR>:vsplit<CR>:wq<CR>:split<CR>ZZ<C-w>sZQGAx<Esc>")
		try await eventually { editor.text == "hello\nworldx" }
		#expect(sent.texts.isEmpty)
		#expect(editor.pid == pid)
		// The last window left: now `:q` discards.
		editor.input(":q<CR>")
		try await eventually { editor.text == "" }
		await editor.shutdown()
	}

	@Test func aSentPromptEmptiedByTheHostComesBackWithUndo() async throws {
		let (editor, sent) = try await startedEditor()
		editor.input(":wq<CR>")
		try await eventually { sent.texts.count == 1 }
		editor.setText("")
		try await eventually { editor.text == "" }
		editor.input("Ax<Esc>")
		try await eventually { editor.text == "x" }
		editor.input("uu")
		try await eventually { editor.text == "hello\nworld" }
		await editor.shutdown()
	}

	@Test func theStartingTextIsNotAChangeToUndo() async throws {
		let (editor, _) = try await startedEditor()
		editor.input("uGAx<Esc>")
		try await eventually { editor.text == "hello\nworldx" }
		await editor.shutdown()
	}

	@Test func aNeovimThatEndsStartsAgainWithItsText() async throws {
		let (editor, sent) = try await startedEditor()
		editor.input("GAx<Esc>")
		try await eventually { editor.text == "hello\nworldx" }
		let pid = try #require(editor.pid)
		editor.input(":cq<CR>")
		try await eventually { editor.isReady && editor.pid != pid }
		try await eventually { editor.model.messages.notices.contains { $0.text == "Neovim ended, and started again with your draft." } }
		editor.input("GAy<Esc>")
		try await eventually { editor.text == "hello\nworldxy" }
		#expect(sent.texts.isEmpty)
		await editor.shutdown()
	}

	@Test func aNeovimThatKeepsEndingIsGivenUpWithItsText() async throws {
		let (editor, _) = try await startedEditor()
		var failure: Error?
		editor.onFailure = { failure = $0 }
		editor.input("GAx<Esc>")
		try await eventually { editor.text == "hello\nworldx" }
		for end in 1...3 {
			let pid = try #require(editor.pid)
			editor.input(":cq<CR>")
			if end < 3 { try await eventually { editor.isReady && editor.pid != pid } }
		}
		try await eventually { failure != nil }
		#expect(editor.pid == nil)
		#expect(editor.text == "hello\nworldx")
	}

	@Test func pastedTextGoesIntoThePrompt() async throws {
		let (editor, _) = try await startedEditor(text: "")
		editor.input("i")
		editor.paste("pasted <text>\nover two lines")
		try await eventually { editor.text == "pasted <text>\nover two lines" }
		await editor.shutdown()
	}

	@Test func aNeovimThatCannotStartIsReported() async throws {
		let editor = NeovimPromptEditor(spec: try testSpec(home: home, hostPlugin: false), text: "draft", draftKey: nil, noticeLifetime: .untilCleared)
		var failure: Error?
		editor.onFailure = { failure = $0 }
		editor.resize(cols: 40, rows: 10)
		try await eventually { failure != nil }
		#expect(editor.pid == nil)
		#expect(editor.text == "draft")
	}
}

/// The grid's Command+V, from a pasteboard of the test's own.
@MainActor
@Suite(.enabled(if: realNeovimAvailable, "no nvim on PATH"), .timeLimit(.minutes(1)))
struct GridViewPasteTests {
	@Test func pasteReadsThePasteboardIntoThePrompt() async throws {
		let editor = NeovimPromptEditor(spec: try testSpec(home: temporaryHome()), text: "", draftKey: nil, noticeLifetime: .untilCleared)
		let grid = GridView(editor: editor, identifier: "editor", background: field)
		let pasteboard = NSPasteboard(name: NSPasteboard.Name("neovim-kit-tests-\(UUID().uuidString)"))
		defer { pasteboard.releaseGlobally() }
		pasteboard.clearContents()
		pasteboard.setString("from the pasteboard", forType: .string)
		grid.pasteboard = pasteboard
		grid.setFrameSize(NSSize(width: 400, height: 200))
		try await eventually { editor.isReady }
		grid.paste(nil)
		try await eventually { editor.text == "from the pasteboard" }
		await editor.shutdown()
	}
}
