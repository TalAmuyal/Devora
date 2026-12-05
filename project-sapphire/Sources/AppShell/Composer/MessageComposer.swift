import AppKit
import Layers
import SwiftUI

/// Where the user writes a message to an agent: the agent chat's prompt, and any other place that takes the same editor. Its interface (the text,
/// sending, focus and the keys the layer routes to it) is what an embedded editor (Neovim, as the prompt editor) is
/// to implement: it replaces the view inside, and every composer gets it with no change of its own.
///
/// The caller owns the rest: what the text is kept as (the chat's draft), the buttons around it, and its size.
struct MessageComposer: NSViewRepresentable {
	@Binding var text: String
	/// Whether an unmodified Return sends (`agent.enter-sends`).
	let enterSends: Bool
	let onSend: () -> Void
	/// What UI tests and accessibility find it by.
	let identifier: String
	/// What accessibility reads it as; none leaves it to AppKit.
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
		editor.backgroundColor = .textBackgroundColor
		editor.autoresizingMask = [.width]
		editor.isVerticallyResizable = true
		editor.isHorizontallyResizable = false
		editor.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
		editor.textContainer?.containerSize = NSSize(width: 0, height: CGFloat.greatestFiniteMagnitude)
		editor.textContainer?.widthTracksTextView = true
		editor.delegate = context.coordinator
		editor.setAccessibilityIdentifier(identifier)
		if let label { editor.setAccessibilityLabel(label) }
		scroll.documentView = editor
		focus.attach(editor)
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
		var parent: MessageComposer
		init(_ parent: MessageComposer) { self.parent = parent }
		func textDidChange(_ notification: Notification) {
			guard let editor = notification.object as? NSTextView else { return }
			parent.text = editor.string
		}
	}
}

/// A composer's focus, for its owner and its layer: focusing it, whether it has the focus, and the keys the layer
/// hands it first, since AppKit takes Control+Return as a context menu before the editor's `keyDown`.
@MainActor final class ComposerFocus {
	private weak var editor: ComposerTextView?
	/// Called once the editor is in place, on the main actor's next turn.
	var onReady: (() -> Void)?

	var isFocused: Bool {
		guard let editor else { return false }
		return editor.window?.firstResponder === editor
	}

	func focus() {
		if let editor { editor.window?.makeFirstResponder(editor) }
	}

	/// Whether the editor is in place (its view is shown).
	var isAttached: Bool { editor != nil }

	/// Whether an input method is composing in it, which owns Return and Escape until it ends.
	var isComposing: Bool { editor?.hasMarkedText() == true }

	/// Sends on a send chord while the editor has the focus; any other key is left to the caller.
	func handle(_ key: Layers.KeyPress) -> Bool {
		guard isFocused, let editor else { return false }
		return editor.send(key)
	}

	fileprivate func attach(_ editor: ComposerTextView) {
		self.editor = editor
		Task { onReady?() }
	}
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
final class ComposerTextView: NSTextView {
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
