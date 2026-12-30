import Foundation
import Markdown
import SwiftUI

/// Markdown source with its syntax highlighted: the characters stay exactly as written, only styled, for a view that
/// shows Markdown as it is sent rather than drawn (an agent's instructions preview).
/// It reads the source with the transcript's parser (`MarkdownDocument`'s), so a `*` in code or a `#` inside a fence is
/// never taken for emphasis or a heading.
public enum MarkdownSourceHighlight {
	/// The colors the highlight uses, the system's so that they follow the appearance.
	public static let markerColor = Color.secondary
	public static let codeColor = Color(nsColor: .systemPurple)

	nonisolated public static func highlighted(_ source: String) -> AttributedString {
		var highlighter = Highlighter(source: source, locations: SourceLocations(source), styled: AttributedString(source))
		highlighter.visit(Document(parsing: source))
		return highlighter.styled
	}
}

/// Where a parser's line and column (1-based, the column in UTF-8 bytes) fall in the source.
private struct SourceLocations {
	let source: String
	private let lineStarts: [Int]

	init(_ source: String) {
		self.source = source
		var starts = [0]
		for (offset, byte) in source.utf8.enumerated() where byte == UInt8(ascii: "\n") { starts.append(offset + 1) }
		lineStarts = starts
	}

	func index(_ location: SourceLocation) -> String.Index? {
		guard location.line >= 1, location.line <= lineStarts.count else { return nil }
		let offset = lineStarts[location.line - 1] + location.column - 1
		guard offset >= 0, offset <= source.utf8.count else { return nil }
		return source.utf8.index(source.utf8.startIndex, offsetBy: offset)
	}

	func range(_ range: SourceRange?) -> Range<String.Index>? {
		guard let range, let lower = index(range.lowerBound), let upper = index(range.upperBound), lower <= upper else {
			return nil
		}
		return lower..<upper
	}
}

private struct Highlighter: MarkupWalker {
	let source: String
	let locations: SourceLocations
	var styled: AttributedString

	mutating func visitHeading(_ heading: Heading) {
		guard let range = locations.range(heading.range) else { return }
		style(range) { $0.inlinePresentationIntent = .stronglyEmphasized }
		let marks = source[range].prefix { $0 == "#" }
		if !marks.isEmpty { dim(range.lowerBound..<marks.endIndex) }
		descendInto(heading)
	}

	mutating func visitStrong(_ strong: Strong) {
		guard let range = locations.range(strong.range) else { return }
		style(range) { $0.inlinePresentationIntent = ($0.inlinePresentationIntent ?? []).union(.stronglyEmphasized) }
		markers(range, width: 2)
		descendInto(strong)
	}

	mutating func visitEmphasis(_ emphasis: Emphasis) {
		guard let range = locations.range(emphasis.range) else { return }
		style(range) { $0.inlinePresentationIntent = ($0.inlinePresentationIntent ?? []).union(.emphasized) }
		markers(range, width: 1)
		descendInto(emphasis)
	}

	mutating func visitInlineCode(_ inlineCode: InlineCode) {
		guard let range = locations.range(inlineCode.range) else { return }
		style(range) { $0.foregroundColor = MarkdownSourceHighlight.codeColor }
	}

	mutating func visitCodeBlock(_ codeBlock: CodeBlock) {
		guard let range = locations.range(codeBlock.range) else { return }
		style(range) { $0.foregroundColor = MarkdownSourceHighlight.codeColor }
		let text = source[range]
		guard text.hasPrefix("```") || text.hasPrefix("~~~") else { return }
		let opening = text.firstIndex(of: "\n") ?? text.endIndex
		dim(text.startIndex..<opening)
		let body = text.trimmingSuffix { $0 == "\n" }
		if let closing = body.lastIndex(of: "\n"), closing > opening {
			let line = body.index(after: closing)..<body.endIndex
			if body[line].trimmingPrefix(while: \.isWhitespace).hasPrefix(String(text.prefix(3))) {
				dim(line)
			}
		}
	}

	mutating func visitListItem(_ listItem: ListItem) {
		if let range = locations.range(listItem.range) {
			let text = source[range]
			let marker = text.prefix { !$0.isWhitespace }
			let bullet = ["-", "*", "+"].contains(marker)
			let number = marker.count > 1 && marker.dropLast().allSatisfy(\.isNumber) && [".", ")"].contains(marker.last)
			if bullet || number { dim(text.startIndex..<marker.endIndex) }
		}
		descendInto(listItem)
	}

	private mutating func markers(_ range: Range<String.Index>, width: Int) {
		let text = source[range]
		guard text.count >= width * 2 else { return }
		dim(text.startIndex..<text.index(text.startIndex, offsetBy: width))
		dim(text.index(text.endIndex, offsetBy: -width)..<text.endIndex)
	}

	/// Markdown's own marks, which say how the text is meant rather than being it.
	private mutating func dim(_ range: Range<String.Index>) {
		style(range) { $0.foregroundColor = MarkdownSourceHighlight.markerColor }
	}

	private mutating func style(_ range: Range<String.Index>, _ change: (inout AttributeContainer) -> Void) {
		guard let lower = AttributedString.Index(range.lowerBound, within: styled),
			let upper = AttributedString.Index(range.upperBound, within: styled) else { return }
		for run in styled[lower..<upper].runs {
			var attributes = run.attributes
			change(&attributes)
			styled[run.range].setAttributes(attributes)
		}
	}
}

private extension Substring {
	func trimmingSuffix(_ predicate: (Character) -> Bool) -> Substring {
		var end = endIndex
		while end > startIndex, predicate(self[index(before: end)]) { end = index(before: end) }
		return self[startIndex..<end]
	}
}
