import Foundation
import SwiftUI

/// Markdown drawn as the transcript draws it, for a view outside the transcript (the user inbox's messages): the same
/// parse (`MarkdownDocument`) and text view (`MessageText`), and links that open only on the web, as a row's do
/// (`TranscriptRow.opensLink`), since what an agent writes is untrusted.
public struct MarkdownText: View {
	private let document: MarkdownDocument
	private let source: String
	@Environment(\.linkOpening) private var linkOpening: LinkOpening

	public init(_ source: String) {
		document = MarkdownDocument(source)
		self.source = source
	}

	public var body: some View {
		MessageText(blocks: document.blocks, markdown: source)
			.environment(\.openURL, linkOpening.action)
	}

	/// What `source` reads as once drawn, on one line: its text without the Markdown (a link reads as its text, a code
	/// block as its code), for a one-line preview. `source` may be the start of a longer text, cut anywhere, so a link,
	/// emphasis or code cut short at its end reads as its text too.
	nonisolated public static func plain(_ source: String) -> String {
		MarkdownDocument(closingItsTail(source)).plainText
	}

	/// `source` with what its end leaves open made whole: a link cut in its text or its target becomes its text, and an
	/// open code span or emphasis is closed.
	nonisolated static func closingItsTail(_ source: String) -> String {
		var text = source.replacing(/!?\[([^\[\]]*)\]\([^()]*$/) { String($0.output.1) }
		text = text.replacing(/!?\[([^\[\]]*)$/) { String($0.output.1) }
		// Each open delimiter, innermost last; inside a code span nothing else opens.
		var open: [String] = []
		var inCode = false
		var index = text.startIndex
		while index < text.endIndex {
			let char = text[index]
			let next = text.index(after: index)
			if char == "\\", next < text.endIndex {
				index = text.index(after: next)
				continue
			}
			if char == "`" {
				inCode.toggle()
			} else if !inCode, char == "*" || char == "_" {
				let double = next < text.endIndex && text[next] == char
				let delimiter = double ? String(repeating: char, count: 2) : String(char)
				let before = index > text.startIndex ? text[text.index(before: index)] : " "
				let after = text.index(index, offsetBy: delimiter.count)
				let following = after < text.endIndex ? text[after] : " "
				if open.last == delimiter {
					open.removeLast()
				} else if !following.isWhitespace, char == "*" || !(before.isLetter || before.isNumber) {
					// It can open: followed by text, and an underscore not inside a word.
					open.append(delimiter)
				}
				index = after
				continue
			}
			index = next
		}
		guard inCode || !open.isEmpty else { return text }
		while text.last?.isWhitespace == true { text.removeLast() }
		return text + (inCode ? "`" : "") + open.reversed().joined()
	}
}

/// Text drawn as it was written (a program's output, where `*` or `#` are only characters), with its `http` and
/// `https` URLs made links that open on the web, under the transcript's rule; nothing else in it is read.
public struct LinkedText: View {
	private let text: AttributedString
	@Environment(\.linkOpening) private var linkOpening: LinkOpening

	public init(_ source: String) {
		text = Self.linked(source)
	}

	public var body: some View {
		Text(text)
			.environment(\.openURL, linkOpening.action)
	}

	/// `source` with each of its web addresses (`WebLinks`) as a link.
	static func linked(_ source: String) -> AttributedString {
		var result = AttributedString(source)
		for (range, url) in WebLinks.find(in: source) {
			guard let start = AttributedString.Index(range.lowerBound, within: result),
				let end = AttributedString.Index(range.upperBound, within: result)
			else { continue }
			result[start..<end].link = url
		}
		return result
	}
}

/// The web addresses in plain text that Devora makes links, in a subscription's output and in Markdown's text alike:
/// each URL written with its `http://` or `https://` scheme, as `NSDataDetector` finds it (which leaves a sentence's
/// final period and an unmatched closing parenthesis out). A bare domain or an email address stays text.
enum WebLinks {
	/// One detector for every call: a chat reply is parsed again with each part that streams in.
	private static let detector = try? NSDataDetector(types: NSTextCheckingResult.CheckingType.link.rawValue)

	static func find(in text: String) -> [(Range<String.Index>, URL)] {
		// Most text has no address: the detector isn't asked.
		guard text.localizedCaseInsensitiveContains("http"), let detector else { return [] }
		return detector.matches(in: text, range: NSRange(text.startIndex..., in: text)).compactMap { match in
			guard let url = match.url, let range = Range(match.range, in: text) else { return nil }
			let written = text[range].lowercased()
			return written.hasPrefix("http://") || written.hasPrefix("https://") ? (range, url) : nil
		}
	}
}

extension MarkdownDocument {
	/// The document's text without its Markdown, its blocks joined by spaces.
	var plainText: String {
		func runs(_ runs: [InlineRun]) -> String { runs.map(\.text).joined() }
		func walk(_ blocks: [MarkdownBlock]) -> [String] {
			blocks.flatMap { block -> [String] in
				switch block {
				case .heading(_, let inline), .paragraph(let inline): [runs(inline)]
				case .list(_, let items): items.flatMap(walk)
				case .code(_, let text): [text]
				case .table(_, let header, let rows): ([header] + rows).map { $0.map(runs).joined(separator: " ") }
				case .quote(let inner): walk(inner)
				case .thematicBreak: []
				}
			}
		}
		return walk(blocks).filter { !$0.isEmpty }.joined(separator: " ")
	}
}
