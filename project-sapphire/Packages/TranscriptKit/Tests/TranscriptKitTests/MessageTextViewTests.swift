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
		#expect(MessageCopy.plain(text.attributedString()) == "Before\n\nA\tB\n1\t2\n\nAfter")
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

	@Test func aMeasurementAtAnotherWidthDoesntLeaveTheTextLaidOutThere() throws {
		let shown = Shown(String(repeating: "word ", count: 60), width: 400)
		defer { shown.close() }
		let text = shown.text
		text.layoutSubtreeIfNeeded()
		let width = text.bounds.width
		_ = text.fittingSize(width: MessageTextView.unboundedWidth)
		text.layoutSubtreeIfNeeded()
		#expect(text.textContainer?.size.width == width, "drawn at its own width, not the ideal size's")
		#expect(text.fittingSize(width: .infinity).height == text.fittingSize(width: MessageTextView.unboundedWidth).height)
		#expect(text.fittingSize(width: 0).height > 0)
	}

	@Test func itStaysOnTextKit2() {
		let shown = Shown(MessageAttributedTextTests.markdown, width: 400)
		defer { shown.close() }
		shown.text.layoutSubtreeIfNeeded()
		// Anything that touches `layoutManager` switches the view to TextKit 1, where nothing here measures or draws.
		#expect(shown.text.textLayoutManager != nil)
	}

	@Test func aCodeBlocksFillAndAQuotesEdgeAreDrawn() throws {
		let view = MessageTextView()
		view.frame = NSRect(x: 0, y: 0, width: 300, height: 200)
		let style = MessageAttributedText.Style(TranscriptTheme(), drawsDiagrams: false)
		view.show(
			MessageAttributedText.build(MarkdownDocument("```\nlet a = 1\n```\n\n> quoted").blocks, style: style),
			attachmentEnvironment: { $0 }, codeBlockFill: .systemRed, border: .systemRed, quoteEdge: .systemGreen, keepingTheSame: false)
		view.frame.size = view.fittingSize(width: 300)
		view.layoutSubtreeIfNeeded()
		let bitmap = try #require(view.bitmapImageRepForCachingDisplay(in: view.bounds))
		view.cacheDisplay(in: view.bounds, to: bitmap)
		func colour(atX x: CGFloat, y: CGFloat) -> NSColor? {
			// The bitmap's rows run top down, as the (flipped) view's do; it may be at twice the points.
			let scale = CGFloat(bitmap.pixelsWide) / view.bounds.width
			return bitmap.colorAt(x: Int(x * scale), y: Int(y * scale))?.usingColorSpace(.sRGB)
		}
		let fill = try #require(colour(atX: 280, y: 4))
		#expect(fill.redComponent > 0.6 && fill.greenComponent < 0.5, "the code block's fill, beside its code: \(fill)")
		let quote = (view.string as NSString).range(of: "quoted")
		let quoteY = view.fittingSize(width: 300).height - 8
		let edge = try #require(colour(atX: 1, y: quoteY))
		#expect(edge.greenComponent > 0.5 && edge.redComponent < 0.5, "the quote's edge: \(edge), quote at \(quote)")
		#expect(view.textLayoutManager != nil, "still on TextKit 2 after drawing")
	}

	@Test func aMessageFollowsTheAppearance() throws {
		let shown = Shown("Some text", width: 400)
		defer { shown.close() }
		func drawn(_ name: NSAppearance.Name) throws -> CGFloat {
			shown.window.appearance = NSAppearance(named: name)
			shown.host.layoutSubtreeIfNeeded()
			let colour = try #require(shown.text.textStorage?.attribute(.foregroundColor, at: 0, effectiveRange: nil) as? NSColor)
			var brightness: CGFloat = 0
			NSAppearance(named: name)!.performAsCurrentDrawingAppearance {
				brightness = colour.usingColorSpace(.sRGB)?.brightnessComponent ?? -1
			}
			return brightness
		}
		#expect(try drawn(.aqua) < 0.3, "dark text in Light")
		#expect(try drawn(.darkAqua) > 0.7, "light text in Dark")
	}

	@Test func aSelectedLinkKeepsItsColourInDark() throws {
		let shown = Shown("[linklinklinklink](https://example.com)", width: 300)
		defer { shown.close() }
		shown.window.appearance = NSAppearance(named: .darkAqua)
		shown.host.layoutSubtreeIfNeeded()
		let text = shown.text
		text.setSelectedRange(NSRange(location: 0, length: (text.string as NSString).length))
		text.layoutSubtreeIfNeeded()
		let bitmap = try #require(text.bitmapImageRepForCachingDisplay(in: text.bounds))
		text.cacheDisplay(in: text.bounds, to: bitmap)
		var blue = 0
		for x in 0..<bitmap.pixelsWide {
			for y in 0..<bitmap.pixelsHigh {
				if let c = bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB), c.blueComponent - c.redComponent > 0.4 { blue += 1 }
			}
		}
		#expect(blue > 20, "the link drawn in its own colour, not the selected text's white")
	}

	@Test func draggingASelectionOutWritesWhatACopyDoes() throws {
		let shown = Shown("Some **bold** text\n\nand more", width: 400)
		defer { shown.close() }
		let text = shown.text
		text.setSelectedRange(NSRange(location: 0, length: (text.string as NSString).length))
		let pasteboard = NSPasteboard.withUniqueName()
		defer { pasteboard.releaseGlobally() }
		#expect(text.writeSelection(to: pasteboard, types: text.writablePasteboardTypes))
		#expect(pasteboard.string(forType: .string) == "Some bold text\n\nand more")
		let rtf = try #require(pasteboard.data(forType: .rtf))
		let rich = try NSAttributedString(data: rtf, options: [.documentType: NSAttributedString.DocumentType.rtf], documentAttributes: nil)
		var coloured = false
		rich.enumerateAttribute(.foregroundColor, in: NSRange(location: 0, length: rich.length)) { value, _, _ in
			if let colour = value as? NSColor, colour.usingColorSpace(.sRGB) != NSColor.black.usingColorSpace(.sRGB) { coloured = true }
		}
		#expect(!coloured)
		#expect(text.textLayoutManager != nil, "still on TextKit 2 after a selection is written out")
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
		 "Intro text\n\n- one\n- two\n\n```\nlet a = 1\n```\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\nDone.",
		 // The table kept, with its attachment from before.
		 "Intro text\n\n- one\n- two\n\n```\nlet a = 1\n```\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\nDone. And more."],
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
			// A kept table is the attachment from before, the same by what it shows (`MessageTextView.same`).
			#expect(MessageTextView.alike(view.attributedString(), built), "after \(step.debugDescription)")
		}
	}

	@Test func withoutAttachmentsItEndsEqualToBuiltFromScratch() {
		// `alike` compares attachments by what they show; without any, the update must give the very same string.
		let style = MessageAttributedText.Style(TranscriptTheme(), drawsDiagrams: false)
		let view = MessageTextView()
		var keeping = false
		for step in ["Intro", "Intro text\n\n- one", "Intro text\n\n- one\n- two\n\n```\nlet a", "Intro text\n\n- one\n- two\n\n```\nlet a = 1\n```\n\nDone."] {
			let built = MessageAttributedText.build(MarkdownDocument(step).blocks, style: style)
			view.show(built, attachmentEnvironment: { $0 }, codeBlockFill: .gray, border: .gray, quoteEdge: .gray, keepingTheSame: keeping)
			keeping = true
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
