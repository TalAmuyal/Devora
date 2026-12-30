import Foundation
@testable import NeovimKit
import Testing
import TestSupport

/// The prompt's `/` and `@` completion against a real Neovim: where each triggers, what the menu shows, and that a slow
/// or late answer never holds up or surprises the typing.
@MainActor
@Suite(.enabled(if: realNeovimAvailable, "no nvim on PATH"), .timeLimit(.minutes(1)))
struct NeovimCompletionTests {
	let home = temporaryHome()

	/// What the source was asked, in order.
	final class Asked {
		var requests: [PromptCompletionRequest] = []
	}

	static let commands = [
		PromptCompletion(word: "deploy", description: "Ships it (project)", hint: "<env>"),
		PromptCompletion(word: "review", description: "Reviews it (user)", hint: ""),
	]
	static let paths = ["docs/", "docs/guide.md", "notes.txt"]

	func startedEditor(text: String = "", source: PromptCompletionSource? = nil) async throws -> (NeovimPromptEditor, Asked) {
		let asked = Asked()
		let editor = NeovimPromptEditor(spec: try testSpec(home: home), text: text, draftKey: nil, noticeLifetime: .untilCleared)
		editor.onFailure = { Issue.record("the editor failed: \($0)") }
		editor.completionSource = source ?? { request in
			asked.requests.append(request)
			switch request.kind {
			case .command:
				return Self.commands.filter { $0.word.hasPrefix(request.typed) }
			case .path:
				return Self.paths.filter { $0.hasPrefix(request.typed) && $0 != request.typed }
					.map { PromptCompletion(word: $0, description: "", hint: "") }
			}
		}
		editor.resize(cols: 60, rows: 12)
		try await eventually { editor.isReady }
		return (editor, asked)
	}

	func menu(_ editor: NeovimPromptEditor) -> [String]? { editor.model.popup?.items.map(\.word) }

	@Test func aSlashAtThePromptsStartListsTheCommandsWithWhatEachDoes() async throws {
		let (editor, asked) = try await startedEditor()
		editor.input("i/")
		try await eventually { menu(editor) == ["deploy <env>", "review"] }
		#expect(editor.model.popup?.items.map(\.menu) == ["Ships it (project)", "Reviews it (user)"])
		editor.input("d")
		try await eventually { menu(editor) == ["deploy <env>"] }
		editor.input("<C-n><C-y> prod")
		try await eventually { editor.text == "/deploy prod" }
		#expect(asked.requests.first == PromptCompletionRequest(kind: .command, typed: ""))
		await editor.shutdown()
	}

	@Test func aSlashAnywhereElseAsksNothing() async throws {
		let (editor, asked) = try await startedEditor(text: "first line")
		editor.input("A /x<Esc>o/y")
		try await eventually { editor.text == "first line /x\n/y" }
		#expect(asked.requests.isEmpty, "only the prompt's very start runs a command")
		#expect(editor.model.popup == nil)
		await editor.shutdown()
	}

	@Test func anAtAtAWordsStartListsPathsAndAPickedDirectoryGoesOnIntoIt() async throws {
		let (editor, asked) = try await startedEditor()
		editor.input("iread @")
		try await eventually { menu(editor) == Self.paths }
		editor.input("d<C-n><C-y>")
		try await eventually { editor.text == "read @docs/" }
		try await eventually { menu(editor) == ["docs/guide.md"] }
		#expect(asked.requests.last == PromptCompletionRequest(kind: .path, typed: "docs/"))
		editor.input("<C-n><C-y>")
		try await eventually { editor.text == "read @docs/guide.md" }
		editor.input(" mail@x")
		try await eventually { editor.text == "read @docs/guide.md mail@x" }
		#expect(!asked.requests.contains { $0.typed == "x" }, "an @ inside a word isn't a path")
		await editor.shutdown()
	}

	/// Claude Code reads `@"my notes.txt"` as one path, where `@my notes.txt` would be `@my`.
	@Test func aPathWithASpaceIsWrittenQuotedAndCompletesOnInsideTheQuotes() async throws {
		let paths = ["my dir/", "my dir/a b.txt", "my notes.txt"]
		let (editor, _) = try await startedEditor(source: { request in
			guard request.kind == .path else { return [] }
			return paths.filter { $0.hasPrefix(request.typed) && $0 != request.typed }
				.map { PromptCompletion(word: $0, description: "", hint: "") }
		})
		editor.input("i@my")
		try await eventually { menu(editor) == paths }
		editor.input("<C-n><C-n><C-n><C-y>")
		try await eventually { editor.text == "@\"my notes.txt\"" }
		// The next menu lists the same paths, so the wait for it would pass on this one if its closing hadn't reached
		// the model yet (the text comes ahead of the redraw), and Control+N would go to Vim's own completion instead.
		try await eventually { editor.model.popup == nil }
		editor.input(" @my")
		try await eventually { menu(editor) == paths }
		editor.input("<C-n><C-y>")
		try await eventually { editor.text == "@\"my notes.txt\" @\"my dir/" }
		try await eventually { menu(editor) == ["my dir/a b.txt"] }
		editor.input("<C-n><C-y>")
		try await eventually { editor.text == "@\"my notes.txt\" @\"my dir/a b.txt\"" }
		await editor.shutdown()
	}

	@Test func aSlowSourceHoldsUpNoKeyAndItsLateAnswerOpensNoMenu() async throws {
		var release: CheckedContinuation<Void, Never>?
		let (editor, _) = try await startedEditor(source: { request in
			await withCheckedContinuation { release = $0 }
			return [PromptCompletion(word: "deploy", description: "", hint: "")]
		})
		editor.input("i/")
		try await eventually { release != nil }
		// The answer is still to come: Neovim takes the keys meanwhile.
		editor.input("<Esc>")
		try await eventually {
			(try? await editor.session?.request("nvim_get_mode", []))?.map?.first { $0.key.string == "mode" }?.value.string == "n"
		}
		release?.resume()
		editor.input("A typed")
		try await eventually { editor.text == "/ typed" }
		#expect(editor.model.popup == nil, "the late answer is dropped")
		await editor.shutdown()
	}

	/// Each key asks again, so an answer can arrive after Control+N picked an item of the menu an earlier answer opened:
	/// it must leave the pick alone, since showing it would rebuild the menu with nothing picked, and Control+Y would then
	/// accept nothing. The keys go one at a time, each waited for, as a batch of keys would ask only once.
	@Test func anAnswerThatComesAfterAPickLeavesThePick() async throws {
		let mine = ["mydir/", "mynotes.txt"]
		// A key can ask more than once (only the latest is shown), so every answer to "my" is held until after the pick.
		var held: [CheckedContinuation<Void, Never>] = []
		var released = false
		var answeredLate = 0
		let (editor, _) = try await startedEditor(source: { request in
			guard request.kind == .path else { return [] }
			if request.typed == "my", !released {
				await withCheckedContinuation { held.append($0) }
				answeredLate += 1
			}
			// "m" answers other than "", so that the wait for its menu can't be met by the first one.
			return (mine + ["notes.txt"]).filter { $0.hasPrefix(request.typed) }
				.map { PromptCompletion(word: $0, description: "", hint: "") }
		})
		editor.input("i@")
		try await eventually { menu(editor) == mine + ["notes.txt"] }
		editor.input("m")
		try await eventually { menu(editor) == mine }
		editor.input("y")
		try await eventually { !held.isEmpty }
		editor.input("<C-n>")
		try await eventually { editor.model.popup?.selected == 0 }
		let late = held.count
		released = true
		held.forEach { $0.resume() }
		try await eventually { answeredLate == late }
		// Each answer went out as the source returned, ahead of this request on the same channel.
		let selected = try await editor.session?.request(
			"nvim_exec_lua", ["return vim.fn.complete_info({ 'selected' }).selected", []])
		#expect(selected?.int == 0, "the late answer must leave the picked item picked")
		await editor.shutdown()
	}

	@Test func anotherSourceClosesTheMenu() async throws {
		let (editor, _) = try await startedEditor()
		editor.input("i/")
		try await eventually { menu(editor) != nil }
		editor.completionSource = { _ in [] }
		try await eventually { editor.model.popup == nil }
		await editor.shutdown()
	}

	@Test func anAnswerThatFailsIsLoggedAndSpendsNoKey() async throws {
		var logged: [String] = []
		var release: CheckedContinuation<Void, Never>?
		let (editor, _) = try await startedEditor(source: { _ in
			await withCheckedContinuation { release = $0 }
			return []
		})
		editor.onWarning = { logged.append($0) }
		editor.input("i/")
		try await eventually { release != nil }
		// An answer the host can't read, for the latest request (the first, numbered 1).
		editor.session?.notify("nvim_exec_lua", ["DevoraHost.complete_answer(...)", [1, "not a list"]])
		try await eventually { logged.contains { $0.contains("couldn't show the prompt's completions") } }
		#expect(editor.model.messages.output == nil, "no error is shown")
		editor.input("x<Esc>")
		try await eventually { editor.text == "/x" }
		release?.resume()
		await editor.shutdown()
	}
}
