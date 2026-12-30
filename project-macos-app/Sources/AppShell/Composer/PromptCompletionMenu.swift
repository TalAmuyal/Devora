import AppKit
import Layers
import NeovimKit
import SwiftUI

/// What the caret of a plain prompt is completing, by the Neovim editor's rules (`host.lua`'s `completion_context`):
/// `/` at the very start of the prompt completes a slash command, which Claude Code runs only there, and `@` at the
/// start of a word a path in the agent's space. A path with a space in it is written quoted (`@"my notes.txt"`), which
/// Claude Code reads as one path.
struct PromptCompletionContext: Equatable {
	let kind: PromptCompletionRequest.Kind
	/// Where the completed word starts, after the trigger, in UTF-16 units (an opening quote is part of the word).
	let start: Int
	/// What was typed after the trigger (without the quote).
	let typed: String
	let quoted: Bool

	/// What `text` completes with its caret at `caret` (UTF-16 units); none outside a completion.
	init?(text: String, caret: Int) {
		let all = text as NSString
		guard caret >= 0, caret <= all.length else { return nil }
		let newline = all.range(of: "\n", options: .backwards, range: NSRange(location: 0, length: caret))
		let lineStart = newline.location == NSNotFound ? 0 : NSMaxRange(newline)
		let line = all.substring(with: NSRange(location: lineStart, length: caret - lineStart))
		if lineStart == 0, line.hasPrefix("/"), !line.dropFirst().contains(where: { $0.isWhitespace }) {
			self.init(kind: .command, start: 1, typed: String(line.dropFirst()), quoted: false)
			return
		}
		for quoted in [true, false] {
			let pattern = quoted ? #"@"([^"]*)$"# : #"@(\S*)$"#
			guard let match = line.range(of: pattern, options: .regularExpression) else { continue }
			let at = match.lowerBound
			if at != line.startIndex, !line[line.index(before: at)].isWhitespace { continue }
			let wordStart = line.index(after: at)
			let typed = String(line[wordStart...].dropFirst(quoted ? 1 : 0))
			self.init(kind: .path, start: lineStart + line[..<wordStart].utf16.count, typed: typed, quoted: quoted)
			return
		}
		return nil
	}

	init(kind: PromptCompletionRequest.Kind, start: Int, typed: String, quoted: Bool) {
		self.kind = kind
		self.start = start
		self.typed = typed
		self.quoted = quoted
	}

	/// What taking `completion` writes in place of the word: quoted when it has a space or the word was, closed after a
	/// file and left open after a folder, whose paths come next.
	func replacement(_ completion: PromptCompletion) -> String {
		guard kind == .path, quoted || completion.word.contains(where: { $0.isWhitespace }) else { return completion.word }
		return "\"" + completion.word + (completion.isFolder ? "" : "\"")
	}
}

extension PromptCompletion {
	/// A folder of the agent's space, whose paths a further completion lists.
	var isFolder: Bool { word.hasSuffix("/") }
}

/// The plain prompt's completion menu: what it shows, which row is highlighted, and the keys it takes while open.
///
/// Each change to the prompt asks the source again, so the source matches as it means to (a path's component too)
/// rather than the menu narrowing the last answer. Answers can come back out of order, so each request is numbered and
/// only the latest one's answer is shown, and only while the caret is still in the word it was asked for.
@MainActor @Observable final class PromptCompletionMenuModel {
	private(set) var rows: [PromptCompletion] = []
	private(set) var highlighted = 0
	/// The word the rows complete.
	private(set) var context: PromptCompletionContext?
	@ObservationIgnored private var asked: (id: Int, context: PromptCompletionContext)?
	@ObservationIgnored private var latest = 0
	@ObservationIgnored private var task: Task<Void, Never>?
	/// Called when the rows change, opening or closing the menu.
	@ObservationIgnored var onChange: (() -> Void)?
	/// Where the completions come from; changing it (a new message's recipient) closes the menu and drops what's coming.
	@ObservationIgnored var source: PromptCompletionSource? {
		didSet { close() }
	}

	var isOpen: Bool { !rows.isEmpty }

	/// The prompt is now `text`, its caret at `caret`: asks for the word there, or closes the menu outside one or while
	/// an input method composes (its marked text isn't the prompt's yet).
	func textChanged(_ text: String, caret: Int, composing: Bool) {
		latest += 1
		task?.cancel()
		guard !composing, let source, let context = PromptCompletionContext(text: text, caret: caret) else {
			asked = nil
			hide()
			return
		}
		let id = latest
		asked = (id, context)
		task = Task { [weak self] in
			let answer = await source(PromptCompletionRequest(kind: context.kind, typed: context.typed))
			self?.answered(id, answer)
		}
	}

	/// The answer to request `id`: shown if it is still the latest one; none closes the menu.
	func answered(_ id: Int, _ completions: [PromptCompletion]) {
		guard let asked, asked.id == id, id == latest else { return }
		rows = completions
		context = completions.isEmpty ? nil : asked.context
		highlighted = 0
		onChange?()
	}

	/// Closes the menu and drops the answers still to come.
	func close() {
		latest += 1
		task?.cancel()
		asked = nil
		hide()
	}

	private func hide() {
		let wasOpen = isOpen
		rows = []
		context = nil
		highlighted = 0
		if wasOpen { onChange?() }
	}

	/// The caret moved without the text changing, into the word `now` (none outside one): the menu closes, and an
	/// answer still to come is dropped, once that isn't the word asked for.
	func caretMoved(into now: PromptCompletionContext?) {
		guard let word = asked?.context else { return }
		if now?.kind != word.kind || now?.start != word.start { close() }
	}

	/// What a key does while the menu is open; none leaves it to the editor, as every key while it's closed.
	enum Action: Equatable {
		case move(Int)
		case take
		case close
	}

	/// Up and Down, or Control+P and Control+N, move the highlight; Tab or Return takes the highlighted row; Escape closes
	/// the menu. Nothing while an input method composes, whose keys are its own.
	func action(for key: Layers.KeyPress, composing: Bool) -> Action? {
		guard isOpen, !composing else { return nil }
		switch (key.keyCode, key.modifiers) {
		case (KeyCode.upArrow, []), (KeyCode.p, [.control]): return .move(-1)
		case (KeyCode.downArrow, []), (KeyCode.n, [.control]): return .move(1)
		case (KeyCode.tab, []), (KeyCode.returnKey, []), (KeyCode.keypadEnter, []): return .take
		case (KeyCode.escape, []): return .close
		default: return nil
		}
	}

	/// Moves the highlight by `step`, wrapping around.
	func move(_ step: Int) {
		guard isOpen else { return }
		highlighted = (highlighted + step + rows.count) % rows.count
	}
}

/// The completion menu's rows: a command's name and argument hint over its description, a path's icon and its folder
/// in grey before its name. Each row is a button, which takes it on click (on release, since taking it removes the row
/// under the pointer).
struct PromptCompletionMenuView: View {
	static let width: CGFloat = 440
	/// The rows shown at once; more scroll.
	static let visibleRows = 8
	/// The space around the rows.
	static let padding: CGFloat = 5

	/// A row's height: two lines for a command (its description under it), one for a path.
	static func height(of row: PromptCompletion) -> CGFloat { row.description.isEmpty ? 24 : 42 }

	/// The menu's height for `rows`: up to `visibleRows` of them, the rest scrolling.
	static func height(of rows: [PromptCompletion]) -> CGFloat {
		rows.prefix(visibleRows).map(height(of:)).reduce(0, +) + 2 * padding
	}

	let model: PromptCompletionMenuModel
	let take: (Int) -> Void

	var body: some View {
		ScrollViewReader { scroller in
			ScrollView(.vertical) {
				VStack(alignment: .leading, spacing: 0) {
					ForEach(Array(model.rows.enumerated()), id: \.offset) { index, row in
						Button { take(index) } label: { label(row, highlighted: index == model.highlighted) }
							.buttonStyle(.plain)
							.id(index)
							.accessibilityLabel(Self.spoken(row))
							.accessibilityIdentifier("prompt-completion-\(row.word)")
							.accessibilityAddTraits(index == model.highlighted ? .isSelected : [])
					}
				}
				.padding(Self.padding)
			}
			.scrollIndicators(model.rows.count > Self.visibleRows ? .automatic : .never)
			.onChange(of: model.highlighted) { _, index in scroller.scrollTo(index) }
		}
		.frame(width: Self.width)
		.background(.regularMaterial, in: .rect(cornerRadius: 8))
		.overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Color(nsColor: .separatorColor)))
		.accessibilityElement(children: .contain)
		.accessibilityLabel("Completions")
		.accessibilityIdentifier("prompt-completion-menu")
	}

	/// What VoiceOver reads for a row: its word, a command's hint and description.
	static func spoken(_ row: PromptCompletion) -> String {
		[row.word, row.hint, row.description].filter { !$0.isEmpty }.joined(separator: ", ")
	}

	@ViewBuilder private func label(_ row: PromptCompletion, highlighted: Bool) -> some View {
		let secondary = highlighted ? Color.white.opacity(0.85) : Color.secondary
		VStack(alignment: .leading, spacing: 1) {
			HStack(spacing: 6) {
				if row.description.isEmpty && row.hint.isEmpty {
					Image(systemName: row.isFolder ? "folder" : "doc").foregroundStyle(secondary).frame(width: 14)
					Self.path(row.word, folder: secondary)
				} else {
					Text("/" + row.word).fontWeight(.medium)
				}
				if !row.hint.isEmpty { Text(row.hint).foregroundStyle(secondary) }
			}
			.lineLimit(1)
			if !row.description.isEmpty {
				Text(row.description).font(.callout).lineLimit(1).foregroundStyle(secondary)
			}
		}
		.font(.system(size: 13))
		.foregroundStyle(highlighted ? Color.white : Color.primary)
		.padding(.horizontal, 8)
		.frame(maxWidth: .infinity, minHeight: Self.height(of: row), maxHeight: Self.height(of: row), alignment: .leading)
		.background(highlighted ? Color.accentColor : Color.clear, in: .rect(cornerRadius: 5))
		.contentShape(.rect)
	}

	/// A path with its folder in `folder`'s colour, so its name stands out.
	private static func path(_ path: String, folder: Color) -> Text {
		let name = path.hasSuffix("/") ? String(path.dropLast()) : path
		let folderPart = name.lastIndex(of: "/").map { String(path[...$0]) } ?? ""
		return Text("\(Text(folderPart).foregroundColor(folder))\(String(path.dropFirst(folderPart.count)))")
	}
}

/// The window the completion menu floats in, at the prompt's caret: a child of the prompt's window that never becomes
/// key, so the keys stay in the prompt while the menu is open.
final class PromptCompletionPanel: NSPanel {
	private let host: NSHostingView<PromptCompletionMenuView>

	init(model: PromptCompletionMenuModel, take: @escaping (Int) -> Void) {
		host = FirstClickHostingView(rootView: PromptCompletionMenuView(model: model, take: take))
		super.init(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: true)
		isFloatingPanel = true
		becomesKeyOnlyIfNeeded = true
		hidesOnDeactivate = true
		backgroundColor = .clear
		isOpaque = false
		hasShadow = true
		contentView = host
	}

	override var canBecomeKey: Bool { false }
	override var canBecomeMain: Bool { false }

	/// Shows the menu of `rows` over `parent`, just above `caret` (a rectangle on screen), or below it where there's no
	/// room above.
	func show(over parent: NSWindow, at caret: NSRect, rows: [PromptCompletion]) {
		let size = NSSize(width: PromptCompletionMenuView.width, height: PromptCompletionMenuView.height(of: rows))
		let screen = parent.screen?.visibleFrame ?? .infinite
		var origin = NSPoint(x: caret.minX - 8, y: caret.maxY + 4)
		if origin.y + size.height > screen.maxY { origin.y = caret.minY - 4 - size.height }
		origin.x = min(max(origin.x, screen.minX), screen.maxX - size.width)
		setFrame(NSRect(origin: origin, size: size), display: true)
		if self.parent !== parent {
			self.parent?.removeChildWindow(self)
			parent.addChildWindow(self, ordered: .above)
		}
		orderFront(nil)
	}

	func hide() {
		parent?.removeChildWindow(self)
		orderOut(nil)
	}
}

/// A hosting view that takes the first click, so a row is taken by one click though the menu's window isn't key.
private final class FirstClickHostingView<Content: View>: NSHostingView<Content> {
	override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
}
