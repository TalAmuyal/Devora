import AppKit
import SwiftUI

/// A message's Markdown as one attributed string, which one text view draws (`MessageTextView`), so that a selection
/// runs across the whole message, its paragraphs, lists and code included (ADR-014).
///
/// One SwiftUI `Text` per run of prose would have let a drag cross paragraphs with less machinery, but SwiftUI's `Text`
/// ignores hanging indents and paragraph spacing, which lists and the space between blocks need, and a selection would
/// still stop at every code block, table and quote.
///
/// Line breaks inside a block are line separators (U+2028), not newlines, so that a code block or a paragraph with a hard
/// break stays one paragraph, with the spacing of one block; `MessageCopy` turns them back into newlines.
enum MessageAttributedText {
	/// The fonts and colours a message is drawn in: the transcript theme's, resolved for AppKit.
	struct Style {
		var text: NSColor
		var heading: NSColor
		var link: NSColor
		var inlineCode: NSColor
		var quoteEdge: NSColor
		var underlinesLinks: Bool
		/// Whether a Mermaid block is a diagram (the transcript's, once it can draw them) or shows its source as code.
		var drawsDiagrams: Bool

		/// Looked up once per message: a lookup per run made a long reply's text slow to build.
		let bodyFont = Style.body
		let codeFont = Style.code
		let inlineCodeFont = Style.inlineCode
		let headingFonts = [Style.heading(1), Style.heading(2), Style.heading(3)]

		func headingFont(_ level: Int) -> NSFont { headingFonts[min(max(level, 1), 3) - 1] }

		init(_ theme: TranscriptTheme, drawsDiagrams: Bool) {
			self.drawsDiagrams = drawsDiagrams
			text = NSColor(theme.text)
			heading = NSColor(theme.heading)
			link = NSColor(theme.link)
			inlineCode = NSColor(theme.inlineCode)
			quoteEdge = NSColor(theme.quoteEdge)
			underlinesLinks = theme.underlinesLinks
		}

		/// SwiftUI's own text styles on macOS, which the transcript's Markdown was drawn in.
		static var body: NSFont { NSFont.preferredFont(forTextStyle: .body) }
		static var code: NSFont { NSFont.monospacedSystemFont(ofSize: NSFont.preferredFont(forTextStyle: .callout).pointSize, weight: .regular) }
		static var inlineCode: NSFont { NSFont.monospacedSystemFont(ofSize: body.pointSize, weight: .regular) }

		static func heading(_ level: Int) -> NSFont {
			switch level {
			case ...1: NSFont.preferredFont(forTextStyle: .title2)
			case 2: NSFont.preferredFont(forTextStyle: .title3)
			default: NSFont.preferredFont(forTextStyle: .headline)
			}
		}
	}

	/// The space between blocks, and between a list's items.
	static let blockSpacing: CGFloat = 6
	static let itemSpacing: CGFloat = 3
	/// A list's marker and its text, and a quote's edge and its text.
	static let markerGap: CGFloat = 6
	static let quoteIndent: CGFloat = 11
	/// The space inside a code block's fill, around its text.
	static let codePadding: CGFloat = 8
	static let lineSeparator = "\u{2028}"
	/// A horizontal rule: its line, and the room above and below it.
	static let ruleHeight: CGFloat = 5

	static func build(_ blocks: [MarkdownBlock], style: Style) -> NSAttributedString {
		let result = NSMutableAttributedString()
		append(blocks, to: result, context: Context(style: style))
		// The last block's newline would leave an empty line under the message.
		if result.mutableString.hasSuffix("\n") { result.deleteCharacters(in: NSRange(location: result.length - 1, length: 1)) }
		return result
	}

	/// Where a block sits: its indent from lists and quotes, how deep in quotes, and its colour there.
	private struct Context {
		var style: Style
		var indent: CGFloat = 0
		var quoteDepth = 0
		var listDepth = 0
		var secondary = false

		var textColor: NSColor { secondary ? style.text.withAlphaComponent(style.text.alphaComponent * 0.6) : style.text }
	}

	/// `marksEnds`: a copy gives a blank line between these blocks; not between a list item's own, which would split a
	/// tight list (an item's text and its nested list).
	private static func append(
		_ blocks: [MarkdownBlock], to result: NSMutableAttributedString, context: Context, spacing: CGFloat = blockSpacing,
		marksEnds: Bool = true
	) {
		for (index, block) in blocks.enumerated() {
			let last = index == blocks.count - 1
			append(block, to: result, context: context, spacingAfter: last ? spacing : blockSpacing)
			// A block followed by another, at its level: a copy gives a blank line between them, as the space drawn
			// between them (not between a list's items, whose list marks its own end).
			if marksEnds, !last, result.length > 0 {
				result.addAttribute(.messageBlockEnd, value: true, range: NSRange(location: result.length - 1, length: 1))
			}
		}
	}

	private static func paragraphStyle(_ context: Context, first: CGFloat? = nil, after: CGFloat) -> NSMutableParagraphStyle {
		let style = NSMutableParagraphStyle()
		style.firstLineHeadIndent = first ?? context.indent
		style.headIndent = context.indent
		style.paragraphSpacing = after
		return style
	}

	private static func append(_ block: MarkdownBlock, to result: NSMutableAttributedString, context: Context, spacingAfter: CGFloat) {
		var attributes: [NSAttributedString.Key: Any] = [:]
		if context.quoteDepth > 0 { attributes[.messageQuoteDepth] = context.quoteDepth }
		switch block {
		case .heading(let level, let runs):
			let color = context.secondary ? context.textColor : context.style.heading
			result.append(inline(runs, font: context.style.headingFont(level), color: color, style: context.style, extra: attributes))
			result.append(newline(paragraphStyle(context, after: spacingAfter), attributes, font: context.style.bodyFont))
			apply(paragraphStyle(context, after: spacingAfter), toParagraphEndingAt: result)
		case .paragraph(let runs):
			result.append(inline(runs, font: context.style.bodyFont, color: context.textColor, style: context.style, extra: attributes))
			result.append(newline(paragraphStyle(context, after: spacingAfter), attributes, font: context.style.bodyFont))
			apply(paragraphStyle(context, after: spacingAfter), toParagraphEndingAt: result)
		case .list(let start, let items):
			let markers = items.indices.map { index in start.map { "\($0 + index)." } ?? "•" }
			let markerWidth = markers.map { ($0 as NSString).size(withAttributes: [.font: context.style.bodyFont]).width }.max() ?? 0
			let textIndent = context.indent + ceil(markerWidth) + markerGap
			for (index, item) in items.enumerated() {
				var inner = context
				inner.indent = textIndent
				inner.listDepth += 1
				let itemStart = result.length
				let markerAttributes = attributes.merging([
					.font: context.style.bodyFont, .foregroundColor: context.textColor, .messageListDepth: inner.listDepth,
				]) { $1 }
				let after = index == items.count - 1 ? spacingAfter : itemSpacing
				let blocks = item.isEmpty ? [MarkdownBlock.paragraph([])] : item
				switch blocks[0] {
				case .paragraph, .heading:
					// The item's first block shares the marker's line; its other blocks follow, indented.
					result.append(NSAttributedString(string: markers[index] + "\t", attributes: markerAttributes))
				default:
					// A code block, a table or a nested list can't share a line with it: the marker has a line of its own.
					result.append(NSAttributedString(string: markers[index], attributes: markerAttributes))
					result.append(newline(paragraphStyle(context, after: itemSpacing), attributes, font: context.style.bodyFont))
					apply(paragraphStyle(context, after: itemSpacing), toParagraphEndingAt: result)
					append(blocks, to: result, context: inner, spacing: after, marksEnds: false)
					continue
				}
				append(blocks, to: result, context: inner, spacing: after, marksEnds: false)
				let firstEnd = result.mutableString.range(of: "\n", range: NSRange(location: itemStart, length: result.length - itemStart)).location
				let first = NSRange(location: itemStart, length: (firstEnd == NSNotFound ? result.length : firstEnd + 1) - itemStart)
				if let existing = result.attribute(.paragraphStyle, at: max(first.upperBound - 1, itemStart), effectiveRange: nil) as? NSParagraphStyle,
					let style = existing.mutableCopy() as? NSMutableParagraphStyle {
					style.firstLineHeadIndent = context.indent
					style.tabStops = [NSTextTab(textAlignment: .left, location: textIndent)]
					style.defaultTabInterval = textIndent
					result.addAttribute(.paragraphStyle, value: style, range: first)
				}
			}
		case .code(let language, let text) where context.style.drawsDiagrams && language?.lowercased() == "mermaid":
			result.append(attachment(.diagram(text), context: context, after: spacingAfter, attributes))
		case .code(_, let text):
			let style = paragraphStyle(context, first: context.indent + codePadding, after: spacingAfter + codePadding)
			style.headIndent = context.indent + codePadding
			style.tailIndent = -codePadding
			style.paragraphSpacingBefore = codePadding
			let body = text.replacingOccurrences(of: "\n", with: lineSeparator)
			result.append(NSAttributedString(string: body + "\n", attributes: attributes.merging([
				.font: context.style.codeFont, .foregroundColor: context.textColor, .paragraphStyle: style, .messageCodeBlock: text,
			]) { $1 }))
		case .table(let alignments, let header, let rows):
			result.append(attachment(.table(alignments: alignments, header: header, rows: rows), context: context, after: spacingAfter, attributes))
		case .quote(let blocks):
			var inner = context
			inner.indent += quoteIndent
			inner.quoteDepth += 1
			inner.secondary = true
			append(blocks, to: result, context: inner, spacing: spacingAfter)
		case .thematicBreak:
			result.append(attachment(.rule, context: context, after: spacingAfter, attributes))
		}
	}

	/// A newline ending a paragraph: it carries the paragraph's style, which TextKit reads from the paragraph's end.
	private static func newline(_ style: NSParagraphStyle, _ attributes: [NSAttributedString.Key: Any], font: NSFont) -> NSAttributedString {
		NSAttributedString(string: "\n", attributes: attributes.merging([.font: font, .paragraphStyle: style]) { $1 })
	}

	/// Gives the whole of the paragraph that ends the string `style`.
	private static func apply(_ style: NSParagraphStyle, toParagraphEndingAt result: NSMutableAttributedString) {
		let string = result.mutableString
		let end = result.length
		let previous = end >= 2 ? string.range(of: "\n", options: .backwards, range: NSRange(location: 0, length: end - 1)) : NSRange(location: NSNotFound, length: 0)
		let start = previous.location == NSNotFound ? 0 : previous.upperBound
		result.addAttribute(.paragraphStyle, value: style, range: NSRange(location: start, length: end - start))
	}

	private static func attachment(_ kind: MessageAttachment.Kind, context: Context, after: CGFloat, _ attributes: [NSAttributedString.Key: Any]) -> NSAttributedString {
		let string = NSMutableAttributedString(attachment: MessageAttachment(kind, secondary: context.secondary))
		string.append(NSAttributedString(string: "\n"))
		let style = paragraphStyle(context, after: after)
		if kind == .rule {
			// The rule's line is its own height, not a line of text's.
			style.minimumLineHeight = ruleHeight
			style.maximumLineHeight = ruleHeight
		}
		string.addAttributes(attributes.merging([.font: context.style.bodyFont, .paragraphStyle: style]) { $1 },
			range: NSRange(location: 0, length: string.length))
		return string
	}

	/// A block's inline runs: emphasis, strong, code, strikethrough and links, on `font` in `color`.
	static func inline(_ runs: [InlineRun], font: NSFont, color: NSColor, style: Style, extra: [NSAttributedString.Key: Any] = [:]) -> NSAttributedString {
		let result = NSMutableAttributedString()
		for run in runs {
			var runFont = run.style.contains(.code) ? style.inlineCodeFont : font
			var traits: NSFontDescriptor.SymbolicTraits = []
			if run.style.contains(.strong) { traits.insert(.bold) }
			if run.style.contains(.emphasis) { traits.insert(.italic) }
			if !traits.isEmpty {
				let descriptor = runFont.fontDescriptor.withSymbolicTraits(runFont.fontDescriptor.symbolicTraits.union(traits))
				runFont = NSFont(descriptor: descriptor, size: runFont.pointSize) ?? runFont
			}
			var attributes = extra
			attributes[.font] = runFont
			attributes[.foregroundColor] = color
			if run.style.contains(.code) { attributes[.backgroundColor] = style.inlineCode }
			if run.style.contains(.strikethrough) { attributes[.strikethroughStyle] = NSUnderlineStyle.single.rawValue }
			if let link = run.link {
				attributes[.link] = link
				attributes[.foregroundColor] = style.link
				if style.underlinesLinks { attributes[.underlineStyle] = NSUnderlineStyle.single.rawValue }
			}
			result.append(NSAttributedString(string: run.text.replacingOccurrences(of: "\n", with: lineSeparator), attributes: attributes))
		}
		return result
	}
}

extension NSAttributedString.Key {
	/// On a fenced code block's text: the block's code as written, what its copy button copies; its fill is drawn behind it.
	static let messageCodeBlock = NSAttributedString.Key("DevoraMessageCodeBlock")
	/// On a quote's text: how many quotes deep it is, one edge drawn for each.
	static let messageQuoteDepth = NSAttributedString.Key("DevoraMessageQuoteDepth")
	/// On the newline that ends a block followed by another: a copy adds a blank line there.
	static let messageBlockEnd = NSAttributedString.Key("DevoraMessageBlockEnd")
	/// On a list item's marker: how deep the list is, which a copy shows as a tab per level in front of it.
	static let messageListDepth = NSAttributedString.Key("DevoraMessageListDepth")
}

/// What a message shows in its text as a view of its own: a table, a drawn diagram, a horizontal rule.
final class MessageAttachment: NSTextAttachment {
	enum Kind: Equatable {
		case table(alignments: [TableAlignment], header: [[InlineRun]], rows: [[[InlineRun]]])
		case diagram(String)
		case rule
	}

	let kind: Kind
	/// In a quote, or a thinking row: drawn in the quieter colour.
	let secondary: Bool
	/// Puts its view in its message's SwiftUI environment (theme, diagrams, link opening); set by the text view.
	var environment: ((AnyView) -> AnyView)?
	/// Its size at the last width it was measured at.
	var measured: CGSize?

	init(_ kind: Kind, secondary: Bool) {
		self.kind = kind
		self.secondary = secondary
		super.init(data: nil, ofType: nil)
		// Without an image, TextKit draws a document icon under the attachment's view.
		image = NSImage(size: NSSize(width: 1, height: 1))
	}

	required init?(coder: NSCoder) { fatalError("not coded") }

	/// What a copy gives for it: a table's rows as tab-separated cells, a diagram's source, a rule as Markdown writes it.
	var copyText: String {
		switch kind {
		case .table(_, let header, let rows):
			([header] + rows).map { $0.map { $0.map(\.text).joined() }.joined(separator: "\t") }.joined(separator: "\n")
		case .diagram(let source): source
		case .rule: "---"
		}
	}
}
