import Foundation
import SwiftUI
import Testing
@testable import TranscriptKit

struct MarkdownSourceHighlightTests {
	/// The attributes of the first occurrence of `part` in `highlighted`, which must be styled alike throughout.
	func style(of part: String, in highlighted: AttributedString) -> (intent: InlinePresentationIntent?, color: Color?) {
		let range = highlighted.range(of: part)!
		let runs = highlighted[range].runs
		let first = runs.first!
		#expect(runs.allSatisfy { $0.inlinePresentationIntent == first.inlinePresentationIntent && $0.foregroundColor == first.foregroundColor },
			"\(part) is styled alike throughout")
		return (first.inlinePresentationIntent, first.foregroundColor)
	}

	@Test func theTextStaysExactlyAsWritten() {
		let source = "# Title\n\nSome **bold**, *it*, `code`.\n\n- one\n1. two\n\n```swift\nlet x = 1\n```\n"
		#expect(String(MarkdownSourceHighlight.highlighted(source).characters) == source)
	}

	@Test func aHeadingIsBoldWithItsMarksSecondary() {
		let shown = MarkdownSourceHighlight.highlighted("## Rules\n\nplain\n")
		#expect(style(of: "Rules", in: shown).intent == .stronglyEmphasized)
		#expect(style(of: "##", in: shown).color == MarkdownSourceHighlight.markerColor)
		#expect(style(of: "plain", in: shown).intent == nil)
	}

	@Test func strongAndEmphasisAreStyledWithTheirMarkersSecondary() {
		let shown = MarkdownSourceHighlight.highlighted("a **strong** and _soft_ word")
		#expect(style(of: "strong", in: shown).intent == .stronglyEmphasized)
		#expect(style(of: "**", in: shown).color == MarkdownSourceHighlight.markerColor)
		#expect(style(of: "soft", in: shown).intent == .emphasized)
		#expect(style(of: "_", in: shown).color == MarkdownSourceHighlight.markerColor)
		#expect(style(of: "word", in: shown).intent == nil)
	}

	@Test func codeIsTintedAndWhatIsInsideItIsNotMarkdown() {
		let shown = MarkdownSourceHighlight.highlighted("Run `a *b*` then:\n\n```\n# not a heading\n*x*\n```\n")
		#expect(style(of: "a *b*", in: shown).color == MarkdownSourceHighlight.codeColor)
		#expect(style(of: "a *b*", in: shown).intent == nil)
		#expect(style(of: "# not a heading", in: shown) == (nil, MarkdownSourceHighlight.codeColor))
		#expect(style(of: "*x*", in: shown) == (nil, MarkdownSourceHighlight.codeColor))
		#expect(style(of: "```", in: shown).color == MarkdownSourceHighlight.markerColor)
	}

	@Test func listMarkersAreSecondary() {
		let shown = MarkdownSourceHighlight.highlighted("- first\n- second\n\n3. third\n")
		#expect(style(of: "-", in: shown).color == MarkdownSourceHighlight.markerColor)
		#expect(style(of: "3.", in: shown).color == MarkdownSourceHighlight.markerColor)
		#expect(style(of: "first", in: shown).color == nil)
	}

	@Test func textWithNoMarkdownAndNonAsciiTextStayPlain() {
		let shown = MarkdownSourceHighlight.highlighted("Grüße — 你好\nno syntax here")
		#expect(shown.runs.count == 1)
		let accented = MarkdownSourceHighlight.highlighted("Ünïcode **fett** after")
		#expect(style(of: "fett", in: accented).intent == .stronglyEmphasized)
		#expect(style(of: "after", in: accented).intent == nil)
	}

	/// The parser reports UTF-8 columns: a character wider than one byte before a span must not shift it.
	@Test func aCharacterWiderThanOneByteBeforeASpanLeavesItWhereItIs() {
		let source = "🚀 שלום `code` then *soft* end\n## 👋 Héading\n"
		let shown = MarkdownSourceHighlight.highlighted(source)
		#expect(String(shown.characters) == source)
		#expect(style(of: "`code`", in: shown).color == MarkdownSourceHighlight.codeColor)
		#expect(style(of: " then ", in: shown) == (nil, nil))
		#expect(style(of: "soft", in: shown).intent == .emphasized)
		#expect(style(of: " end", in: shown) == (nil, nil))
		#expect(style(of: "👋 Héading", in: shown).intent == .stronglyEmphasized)
	}

	/// What instructions hold that isn't meant as Markdown stays plain: a path or name with underscores or stars, a tag,
	/// a `#` within a line.
	@Test func pathsTagsAndInlineHashesStayPlain() {
		let source = "Read ~/my_notes/agent_memory.md and src/*/mod.rs, not <system-reminder> tags; run make # all\n"
		let shown = MarkdownSourceHighlight.highlighted(source)
		#expect(shown.runs.count == 1, "\(shown.runs.map { String(shown[$0.range].characters) })")
	}
}
