import AppKit
@testable import AppShell
import Layers
import NeovimKit
import TestSupport
import Testing

/// The plain prompt's completion: which word the caret completes, what taking a row writes, the menu's answers and
/// keys, and the editor taking a row.
@MainActor
struct PromptCompletionMenuTests {
	private func context(_ text: String, caret: Int? = nil) -> PromptCompletionContext? {
		PromptCompletionContext(text: text, caret: caret ?? (text as NSString).length)
	}

	private func key(_ code: UInt16, _ modifiers: KeyModifiers = []) -> KeyPress {
		KeyPress(keyCode: code, modifiers: modifiers)
	}

	private static let rows = [
		PromptCompletion(word: "review", description: "Review a pull request", hint: "[pr]"),
		PromptCompletion(word: "release-notes", description: "Draft the release notes", hint: ""),
	]

	// MARK: The word at the caret

	@Test func aSlashCompletesACommandOnlyAtThePromptsVeryStart() {
		#expect(context("/re") == PromptCompletionContext(kind: .command, start: 1, typed: "re", quoted: false))
		#expect(context("/") == PromptCompletionContext(kind: .command, start: 1, typed: "", quoted: false))
		#expect(context("Run /re") == nil, "Claude Code runs a command only at the prompt's start")
		#expect(context("/review now") == nil, "past the command's name")
		#expect(context("text\n/re") == nil, "not on a later line")
	}

	@Test func anAtCompletesAPathAtAWordsStart() {
		#expect(context("Look at @Sou") == PromptCompletionContext(kind: .path, start: 9, typed: "Sou", quoted: false))
		#expect(context("@") == PromptCompletionContext(kind: .path, start: 1, typed: "", quoted: false))
		#expect(context("line\n@a") == PromptCompletionContext(kind: .path, start: 6, typed: "a", quoted: false))
		#expect(context("mail me@home") == nil, "inside a word")
		#expect(context("@a b") == nil, "past the path")
	}

	@Test func aQuotedPathMayHoldSpaces() {
		#expect(context("See @\"my no") == PromptCompletionContext(kind: .path, start: 5, typed: "my no", quoted: true))
	}

	@Test func onlyWhatIsBeforeTheCaretCountsInUTF16() {
		#expect(context("@Sources more", caret: 4) == PromptCompletionContext(kind: .path, start: 1, typed: "Sou", quoted: false))
		// "é" and "🙂" before the trigger: the start is in the text view's units.
		#expect(context("é🙂 @a")?.start == ("é🙂 @" as NSString).length)
	}

	@Test func aPathIsQuotedWhenItHasASpaceAndLeftOpenAfterAFolder() throws {
		let plain = try #require(context("@a"))
		#expect(plain.replacement(PromptCompletion(word: "Sources/App.swift", description: "", hint: "")) == "Sources/App.swift")
		#expect(plain.replacement(PromptCompletion(word: "my notes.txt", description: "", hint: "")) == "\"my notes.txt\"")
		#expect(plain.replacement(PromptCompletion(word: "my dir/", description: "", hint: "")) == "\"my dir/")
		let quoted = try #require(context("@\"my"))
		#expect(quoted.replacement(PromptCompletion(word: "mydir/", description: "", hint: "")) == "\"mydir/")
		let command = try #require(context("/re"))
		#expect(command.replacement(Self.rows[0]) == "review")
	}

	// MARK: The menu

	/// A source whose answers the test gives, in any order.
	@MainActor final class HeldSource {
		var asked: [(PromptCompletionRequest, CheckedContinuation<[PromptCompletion], Never>)] = []
		var source: PromptCompletionSource {
			{ request in await withCheckedContinuation { self.asked.append((request, $0)) } }
		}
	}

	@Test func aLateAnswerNeverReplacesANewerOne() async throws {
		let held = HeldSource()
		let menu = PromptCompletionMenuModel()
		menu.source = held.source
		menu.textChanged("/r", caret: 2, composing: false)
		menu.textChanged("/re", caret: 3, composing: false)
		try await eventually { held.asked.count == 2 }
		held.asked[1].1.resume(returning: [Self.rows[0]])
		try await eventually { menu.rows == [Self.rows[0]] }
		held.asked[0].1.resume(returning: Self.rows)
		// The older answer comes later; whatever it would do has happened once the newer one's next request is answered.
		menu.textChanged("/rev", caret: 4, composing: false)
		try await eventually { held.asked.count == 3 }
		held.asked[2].1.resume(returning: [Self.rows[0]])
		try await eventually { menu.context?.typed == "rev" }
		#expect(menu.rows == [Self.rows[0]], "the answer for \"/r\" was dropped")
	}

	@Test func anAnswerStillToComeIsDroppedOnceTheCaretLeavesItsWord() async throws {
		let held = HeldSource()
		let menu = PromptCompletionMenuModel()
		var shown: [[PromptCompletion]] = []
		menu.onChange = { shown.append(menu.rows) }
		menu.source = held.source
		menu.textChanged("See @no", caret: 7, composing: false)
		try await eventually { held.asked.count == 1 }
		menu.caretMoved(into: nil)
		held.asked[0].1.resume(returning: Self.rows)
		// Whatever the dropped answer would do has happened once a later request's answer is shown.
		menu.textChanged("/r", caret: 2, composing: false)
		try await eventually { held.asked.count == 2 }
		held.asked[1].1.resume(returning: [Self.rows[0]])
		try await eventually { menu.isOpen }
		#expect(shown == [[Self.rows[0]]], "the answer for \"@no\" never opened the menu")
	}

	@Test func noRowsMeansNoMenuAndReturnIsTheEditors() async throws {
		let menu = PromptCompletionMenuModel()
		menu.source = { _ in [] }
		menu.textChanged("/zzz", caret: 4, composing: false)
		try await eventually { menu.context == nil }
		#expect(!menu.isOpen)
		#expect(menu.action(for: key(KeyCode.returnKey), composing: false) == nil, "Return sends as usual")
	}

	@Test func whileComposingTheMenuNeitherOpensNorTakesKeys() async throws {
		let menu = PromptCompletionMenuModel()
		menu.source = { _ in Self.rows }
		menu.textChanged("/re", caret: 3, composing: true)
		#expect(!menu.isOpen)
		menu.textChanged("/re", caret: 3, composing: false)
		try await eventually { menu.isOpen }
		for code in [KeyCode.returnKey, KeyCode.tab, KeyCode.downArrow, KeyCode.escape] {
			#expect(menu.action(for: key(code), composing: true) == nil)
		}
	}

	@Test func theKeysMoveTakeAndClose() async throws {
		let menu = PromptCompletionMenuModel()
		menu.source = { _ in Self.rows }
		menu.textChanged("/re", caret: 3, composing: false)
		try await eventually { menu.isOpen }
		#expect(menu.action(for: key(KeyCode.downArrow), composing: false) == .move(1))
		#expect(menu.action(for: key(KeyCode.n, .control), composing: false) == .move(1))
		#expect(menu.action(for: key(KeyCode.upArrow), composing: false) == .move(-1))
		#expect(menu.action(for: key(KeyCode.p, .control), composing: false) == .move(-1))
		#expect(menu.action(for: key(KeyCode.tab), composing: false) == .take)
		#expect(menu.action(for: key(KeyCode.returnKey), composing: false) == .take)
		#expect(menu.action(for: key(KeyCode.escape), composing: false) == .close)
		#expect(menu.action(for: key(KeyCode.returnKey, .command), composing: false) == nil, "Command+Return still sends")
		#expect(menu.action(for: key(KeyCode.tab, .shift), composing: false) == nil, "Shift+Tab is the page's")
		menu.move(-1)
		#expect(menu.highlighted == 1, "wraps around")
	}

	@Test func anotherSourceClosesTheMenu() async throws {
		let menu = PromptCompletionMenuModel()
		menu.source = { _ in Self.rows }
		menu.textChanged("/re", caret: 3, composing: false)
		try await eventually { menu.isOpen }
		menu.source = { _ in Self.rows }
		#expect(!menu.isOpen)
	}

	// MARK: The editor

	private func editor(_ rows: @escaping (PromptCompletionRequest) -> [PromptCompletion]) -> ComposerTextView {
		let editor = ComposerTextView()
		editor.completionMenu.source = { rows($0) }
		return editor
	}

	private func type(_ text: String, into editor: ComposerTextView) {
		editor.insertText(text, replacementRange: editor.selectedRange())
		editor.promptChanged()
	}

	@Test func takingACommandWritesItAndClosesTheMenu() async throws {
		let editor = editor { _ in Self.rows }
		var sent = false
		editor.onSend = { sent = true }
		type("/re", into: editor)
		try await eventually { editor.completionMenu.isOpen }
		#expect(editor.keepsEscape, "Escape closes the menu rather than reaching the page")
		#expect(editor.handle(key(KeyCode.downArrow)))
		#expect(editor.handle(key(KeyCode.returnKey)))
		#expect(editor.string == "/release-notes")
		#expect(!editor.completionMenu.isOpen)
		#expect(!sent, "Return took the row")
		#expect(!editor.handle(key(KeyCode.returnKey)), "with the menu closed, Return is the text view's again")
	}

	@Test func aFolderTakenGoesOnIntoItAndAFileDoesnt() async throws {
		let editor = editor { request in
			request.typed.hasPrefix("Sources/")
				? [PromptCompletion(word: "Sources/App.swift", description: "", hint: "")]
				: [PromptCompletion(word: "Sources/", description: "", hint: "")]
		}
		type("See @So", into: editor)
		try await eventually { editor.completionMenu.isOpen }
		#expect(editor.handle(key(KeyCode.tab)))
		#expect(editor.string == "See @Sources/")
		try await eventually { editor.completionMenu.rows.first?.word == "Sources/App.swift" }
		#expect(editor.handle(key(KeyCode.tab)))
		#expect(editor.string == "See @Sources/App.swift")
		#expect(!editor.completionMenu.isOpen)
	}

	@Test func escapeClosesTheMenuAndThenIsThePages() async throws {
		let editor = editor { _ in Self.rows }
		type("/re", into: editor)
		try await eventually { editor.completionMenu.isOpen }
		#expect(editor.handle(key(KeyCode.escape)))
		#expect(!editor.completionMenu.isOpen)
		#expect(!editor.keepsEscape)
		#expect(!editor.handle(key(KeyCode.escape)))
	}

	@Test func commandReturnSendsAndClosesTheMenu() async throws {
		let editor = editor { _ in Self.rows }
		var sent = false
		editor.onSend = { sent = true }
		type("/re", into: editor)
		try await eventually { editor.completionMenu.isOpen }
		#expect(editor.handle(key(KeyCode.returnKey, .command)))
		#expect(sent)
		#expect(!editor.completionMenu.isOpen)
	}

	@Test func movingTheCaretOutOfTheWordClosesTheMenu() async throws {
		let editor = editor { _ in Self.rows }
		type("/re", into: editor)
		try await eventually { editor.completionMenu.isOpen }
		editor.setSelectedRange(NSRange(location: 0, length: 0))
		editor.caretMoved()
		#expect(!editor.completionMenu.isOpen)
	}

	@Test func aPromptReplacedFromOutsideClosesTheMenu() async throws {
		let editor = editor { _ in Self.rows }
		type("/re", into: editor)
		try await eventually { editor.completionMenu.isOpen }
		editor.replacePrompt(with: "")
		#expect(!editor.completionMenu.isOpen)
		#expect(!editor.handle(key(KeyCode.returnKey)), "Return writes no row into the emptied prompt")
		#expect(editor.string.isEmpty)
	}
}
