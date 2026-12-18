import AppKit
import SwiftUI
@testable import TranscriptKit
import Testing

/// The text view a message is drawn in: its size, its tables and links, offscreen.
@MainActor
struct MessageTextViewTests {
	final class Shown {
		let window: NSWindow
		let host: NSHostingView<AnyView>

		init(_ markdown: String, width: CGFloat, linkOpening: LinkOpening? = nil) {
			window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: width, height: 600), styleMask: [.titled], backing: .buffered, defer: false)
			window.isReleasedWhenClosed = false
			var view = AnyView(MessageText(blocks: MarkdownDocument(markdown).blocks, markdown: markdown).fixedSize(horizontal: false, vertical: true))
			if let linkOpening { view = AnyView(view.environment(\.linkOpening, linkOpening)) }
			host = NSHostingView(rootView: AnyView(view.frame(width: width, alignment: .topLeading)))
			host.frame = window.contentView!.bounds
			window.contentView!.addSubview(host)
			window.layoutIfNeeded()
			host.layoutSubtreeIfNeeded()
		}

		var text: MessageTextView {
			func find(_ view: NSView) -> MessageTextView? { (view as? MessageTextView) ?? view.subviews.lazy.compactMap(find).first }
			return find(host)!
		}

		func close() { window.close() }
	}

	@Test func aShortMessageIsAsWideAsItsTextAndALongOneWrapsToTheWidth() {
		let short = Shown("Hi", width: 400)
		defer { short.close() }
		let shortSize = short.text.fittingSize(width: 400)
		#expect(shortSize.width < 40, "a bubble hugs a short message")

		let long = Shown(String(repeating: "word ", count: 200), width: 400)
		defer { long.close() }
		let longSize = long.text.fittingSize(width: 400)
		#expect(longSize.width <= 400 && longSize.width > 380)
		#expect(longSize.height > shortSize.height * 5)
		#expect(long.text.fittingSize(width: 200).height > longSize.height * 1.5, "narrower is taller")
	}

	@Test func aCodeBlockSpansTheWidthAndHasRoomForItsFillAtTheEnds() {
		let shown = Shown("```\nlet a = 1\n```", width: 400)
		defer { shown.close() }
		let size = shown.text.fittingSize(width: 400)
		#expect(size.width == 400, "the fill spans the message, not its code")
		let line = NSLayoutManager().defaultLineHeight(for: MessageAttributedText.Style.code)
		#expect(size.height >= floor(line) + 2 * MessageAttributedText.codePadding, "its padding above and below")
		#expect(shown.text.fittingSize(width: MessageTextView.unboundedWidth).width < 200, "its ideal width is its code's")
	}

	@Test func aTableIsAViewInTheTextAtItsWidth() throws {
		let shown = Shown("Before\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\nAfter", width: 400)
		defer { shown.close() }
		let text = shown.text
		_ = text.fittingSize(width: 400)
		text.layoutSubtreeIfNeeded()
		func hosts(_ view: NSView) -> [NSView] { (view is NSHostingView<AnyView> ? [view] : []) + view.subviews.flatMap(hosts) }
		let table = try #require(hosts(text).first { $0.frame.height > 20 })
		#expect(table.frame.width > 300, "as wide as the text, not its cells")
		let after = (text.string as NSString).range(of: "After")
		#expect(MessageCopy.plain(text.attributedString()) == "Before\nA\tB\n1\t2\nAfter")
		#expect(after.location != NSNotFound)
	}

	@Test func aLinkOpensOnlyThroughTheTranscriptsRule() {
		var opened: [URL] = []
		let shown = Shown("See [it](https://example.com/a) and [that](file:///etc/hosts).", width: 400, linkOpening: LinkOpening { opened.append($0) })
		defer { shown.close() }
		let text = shown.text
		#expect(text.delegate?.textView?(text, clickedOnLink: URL(string: "https://example.com/a")!, at: 4) == true)
		#expect(text.delegate?.textView?(text, clickedOnLink: URL(string: "file:///etc/hosts")!, at: 15) == true, "taken, not opened")
		#expect(opened == [URL(string: "https://example.com/a")!])
	}

	@Test func itNeverTakesTheKeyFocus() {
		let shown = Shown("Select me", width: 400)
		defer { shown.close() }
		#expect(!shown.text.acceptsFirstResponder)
		shown.window.makeFirstResponder(shown.text)
		#expect(shown.window.firstResponder !== shown.text)
	}
}

/// A message built again keeps what didn't change and replaces the rest, and ends exactly as built from scratch.
@MainActor
struct MessageTextIncrementalTests {
	@Test(arguments: [
		// A reply streaming: a paragraph growing, a list gaining an item (its old last item's spacing changes), a code
		// block growing, a table arriving, and text after it.
		["Intro", "Intro text", "Intro text\n\n- one", "Intro text\n\n- one\n- two", "Intro text\n\n- one\n- two\n\n```\nlet a",
		 "Intro text\n\n- one\n- two\n\n```\nlet a = 1\n```", "Intro text\n\n- one\n- two\n\n```\nlet a = 1\n```\n\n| A | B |\n|---|---|\n| 1 | 2 |",
		 "Intro text\n\n- one\n- two\n\n```\nlet a = 1\n```\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\nDone."],
		// A message edited in the middle and shortened.
		["# Title\n\nFirst.\n\nSecond.", "# Title\n\nChanged.\n\nSecond.", "# Title"],
	])
	func itEndsAsBuiltFromScratch(steps: [String]) {
		let style = MessageAttributedText.Style(TranscriptTheme(), drawsDiagrams: false)
		let view = MessageTextView()
		var previous: NSAttributedString?
		for step in steps {
			let built = MessageAttributedText.build(MarkdownDocument(step).blocks, style: style)
			view.show(built, attachmentEnvironment: { $0 }, codeBlockFill: .gray, border: .gray, quoteEdge: .gray, keepingTheSame: previous != nil)
			previous = built
			#expect(view.attributedString().isEqual(to: built), "after \(step.debugDescription)")
		}
	}

	@Test func whatsKeptIsWholeParagraphsUpToTheFirstChange() {
		let style = MessageAttributedText.Style(TranscriptTheme(), drawsDiagrams: false)
		let old = MessageAttributedText.build(MarkdownDocument("One.\n\nTwo.\n\nThree").blocks, style: style)
		let new = MessageAttributedText.build(MarkdownDocument("One.\n\nTwo.\n\nThree more").blocks, style: style)
		#expect(MessageTextView.sameParagraphs(old, new) == ("One.\nTwo.\n" as NSString).length)
	}
}
