import Foundation
import Testing

@testable import TranscriptKit

struct MarkdownTextTests {
	@Test func aPreviewReadsAsTheTextWithoutItsMarkdown() {
		let source = """
			## Ready

			**PR #512 is ready** for _your_ review: [TalAmuyal/Devora#512](https://github.com/TalAmuyal/Devora/pull/512).

			- `cancel_subscribing`
			- > quoted

			```
			mise run test
			```
			"""
		#expect(MarkdownText.plain(source)
			== "Ready PR #512 is ready for your review: TalAmuyal/Devora#512. cancel_subscribing quoted mise run test")
	}

	@Test func aPreviewCutShortReadsAsItsText() {
		let cases = [
			"see [the run](https://exa": "see the run",
			"see ![the chart](https://exa": "see the chart",
			"see [the r": "see the r",
			"read items[0]": "read items[0]",
			"see [the run]": "see [the run]",
			"**PR ready** for _your rev": "PR ready for your rev",
			"**bold and *both": "bold and both",
			"`a_b` and __cut": "a_b and cut",
			"snake_case is fine and `open *code": "snake_case is fine and open *code",
			"a literal \\*star and 2 * 3 stay": "a literal *star and 2 * 3 stay",
		]
		for (cut, plain) in cases {
			#expect(MarkdownText.plain(cut) == plain, "\(cut)")
		}
	}

	@Test func plainTextKeepsItsCharactersAndLinksOnlyItsWebURLs() {
		let line = "* 3 _failed_ # see https://ci.example.com/runs/7?x=1, file:///etc/passwd, devora://open and example.com"
		let linked = LinkedText.linked(line)
		#expect(String(linked.characters) == line, "every character as written: nothing is read as Markdown")
		let links = linked.runs.compactMap { run in run.link.map { (String(linked[run.range].characters), $0) } }
		#expect(links.count == 1)
		#expect(links.first?.0 == "https://ci.example.com/runs/7?x=1")
		#expect(links.first?.1 == URL(string: "https://ci.example.com/runs/7?x=1"))
	}

	@Test func onlyWebLinksOpen() {
		#expect(TranscriptRow.opensLink(URL(string: "https://example.com")!))
		#expect(TranscriptRow.opensLink(URL(string: "HTTP://example.com")!))
		for blocked in ["file:///etc/passwd", "devora://open", "mailto:a@b.c", "x-apple.systempreferences:"] {
			#expect(!TranscriptRow.opensLink(URL(string: blocked)!), "\(blocked)")
		}
	}
}
