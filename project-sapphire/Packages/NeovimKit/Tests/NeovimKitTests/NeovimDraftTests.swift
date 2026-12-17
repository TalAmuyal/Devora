import CryptoKit
import Foundation
@testable import NeovimKit
import Testing
import TestSupport

/// A draft's undo history and cursor survive Neovim's end, kept by Neovim under the draft's key in its state home;
/// each test has a state home of its own, never the app's.
@MainActor
@Suite(.enabled(if: realNeovimAvailable, "no nvim on PATH"), .timeLimit(.minutes(1)), .serialized)
struct NeovimDraftTests {
	let home = temporaryHome()
	var drafts: URL { home.appending(path: "XDG_STATE_HOME/nvim/drafts") }
	/// Several lines, a trailing blank line and non-ASCII text: what a one-byte change on the way back would break.
	static let text = "Première ligne\nzweite Zeile — ✓\n\n"

	func startedEditor(key: String?, text: String) async throws -> NeovimPromptEditor {
		let editor = NeovimPromptEditor(
			spec: try testSpec(home: home), text: text, draftKey: key, noticeLifetime: .untilCleared)
		editor.onFailure = { Issue.record("the editor failed: \($0)") }
		editor.resize(cols: 40, rows: 10)
		try await eventually { editor.isReady }
		return editor
	}

	/// The cursor as Neovim has it: line from 1, column in bytes from 0.
	func cursor(_ editor: NeovimPromptEditor) async -> [Int]? {
		try? await editor.session?.request("nvim_win_get_cursor", [0]).array?.compactMap(\.int)
	}

	func draftFiles() -> [String] {
		((try? FileManager.default.contentsOfDirectory(atPath: drafts.path)) ?? []).sorted()
	}

	/// A draft's files are named by its key's SHA-256.
	func hex(_ key: String) -> String { SHA256.hash(data: Data(key.utf8)).map { String(format: "%02x", $0) }.joined() }

	/// Types a change and moves the cursor, then waits until both are written: the history and the cursor's file.
	func edit(_ editor: NeovimPromptEditor, key: String) async throws {
		editor.input("ggA added<Esc>")
		try await eventually { editor.text.hasPrefix("Première ligne added") }
		editor.input("j0l")
		try await eventually { await cursor(editor) == [2, 1] }
		let cursorFile = drafts.appending(path: "\(hex(key)).cursor")
		try await eventually {
			FileManager.default.fileExists(atPath: drafts.appending(path: "\(hex(key)).undo").path)
				&& (try? String(contentsOf: cursorFile, encoding: .utf8))?.contains("\"line\":2") == true
		}
	}

	@Test func aDraftComesBackFromAKilledNeovimWithItsCursorAndHistory() async throws {
		let first = try await startedEditor(key: "agent:work/echo", text: Self.text)
		try await edit(first, key: "agent:work/echo")
		let edited = first.text
		kill(try #require(first.pid), SIGKILL)
		await first.shutdown()

		// The text as the host kept it, in a new editor.
		let second = try await startedEditor(key: "agent:work/echo", text: edited)
		#expect(await cursor(second) == [2, 1])
		second.input("u")
		try await eventually { second.text == Self.text }
		await second.shutdown()
	}

	@Test func aDraftComesBackFromANeovimKilledWhileTyping() async throws {
		let first = try await startedEditor(key: "agent:work/echo", text: Self.text)
		try await edit(first, key: "agent:work/echo")
		let afterEdit = first.text
		let undo = drafts.appending(path: "\(hex("agent:work/echo")).undo")
		let written = try FileManager.default.attributesOfItem(atPath: undo.path)[.modificationDate] as? Date
		// Still in insert mode when Neovim dies: its history has to be written without leaving the mode.
		first.input("o typing")
		try await eventually { first.text.contains(" typing") }
		try await eventually {
			(try? FileManager.default.attributesOfItem(atPath: undo.path)[.modificationDate] as? Date) != written
		}
		let typed = first.text
		kill(try #require(first.pid), SIGKILL)
		await first.shutdown()

		let second = try await startedEditor(key: "agent:work/echo", text: typed)
		// Past the end in insert mode, on the last character in normal mode, as leaving insert mode puts it.
		#expect(await cursor(second) == [3, 6])
		second.input("u")
		try await eventually { second.text == afterEdit }
		await second.shutdown()
	}

	@Test func aShortPauseInTypingDoesntEndAnUndoStep() async throws {
		let editor = try await startedEditor(key: "agent:work/echo", text: "start")
		editor.input("A one")
		try await eventually { editor.text == "start one" }
		// The cursor's file written in insert mode: the pause outlasted the save's delay, not the typing's quiet.
		let cursorFile = drafts.appending(path: "\(hex("agent:work/echo")).cursor")
		try await eventually { (try? String(contentsOf: cursorFile, encoding: .utf8))?.contains("\"col\":9") == true }
		editor.input(" two<Esc>")
		try await eventually { editor.text == "start one two" }
		editor.input("u")
		try await eventually { editor.text == "start" }
		await editor.shutdown()
	}

	@Test func aKeyHoldingALongProfilePathIsKept() async throws {
		let key = "agent:/Users/someone/Library/Containers/dev.devora.sapphire.uitests.xctrunner/Data/tmp/"
			+ String(repeating: "a-long-profile-directory/", count: 8) + "Work/Echo"
		let first = try await startedEditor(key: key, text: Self.text)
		try await edit(first, key: key)
		let edited = first.text
		await first.shutdown()
		let second = try await startedEditor(key: key, text: edited)
		#expect(await cursor(second) == [2, 1])
		await second.shutdown()
	}

	enum Blocked: CaseIterable { case directory, history }

	@Test(arguments: Blocked.allCases)
	func aSaveThatFailsIsLoggedAndSpendsNoKey(blocked: Blocked) async throws {
		var logged: [String] = []
		let original = NeovimPromptEditor.logWarning
		NeovimPromptEditor.logWarning = { logged.append($0) }
		defer { NeovimPromptEditor.logWarning = original }
		switch blocked {
		case .directory:
			// A file where the drafts directory should be: nothing can be written there.
			try FileManager.default.createDirectory(at: drafts.deletingLastPathComponent(), withIntermediateDirectories: true)
			try Data().write(to: drafts)
		case .history:
			// A directory where the history should be: the cursor is written, the history can't be.
			try FileManager.default.createDirectory(
				at: drafts.appending(path: "\(hex("agent:work/echo")).undo"), withIntermediateDirectories: true)
		}
		let editor = try await startedEditor(key: "agent:work/echo", text: "")
		editor.input("ialpha")
		try await eventually { logged.contains { $0.contains("couldn't keep the prompt draft") } }
		#expect(editor.model.messages.output == nil, "no error is shown")
		editor.input("<Esc>")
		try await eventually {
			(try? await editor.session?.request("nvim_get_mode", []))?.map?.first { $0.key.string == "mode" }?.value.string == "n"
		}
		await editor.shutdown()
	}

	@Test func aHistoryForOtherTextIsRefusedAndLogged() async throws {
		var logged: [String] = []
		let original = NeovimPromptEditor.logWarning
		NeovimPromptEditor.logWarning = { logged.append($0) }
		defer { NeovimPromptEditor.logWarning = original }
		let first = try await startedEditor(key: "inbox-reply:7", text: Self.text)
		try await edit(first, key: "inbox-reply:7")
		await first.shutdown()

		let second = try await startedEditor(key: "inbox-reply:7", text: "other")
		try await eventually { logged.contains { $0.contains("undo history doesn't match its text") } }
		#expect(second.model.messages.notices.isEmpty, "the user isn't told")
		#expect(await cursor(second) == [1, 0], "the other text's cursor isn't taken")
		second.input("uiX<Esc>")
		try await eventually { second.text == "Xother" }
		await second.shutdown()
	}

	@Test(arguments: [("a/b", "a_b"), ("agent:work/echo", "agent:work/echo2")])
	func twoKeysDontShareAHistory(key: String, other: String) async throws {
		let first = try await startedEditor(key: key, text: "")
		first.input("ihello<Esc>")
		try await eventually { first.text == "hello" }
		try await eventually { FileManager.default.fileExists(atPath: drafts.appending(path: "\(hex(key)).undo").path) }
		await first.shutdown()

		let second = try await startedEditor(key: other, text: "hello")
		second.input("uAX<Esc>")
		try await eventually { second.text == "helloX" }
		await second.shutdown()
	}

	@Test func aKeyWithPathCharactersStaysInTheDraftsDirectory() async throws {
		let editor = try await startedEditor(key: "../x", text: "")
		editor.input("ihello<Esc>")
		try await eventually { draftFiles() == ["\(hex("../x")).cursor", "\(hex("../x")).undo"] }
		await editor.shutdown()
		#expect(!FileManager.default.fileExists(atPath: drafts.appending(path: "../x.undo").path))
	}

	@Test func aReplyMovingToAnotherDraftTakesItsHistoryNotThePreviousOnes() async throws {
		let editor = try await startedEditor(key: "inbox-reply:1", text: "one")
		editor.input("A more<Esc>")
		try await eventually { editor.text == "one more" }
		editor.switchDraft(to: "inbox-reply:2", text: "two")
		try await eventually { editor.text == "two" }
		editor.input("uAX<Esc>")
		try await eventually { editor.text == "twoX" }
		editor.switchDraft(to: "inbox-reply:1", text: "one more")
		try await eventually { editor.text == "one more" }
		editor.input("u")
		try await eventually { editor.text == "one" }
		await editor.shutdown()
	}

	@Test func onlyTheDraftsOldFilesAreDeleted() async throws {
		let manager = FileManager.default
		try manager.createDirectory(at: drafts.appending(path: "old.undo"), withIntermediateDirectories: true)
		let outside = home.appending(path: "outside.undo")
		try Data("keep".utf8).write(to: outside)
		// "killed": a history whose write a kill cut short, left under its temporary name.
		for name in ["old.undo", "old.cursor", "killed.undo.tmp", "foreign.txt"] where name != "old.undo" {
			try Data("x".utf8).write(to: drafts.appending(path: name))
		}
		try Data("x".utf8).write(to: drafts.appending(path: "recent.undo"))
		// A draft whose cursor moved lately keeps its old history.
		try Data("x".utf8).write(to: drafts.appending(path: "moved.undo"))
		try Data("x".utf8).write(to: drafts.appending(path: "moved.cursor"))
		try Data("x".utf8).write(to: drafts.appending(path: "old.undo/inside.undo"))
		try manager.createSymbolicLink(at: drafts.appending(path: "link.undo"), withDestinationURL: outside)
		let old = Date(timeIntervalSinceNow: -31 * 86400)
		for name in ["old.cursor", "killed.undo.tmp", "foreign.txt", "old.undo", "old.undo/inside.undo", "moved.undo"] {
			try manager.setAttributes([.modificationDate: old], ofItemAtPath: drafts.appending(path: name).path)
		}
		var times = [timeval(tv_sec: Int(old.timeIntervalSince1970), tv_usec: 0), timeval(tv_sec: Int(old.timeIntervalSince1970), tv_usec: 0)]
		#expect(lutimes(drafts.appending(path: "link.undo").path, &times) == 0)
		try manager.setAttributes([.modificationDate: old], ofItemAtPath: outside.path)

		let editor = try await startedEditor(key: nil, text: "")
		#expect(
			draftFiles() == ["foreign.txt", "link.undo", "moved.cursor", "moved.undo", "old.undo", "recent.undo"],
			"a directory, a link, a foreign file and a draft used lately stay")
		#expect(manager.fileExists(atPath: drafts.appending(path: "old.undo/inside.undo").path))
		#expect(manager.fileExists(atPath: outside.path))
		await editor.shutdown()
	}
}
