import AppKit
import CoreBindings
import Layers
import NeovimKit
import Store
import SwiftUI

/// Where the user writes a message to an agent: the agent chat's prompt, and any other place that takes the same editor:
/// the plain one, or Neovim (`agent.prompt-editor`), which falls back to the plain one, saying why, when it can't start.
///
/// It is a field of its own: a rounded fill with the editor inside, whichever editor it is, so the setting never changes
/// how the field looks. The caller owns the rest: what the text is kept as (the chat's draft), the buttons around it,
/// and the editor's height.
struct MessageComposer: View {
	/// The field's fill, which the editors leave showing: the system's faint fill (as behind a search field), so the
	/// field stands out from the window by the same soft step in light and dark.
	static let fill = NSColor.quaternarySystemFill
	static let cornerRadius: CGFloat = 10
	static let inset: CGFloat = 8

	let text: ComposerText
	/// Which draft the text is, whose undo history and cursor the Neovim editor keeps between runs.
	///
	/// This, `completion`, `settings` and `text` read the owner's state, which the Neovim editor follows by itself
	/// (`NeovimComposerModel`): the owner's model lives as long as the composer.
	let draftKey: @MainActor () -> String?
	/// Which agent `/` and `@` complete for; none completes nothing.
	let completion: @MainActor () -> ComposerCompletion?
	let settings: @MainActor () -> ComposerSettings
	let onSend: () -> Void
	/// What UI tests and accessibility find it by.
	let identifier: String
	/// What accessibility reads it as; none leaves it to AppKit.
	var label: String? = nil
	let focus: ComposerFocus
	/// The editor's own height, which the field's inset adds to; none fills what the caller gives.
	var editorHeight: EditorHeight? = nil
	/// Where the Neovim editor's spec comes from; the core's unless a test says otherwise.
	var neovimSpec: @MainActor () throws -> NeovimSpawnSpec = { try NeovimSpawnSpec.app() }

	struct EditorHeight {
		var min: CGFloat
		var ideal: CGFloat
		var max: CGFloat
	}

	@Environment(\.colorSchemeContrast) private var contrast

	var body: some View {
		editor
			.frame(minHeight: editorHeight?.min, idealHeight: editorHeight?.ideal, maxHeight: editorHeight?.max)
			.padding(Self.inset)
			.background {
				let shape = RoundedRectangle(cornerRadius: Self.cornerRadius)
				shape.fill(Color(nsColor: Self.fill))
				// Increase Contrast barely strengthens the fill, so the field gets the edge native text fields gain
				// under it. Behind the editor, whose background is undrawn: an overlay would take its clicks.
				if contrast == .increased { shape.strokeBorder(Color(nsColor: .separatorColor)) }
			}
	}

	@ViewBuilder private var editor: some View {
		switch settings().editor {
		case .plain:
			plain
		case .neovim:
			NeovimComposer(
				text: text,
				inputs: { [text, draftKey, completion, settings] in
					NeovimComposerInputs(draftKey: draftKey(), text: text.get(), completion: completion(), spellFile: settings().spellFile)
				},
				onSend: onSend,
				identifier: identifier, focus: focus, background: Self.fill, spec: neovimSpec
			) { plain }
		}
	}

	private var plain: PlainComposer {
		PlainComposer(
			text: Binding(get: text.get, set: text.set), completion: completion(), enterSends: settings().enterSends, onSend: onSend, identifier: identifier,
			label: label, focus: focus)
	}
}

/// The text a composer edits, read and written through its owner's state, by closures rather than a `Binding`, which is a
/// view's tool. When the Neovim editor's model (`NeovimComposerModel`) followed `$text` of this view's `@Binding` (made
/// by the owner's body with `Binding(get:set:)`), it never applied a change after the first, and a send left the sent
/// prompt in the editor; why wasn't found (a `Binding(get:set:)` made outside a view is followed fine).
struct ComposerText {
	let get: @MainActor () -> String
	let set: @MainActor (String) -> Void
}

/// AppKit's plain multi-line editor.
struct PlainComposer: NSViewRepresentable {
	@Binding var text: String
	/// Which agent `/` and `@` complete for; none completes nothing.
	let completion: ComposerCompletion?
	let enterSends: Bool
	let onSend: () -> Void
	let identifier: String
	var label: String? = nil
	let focus: ComposerFocus

	func makeCoordinator() -> Coordinator { Coordinator(self) }
	func makeNSView(context: Context) -> NSScrollView {
		let scroll = NSScrollView()
		scroll.hasVerticalScroller = true
		let editor = ComposerTextView()
		editor.isRichText = false
		editor.isAutomaticQuoteSubstitutionEnabled = false
		editor.isAutomaticDashSubstitutionEnabled = false
		editor.font = .systemFont(ofSize: 14)
		editor.textColor = .textColor
		// The composer's fill shows through.
		editor.drawsBackground = false
		scroll.drawsBackground = false
		editor.autoresizingMask = [.width]
		editor.isVerticallyResizable = true
		editor.isHorizontallyResizable = false
		editor.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
		editor.textContainer?.containerSize = NSSize(width: 0, height: CGFloat.greatestFiniteMagnitude)
		editor.textContainer?.widthTracksTextView = true
		// The text starts at the field's inset, as Neovim's grid does.
		editor.textContainer?.lineFragmentPadding = 0
		editor.delegate = context.coordinator
		editor.setAccessibilityIdentifier(identifier)
		if let label { editor.setAccessibilityLabel(label) }
		scroll.documentView = editor
		focus.attach(editor, neovim: nil)
		context.coordinator.completion = completion
		editor.completionMenu.source = completion?.source
		return scroll
	}
	func updateNSView(_ scroll: NSScrollView, context: Context) {
		context.coordinator.parent = self
		guard let editor = scroll.documentView as? ComposerTextView else { return }
		if editor.string != text, !editor.hasMarkedText() { editor.replacePrompt(with: text) }
		editor.enterSends = enterSends
		editor.onSend = onSend
		// Only a change of agent replaces the source, which closes the menu: this runs on every update.
		if context.coordinator.completion != completion {
			context.coordinator.completion = completion
			editor.completionMenu.source = completion?.source
		}
	}
	@MainActor final class Coordinator: NSObject, NSTextViewDelegate {
		var parent: PlainComposer
		/// The agent the editor's completion source is for.
		var completion: ComposerCompletion?
		init(_ parent: PlainComposer) { self.parent = parent }
		func textDidChange(_ notification: Notification) {
			guard let editor = notification.object as? ComposerTextView else { return }
			parent.text = editor.string
			editor.promptChanged()
		}
		func textViewDidChangeSelection(_ notification: Notification) {
			(notification.object as? ComposerTextView)?.caretMoved()
		}
	}
}

/// A composer's focus, for its owner and its layer: focusing it, whether it has the focus, and the keys the layer
/// hands it first, since AppKit takes Control+Return as a context menu before the editor's `keyDown`.
@MainActor final class ComposerFocus {
	private weak var editor: (any ComposerEditor)?
	/// The editor's Neovim, when it is Neovim's.
	private weak var neovim: NeovimPromptEditor?
	/// Called once the editor is in place, on the main actor's next turn.
	var onReady: (() -> Void)?
	/// Control+h/j/k/l found no Neovim window that way: the owner moves the focus to its view on that side, if it has
	/// one. Without a handler the key is spent, silently.
	var onEdge: ((NeovimDirection) -> Void)?

	var isFocused: Bool {
		guard let editor else { return false }
		return editor.window?.firstResponder === editor
	}

	func focus() {
		if let editor { editor.window?.makeFirstResponder(editor) }
	}

	/// Whether the editor is in place (its view is shown).
	var isAttached: Bool { editor != nil }

	/// Whether the editor keeps Return and Escape for itself: while an input method composes in it, and always while
	/// Neovim has the focus.
	var keepsEscape: Bool { editor?.keepsEscape == true }

	/// Whether an input method is composing in it, which owns every key until it ends.
	var isComposing: Bool { editor?.hasMarkedText() == true }

	/// Takes the editor's own keys while it has the focus (a send chord, an open completion menu's keys); any other key
	/// is left to the caller.
	func handle(_ key: Layers.KeyPress) -> Bool {
		guard isFocused, let editor else { return false }
		return editor.handle(key)
	}

	/// The focus comes in from the owner's view on `side` (Control+j from above), which only Neovim's editor takes; false
	/// leaves the key to the caller.
	func enter(from side: NeovimDirection) -> Bool {
		guard let neovim else { return false }
		focus()
		neovim.enter(from: side)
		return true
	}

	func attach(_ editor: any ComposerEditor, neovim: NeovimPromptEditor?) {
		self.editor = editor
		self.neovim = neovim
		neovim?.onEdge = { [weak self] in self?.onEdge?($0) }
		Task { onReady?() }
	}
}

/// The view a composer types into.
@MainActor protocol ComposerEditor: NSView {
	/// Takes `key` if it is the editor's own (a send chord, an open completion menu's keys); false leaves it to the
	/// caller.
	func handle(_ key: Layers.KeyPress) -> Bool
	var keepsEscape: Bool { get }
	func hasMarkedText() -> Bool
}

/// Which keys send: Return and Shift+Return insert a newline; Command+Return and Control+Return send, and so does an
/// unmodified Return with `agent.enter-sends`. Nothing sends while input-method text is marked.
enum ComposerKeys {
	static func sends(_ key: Layers.KeyPress, enterSends: Bool, marked: Bool) -> Bool {
		let enter = key.keyCode == KeyCode.returnKey || key.keyCode == KeyCode.keypadEnter
		return enter && !marked
			&& (key.modifiers == .command || key.modifiers == .control || (enterSends && key.modifiers.isEmpty))
	}
}

/// AppKit's plain multi-line editor, sending on `ComposerKeys`' chords, with a completion menu for `/` and `@`
/// (`PromptCompletionMenuModel`).
final class ComposerTextView: NSTextView, ComposerEditor {
	var keepsEscape: Bool { hasMarkedText() || completionMenu.isOpen }
	var enterSends = false
	var onSend: (() -> Void)?
	let completionMenu = PromptCompletionMenuModel()
	private var completionPanel: PromptCompletionPanel?
	/// A taken completion is changing the text, which doesn't ask again by itself (`takeCompletion` does, after a folder).
	private var takingCompletion = false

	func handle(_ key: Layers.KeyPress) -> Bool {
		if let action = completionMenu.action(for: key, composing: hasMarkedText()) {
			switch action {
			case .move(let step):
				completionMenu.move(step)
				announceHighlighted()
			case .take: takeCompletion(completionMenu.highlighted)
			case .close: completionMenu.close()
			}
			return true
		}
		guard ComposerKeys.sends(key, enterSends: enterSends, marked: hasMarkedText()) else { return false }
		completionMenu.close()
		onSend?()
		return true
	}

	override func keyDown(with event: NSEvent) {
		if !handle(Layers.KeyPress(event)) { super.keyDown(with: event) }
	}

	/// The prompt changed: the menu asks for the word at the caret, if any.
	func promptChanged() {
		guard !takingCompletion else { return }
		completionMenu.textChanged(string, caret: selectedRange().location, composing: hasMarkedText())
	}

	/// The caret moved without the text changing: the menu closes once the caret leaves its word.
	func caretMoved() {
		let now = selectedRange().length == 0 ? PromptCompletionContext(text: string, caret: selectedRange().location) : nil
		completionMenu.caretMoved(into: now)
	}

	/// The prompt was replaced from outside (sent by its button, a draft restored), which tells no delegate: the menu's
	/// word is gone with it.
	func replacePrompt(with text: String) {
		string = text
		completionMenu.close()
	}

	/// Writes row `index` in place of the word it completes.
	func takeCompletion(_ index: Int) {
		guard let context = completionMenu.context, completionMenu.rows.indices.contains(index) else { return }
		let row = completionMenu.rows[index]
		let caret = selectedRange().location
		completionMenu.close()
		guard caret >= context.start else { return }
		takingCompletion = true
		insertText(context.replacement(row), replacementRange: NSRange(location: context.start, length: caret - context.start))
		takingCompletion = false
		// A folder goes on into it: its paths are what comes next.
		if row.isFolder { promptChanged() }
	}

	override func resignFirstResponder() -> Bool {
		let resigned = super.resignFirstResponder()
		if resigned { completionMenu.close() }
		return resigned
	}

	override func viewWillMove(toWindow newWindow: NSWindow?) {
		if newWindow == nil { completionMenu.close() }
		NotificationCenter.default.removeObserver(self, name: NSWindow.didResizeNotification, object: nil)
		NotificationCenter.default.removeObserver(self, name: NSView.boundsDidChangeNotification, object: nil)
		super.viewWillMove(toWindow: newWindow)
	}

	/// The menu follows its word when the prompt scrolls or the window resizes; a child window only follows a move.
	override func viewDidMoveToWindow() {
		super.viewDidMoveToWindow()
		guard let window else { return }
		let center = NotificationCenter.default
		center.addObserver(self, selector: #selector(placeCompletions), name: NSWindow.didResizeNotification, object: window)
		if let clip = enclosingScrollView?.contentView {
			center.addObserver(self, selector: #selector(placeCompletions), name: NSView.boundsDidChangeNotification, object: clip)
		}
	}

	override init(frame: NSRect, textContainer: NSTextContainer?) {
		super.init(frame: frame, textContainer: textContainer)
		completionMenu.onChange = { [weak self] in self?.showCompletions() }
	}

	override init(frame: NSRect) {
		super.init(frame: frame)
		completionMenu.onChange = { [weak self] in self?.showCompletions() }
	}

	required init?(coder: NSCoder) { fatalError("not coded") }

	/// Shows the menu at its word's trigger, or hides it.
	private func showCompletions() {
		placeCompletions()
		if completionMenu.isOpen { announceHighlighted() }
	}

	@objc private func placeCompletions() {
		guard completionMenu.isOpen, let context = completionMenu.context, let window else {
			completionPanel?.hide()
			return
		}
		let panel = completionPanel ?? PromptCompletionPanel(model: completionMenu) { [weak self] in self?.takeCompletion($0) }
		completionPanel = panel
		let trigger = NSRange(location: max(context.start - 1, 0), length: 0)
		panel.show(over: window, at: firstRect(forCharacterRange: trigger, actualRange: nil), rows: completionMenu.rows)
	}

	/// VoiceOver reads the highlighted row as it changes, as it would a menu's; the keys stay in the prompt.
	private func announceHighlighted() {
		guard completionMenu.rows.indices.contains(completionMenu.highlighted) else { return }
		NSAccessibility.post(
			element: self, notification: .announcementRequested,
			userInfo: [.announcement: PromptCompletionMenuView.spoken(completionMenu.rows[completionMenu.highlighted]),
				.priority: NSAccessibilityPriorityLevel.high.rawValue])
	}
}
