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

	@Binding var text: String
	/// Which draft the text is, whose undo history and cursor the Neovim editor keeps between runs.
	let draftKey: String?
	/// Which agent `/` and `@` complete for, in the Neovim editor; none completes nothing.
	let completion: ComposerCompletion?
	let settings: ComposerSettings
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
		switch settings.editor {
		case .plain:
			plain
		case .neovim:
			NeovimComposer(
				text: $text, draftKey: draftKey, completion: completion, spellFile: settings.spellFile, onSend: onSend,
				identifier: identifier, focus: focus, background: Self.fill, spec: neovimSpec
			) { plain }
		}
	}

	private var plain: PlainComposer {
		PlainComposer(
			text: $text, enterSends: settings.enterSends, onSend: onSend, identifier: identifier, label: label, focus: focus)
	}
}

/// AppKit's plain multi-line editor.
struct PlainComposer: NSViewRepresentable {
	@Binding var text: String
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
		return scroll
	}
	func updateNSView(_ scroll: NSScrollView, context: Context) {
		context.coordinator.parent = self
		guard let editor = scroll.documentView as? ComposerTextView else { return }
		if editor.string != text, !editor.hasMarkedText() { editor.string = text }
		editor.enterSends = enterSends
		editor.onSend = onSend
	}
	@MainActor final class Coordinator: NSObject, NSTextViewDelegate {
		var parent: PlainComposer
		init(_ parent: PlainComposer) { self.parent = parent }
		func textDidChange(_ notification: Notification) {
			guard let editor = notification.object as? NSTextView else { return }
			parent.text = editor.string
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

	/// Sends on a send chord while the editor has the focus; any other key is left to the caller.
	func handle(_ key: Layers.KeyPress) -> Bool {
		guard isFocused, let editor else { return false }
		return editor.send(key)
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
	/// Sends if `key` is a send chord; false leaves the key to the caller.
	func send(_ key: Layers.KeyPress) -> Bool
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

/// AppKit's plain multi-line editor, sending on `ComposerKeys`' chords.
final class ComposerTextView: NSTextView, ComposerEditor {
	var keepsEscape: Bool { hasMarkedText() }
	var enterSends = false
	var onSend: (() -> Void)?
	func send(_ key: Layers.KeyPress) -> Bool {
		guard ComposerKeys.sends(key, enterSends: enterSends, marked: hasMarkedText()) else { return false }
		onSend?()
		return true
	}

	override func keyDown(with event: NSEvent) {
		if !send(Layers.KeyPress(event)) { super.keyDown(with: event) }
	}
}
