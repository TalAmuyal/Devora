import Foundation
import SwiftUI

/// Markdown drawn as the transcript draws it, for a view outside the transcript (the user inbox's messages): the same
/// parse (`MarkdownDocument`) and blocks (`MarkdownView`), and links that open only on the web, as a row's do
/// (`TranscriptRow.opensLink`), since what an agent writes is untrusted.
public struct MarkdownText: View {
	private let document: MarkdownDocument

	public init(_ source: String) {
		document = MarkdownDocument(source)
	}

	public var body: some View {
		MarkdownView(blocks: document.blocks)
			.environment(\.openURL, OpenURLAction { TranscriptRow.opensLink($0) ? .systemAction : .discarded })
	}

	/// What `source` reads as once drawn, on one line: its text without the Markdown (a link reads as its text, a code
	/// block as its code), for a one-line preview.
	public static func plain(_ source: String) -> String {
		MarkdownDocument(source).plainText
	}
}

/// Text drawn as it was written (a program's output, where `*` or `#` are only characters), with its `http` and
/// `https` URLs made links that open on the web, under the transcript's rule; nothing else in it is read.
public struct LinkedText: View {
	private let text: AttributedString

	public init(_ source: String) {
		text = Self.linked(source)
	}

	public var body: some View {
		Text(text)
			.environment(\.openURL, OpenURLAction { TranscriptRow.opensLink($0) ? .systemAction : .discarded })
	}

	/// `source` with each URL that is written with its `http://` or `https://` scheme as a link; a bare domain stays text.
	static func linked(_ source: String) -> AttributedString {
		var result = AttributedString(source)
		guard let detector = try? NSDataDetector(types: NSTextCheckingResult.CheckingType.link.rawValue) else { return result }
		let whole = NSRange(source.startIndex..., in: source)
		for match in detector.matches(in: source, range: whole) {
			guard let url = match.url, TranscriptRow.opensLink(url), let range = Range(match.range, in: source) else { continue }
			let written = source[range].lowercased()
			guard written.hasPrefix("http://") || written.hasPrefix("https://"),
				let start = AttributedString.Index(range.lowerBound, within: result),
				let end = AttributedString.Index(range.upperBound, within: result)
			else { continue }
			result[start..<end].link = url
		}
		return result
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
