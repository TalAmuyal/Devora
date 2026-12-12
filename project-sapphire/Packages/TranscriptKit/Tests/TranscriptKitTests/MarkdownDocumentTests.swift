import Foundation
import Testing

@testable import TranscriptKit

struct MarkdownDocumentTests {
	/// The runs of `source`'s blocks that are links, as (text, target), in order, at any depth.
	private func links(_ source: String) -> [(String, String)] {
		func runs(_ block: MarkdownBlock) -> [InlineRun] {
			switch block {
			case .heading(_, let runs), .paragraph(let runs): runs
			case .list(_, let items): items.flatMap { $0.flatMap(runs) }
			case .quote(let blocks): blocks.flatMap(runs)
			case .table(_, let header, let rows): header.flatMap { $0 } + rows.flatMap { $0.flatMap { $0 } }
			case .code, .thematicBreak: []
			}
		}
		return MarkdownDocument(source).blocks.flatMap(runs).compactMap { run in run.link.map { (run.text, $0.absoluteString) } }
	}

	@Test func aWebAddressWrittenOutIsALinkWhereverTextIs() {
		let url = "https://ci.example.com/runs/7"
		for source in ["see \(url) now", "- see \(url)", "## see \(url)", "| a |\n| - |\n| \(url) |", "> see \(url)"] {
			#expect(links(source).map(\.0) == [url], "\(source)")
		}
		#expect(MarkdownDocument("see **\(url) now**").blocks == [.paragraph([
			InlineRun("see "), InlineRun(url, style: .strong, link: URL(string: url)), InlineRun(" now", style: .strong),
		])], "it keeps the text's style")
	}

	@Test func aWebAddressLinksOnlyItself() {
		// The parser may hand its text over in pieces (at an underscore); the address is still whole.
		let query = "https://x.y/a_b_c?d=1&e=2"
		#expect(links("see \(query) now").map(\.0) == [query])
		#expect(links("see https://x.y/a.").map(\.0) == ["https://x.y/a"], "a sentence's period stays out")
		#expect(links("(see https://x.y/a)").map(\.0) == ["https://x.y/a"], "so does the closing parenthesis")
		#expect(links("see https://x.y/a\nand more").map(\.0) == ["https://x.y/a"], "the next line isn't part of it")
	}

	@Test func codeOtherSchemesAndLinksAreLeftAlone() {
		for source in ["`https://x.y/a`", "```\nhttps://x.y/a\n```", "see example.com", "write to a@b.c or mailto:a@b.c", "see file:///etc/passwd"] {
			#expect(links(source).isEmpty, "\(source)")
		}
		#expect(links("[https://shown.example](https://target.example)").map(\.1) == ["https://target.example"], "a link keeps its target")
	}

	@Test func blocksKeepTheirStructure() {
		let document = MarkdownDocument("""
			## Results

			Some **bold**, _emphasis_, `code`, ~~strike~~ and [a link](https://example.com).

			3. three
			   - nested
			4. four

			> quoted

			---
			""")
		#expect(document.blocks == [
			.heading(level: 2, [InlineRun("Results")]),
			.paragraph([
				InlineRun("Some "), InlineRun("bold", style: .strong), InlineRun(", "), InlineRun("emphasis", style: .emphasis),
				InlineRun(", "), InlineRun("code", style: .code), InlineRun(", "), InlineRun("strike", style: .strikethrough),
				InlineRun(" and "), InlineRun("a link", link: URL(string: "https://example.com")), InlineRun("."),
			]),
			.list(start: 3, items: [
				[.paragraph([InlineRun("three")]), .list(start: nil, items: [[.paragraph([InlineRun("nested")])]])],
				[.paragraph([InlineRun("four")])],
			]),
			.quote([.paragraph([InlineRun("quoted")])]),
			.thematicBreak,
		])
	}

	@Test func tablesKeepTheirColumnAlignment() {
		let document = MarkdownDocument("""
			| Name | Rows | Time |
			| :--- | :---: | ---: |
			| web | 2,000 | 120 ms |
			""")
		#expect(document.blocks == [
			.table(
				alignments: [.leading, .center, .trailing],
				header: [[InlineRun("Name")], [InlineRun("Rows")], [InlineRun("Time")]],
				rows: [[[InlineRun("web")], [InlineRun("2,000")], [InlineRun("120 ms")]]]),
		])
	}

	@Test func codeBlocksKeepTheirLanguageAndText() {
		let document = MarkdownDocument("```swift\nlet a = 1\nlet b = 2\n```\n\n```\nplain\n```")
		#expect(document.blocks == [.code(language: "swift", "let a = 1\nlet b = 2"), .code(language: nil, "plain")])
	}

	@Test func nestedStylesCombineAndBreaksStay() {
		let document = MarkdownDocument("**bold _both_**  \nnext\nsame line")
		#expect(document.blocks == [
			.paragraph([
				InlineRun("bold ", style: .strong), InlineRun("both", style: [.strong, .emphasis]),
				InlineRun("\nnext\nsame line"),
			]),
		])
	}

	@Test func aNewlineBreaksTheLineWithinItsParagraphAndABlankLineStartsAnother() {
		#expect(MarkdownDocument("one\ntwo\n\nthree").blocks == [
			.paragraph([InlineRun("one\ntwo")]), .paragraph([InlineRun("three")]),
		])
		// A line that isn't blank continues the list item above it, on a line of its own.
		#expect(MarkdownDocument("- tests failed\nNext: fix them.").blocks == [
			.list(start: nil, items: [[.paragraph([InlineRun("tests failed\nNext: fix them.")])]]),
		])
		#expect(MarkdownDocument("> quoted\n> on two lines").blocks == [.quote([.paragraph([InlineRun("quoted\non two lines")])])])
		// Inside emphasis or a link, the break keeps the run's style and link: what's selected and copied has the newline.
		#expect(MarkdownDocument("_one\ntwo_ [a\nlink](https://example.com)").blocks == [
			.paragraph([
				InlineRun("one\ntwo", style: .emphasis), InlineRun(" "),
				InlineRun("a\nlink", link: URL(string: "https://example.com")),
			]),
		])
	}

	@Test func syntaxItDoesNotModelKeepsItsSource() {
		let document = MarkdownDocument("<div>raw</div>\n\nAn ![image](x.png) and <b>html</b>.")
		#expect(document.blocks == [
			.paragraph([InlineRun("<div>raw</div>")]),
			.paragraph([InlineRun("An image and <b>html</b>.")]),
		])
	}
}
