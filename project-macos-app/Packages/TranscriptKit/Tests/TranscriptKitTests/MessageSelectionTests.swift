import AppKit
import SwiftUI
@testable import TranscriptKit
import Testing

/// One message selected in at a time, Command+C for it, and its menu, with two messages and a composer in a window.
@MainActor
@Suite(.serialized)
struct MessageSelectionTests {
	@MainActor
	final class Shown {
		let window: NSWindow
		let composer = NSTextView(frame: NSRect(x: 0, y: 0, width: 400, height: 40))
		let pasteboard = NSPasteboard.withUniqueName()
		var messages: [MessageTextView] = []

		init(_ markdowns: [String]) {
			window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 400, height: 400), styleMask: [.titled], backing: .buffered, defer: false)
			window.isReleasedWhenClosed = false
			let copy = CodeCopy(pasteboard: { [pasteboard] in pasteboard }, wait: { _ in })
			var y: CGFloat = 60
			for markdown in markdowns {
				let host = NSHostingView(rootView: MessageText(blocks: MarkdownDocument(markdown).blocks, markdown: markdown)
					.environment(\.codeCopy, copy).frame(width: 400, alignment: .leading))
				host.frame = NSRect(x: 0, y: y, width: 400, height: 100)
				window.contentView!.addSubview(host)
				y += 110
			}
			composer.string = "my draft"
			window.contentView!.addSubview(composer)
			window.layoutIfNeeded()
			func find(_ view: NSView) -> [MessageTextView] { ((view as? MessageTextView).map { [$0] } ?? []) + view.subviews.flatMap(find) }
			messages = find(window.contentView!)
			window.makeFirstResponder(composer)
		}

		/// Selects as a drag does: through the text view's own selection, which tells its delegate.
		func select(_ range: NSRange, in message: MessageTextView) {
			message.setSelectedRange(range)
		}

		func commandC() -> Bool {
			let event = NSEvent.keyEvent(
				with: .keyDown, location: .zero, modifierFlags: .command, timestamp: 0, windowNumber: window.windowNumber, context: nil,
				characters: "c", charactersIgnoringModifiers: "c", isARepeat: false, keyCode: 8)!
			return MessageSelection.copies(event)
		}

		func close() {
			window.close()
			pasteboard.releaseGlobally()
		}
	}

	@Test func startingASelectionInOneMessageClearsTheOthersAndTheComposers() {
		let shown = Shown(["First message here.", "Second message here."])
		defer { shown.close() }
		shown.composer.setSelectedRange(NSRange(location: 0, length: 2))
		shown.select(NSRange(location: 0, length: 5), in: shown.messages[0])
		#expect(MessageSelection.current === shown.messages[0])
		#expect(shown.composer.selectedRange() == NSRange(location: 2, length: 0), "the composer keeps its cursor, not its selection")
		shown.select(NSRange(location: 0, length: 6), in: shown.messages[1])
		#expect(shown.messages[0].selectedRange().length == 0)
		#expect(MessageSelection.current === shown.messages[1])
	}

	@Test func commandCCopiesTheMessagesSelectionUnlessTheComposerHasOneOfItsOwn() {
		let shown = Shown(["- one\n- two", "Other."])
		defer { shown.close() }
		shown.select(NSRange(location: 0, length: (shown.messages[0].string as NSString).length), in: shown.messages[0])
		#expect(shown.commandC())
		#expect(shown.pasteboard.string(forType: .string) == "•\tone\n•\ttwo")
		#expect(shown.pasteboard.data(forType: .rtf) != nil)

		shown.pasteboard.clearContents()
		shown.composer.setSelectedRange(NSRange(location: 0, length: 2))
		#expect(!shown.commandC(), "the composer's own selection wins")
		#expect(shown.pasteboard.string(forType: .string) == nil)
	}

	@Test func theMenuCopiesTheSelectionOrTheWholeMessageAsMarkdown() throws {
		let shown = Shown(["Some **bold** text."])
		defer { shown.close() }
		let message = shown.messages[0]
		let menu = try #require(message.menu(for: NSEvent()))
		#expect(menu.items.map(\.title) == ["Copy", "Copy Message as Markdown"])
		#expect(!menu.items[0].isEnabled, "nothing selected")
		_ = menu.items[1].target?.perform(menu.items[1].action)
		#expect(shown.pasteboard.string(forType: .string) == "Some **bold** text.")

		shown.select(NSRange(location: 5, length: 4), in: message)
		let selected = try #require(message.menu(for: NSEvent()))
		#expect(selected.items[0].isEnabled)
		_ = selected.items[0].target?.perform(selected.items[0].action)
		#expect(shown.pasteboard.string(forType: .string) == "bold")
	}
}
