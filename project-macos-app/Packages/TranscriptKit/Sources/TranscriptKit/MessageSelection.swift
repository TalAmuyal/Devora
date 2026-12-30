import AppKit

/// The one message text selected in, across the transcript and the inbox, and Command+C for it.
///
/// A message's text view never takes the key focus (`MessageTextView`), so Command+C goes to whatever has it: the
/// composer, or nothing. It copies the message's selection unless what has the focus copies something of its own: a
/// composer with a selection of its own, or a view with its own Copy (a terminal).
///
/// Its key monitor is its own, not the app's layer router's, which TranscriptKit can't see. It takes only Command+C, with
/// no other modifier, in the selection's own window, and only when the focus has nothing of its own to copy; every
/// other key passes through it untouched. Edit ▸ Copy, chosen with the pointer, goes to the focus as always, so it
/// doesn't copy a message's selection: the key and the message's menu do.
@MainActor
enum MessageSelection {
	private(set) static weak var current: MessageTextView?
	private static var monitor: Any?

	/// `view` has a selection now: any other message's goes, and so does the composer's, so that Command+C has one
	/// selection to copy.
	static func began(in view: MessageTextView) {
		if let current, current !== view { current.clearSelection() }
		current = view
		if let editor = view.window?.firstResponder as? NSTextView, !(editor is MessageTextView), editor.selectedRange().length > 0 {
			editor.setSelectedRange(NSRange(location: NSMaxRange(editor.selectedRange()), length: 0))
		}
		watchCommandC()
	}

	static func ended(in view: MessageTextView) {
		if current === view { current = nil }
	}

	private static func watchCommandC() {
		guard monitor == nil else { return }
		monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { event in
			MainActor.assumeIsolated { copies(event) } ? nil : event
		}
	}

	/// Whether `event` is a Command+C this copies, and copies if so.
	static func copies(_ event: NSEvent) -> Bool {
		guard event.modifierFlags.intersection(.deviceIndependentFlagsMask) == .command,
			event.charactersIgnoringModifiers == "c",
			let view = current, let window = view.window, event.window === window,
			view.selectedRange().length > 0, !copiesItsOwn(window.firstResponder)
		else { return false }
		view.copySelection()
		return true
	}

	/// Whether the focus copies something of its own: a text with a selection, or a view with a Copy of its own.
	static func copiesItsOwn(_ responder: NSResponder?) -> Bool {
		if let text = responder as? NSTextView { return text.selectedRange().length > 0 }
		return responder?.responds(to: #selector(NSText.copy(_:))) == true
	}
}
