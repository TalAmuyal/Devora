import AppKit
@testable import TranscriptKit
import Testing

/// A message's Markdown as the one attributed string its text view draws, and what copying it gives.
@MainActor
struct MessageAttributedTextTests {
	static let markdown = """
		# Plan

		First **bold** and *italic*, with `code` and a [link](https://example.com).
		A hard\\
		break.

		- one
		- two
		  - nested

		3. third
		4. fourth

		```swift
		let a = 1
		print(a)
		```

		> quoted

		| Name | Size |
		|------|-----:|
		| a    | 1    |

		---

		End.
		"""

	func built(_ markdown: String = markdown, theme: TranscriptTheme = TranscriptTheme(), diagrams: Bool = false) -> NSAttributedString {
		MessageAttributedText.build(MarkdownDocument(markdown).blocks, style: .init(theme, drawsDiagrams: diagrams))
	}

	func range(of text: String, in string: NSAttributedString) throws -> NSRange {
		let range = (string.string as NSString).range(of: text)
		try #require(range.location != NSNotFound, "\(text) isn't in \(string.string.debugDescription)")
		return range
	}

	func attribute<T>(_ key: NSAttributedString.Key, at text: String, in string: NSAttributedString) throws -> T? {
		string.attribute(key, at: try range(of: text, in: string).location, effectiveRange: nil) as? T
	}

	@Test func aWholeMessageCopiesAsReadablePlainText() {
		// A blank line between blocks, not between a list's items; a nested item a tab in.
		#expect(MessageCopy.plain(built()) == """
			Plan

			First bold and italic, with code and a link.
			A hard
			break.

			•\tone
			•\ttwo
			\t•\tnested

			3.\tthird
			4.\tfourth

			let a = 1
			print(a)

			quoted

			Name\tSize
			a\t1

			---

			End.
			""")
	}

	@Test func anItemOpeningWithACodeBlockHasItsMarkerOnALineOfItsOwn() throws {
		let string = built("1. ```\n   let a = 1\n   ```\n2. two")
		#expect(MessageCopy.plain(string) == "1.\nlet a = 1\n2.\ttwo")
		let code: NSParagraphStyle = try #require(try attribute(.paragraphStyle, at: "let a", in: string))
		#expect(code.firstLineHeadIndent == code.headIndent && code.headIndent > MessageAttributedText.codePadding, "the code keeps its padding, indented under the marker")
		#expect(try attribute(.messageCodeBlock, at: "let a", in: string) == "let a = 1")
	}

	@Test func aWholeParagraphSelectedCopiesWithoutABlankLineAfterIt() throws {
		let string = built("First.\n\nSecond.")
		#expect(MessageCopy.plain(string.attributedSubstring(from: try range(of: "First.\n", in: string))) == "First.\n")
	}

	@Test func aBlankLineComesBeforeANestedMarkersTabs() {
		// The quote's paragraph ends where the nested list's marker starts.
		#expect(MessageCopy.plain(built("- a\n\n  > para\n  >\n  > - nested")) == "•\ta\npara\n\n\t•\tnested")
	}

	@Test func inlineStylesAreFontsAndLinksKeepTheirTargets() throws {
		let string = built()
		let bold: NSFont = try #require(try attribute(.font, at: "bold", in: string))
		#expect(bold.fontDescriptor.symbolicTraits.contains(.bold))
		let italic: NSFont = try #require(try attribute(.font, at: "italic", in: string))
		#expect(italic.fontDescriptor.symbolicTraits.contains(.italic))
		let code: NSFont = try #require(try attribute(.font, at: "code", in: string))
		#expect(code.fontDescriptor.symbolicTraits.contains(.monoSpace))
		#expect(try attribute(.link, at: "link", in: string) == URL(string: "https://example.com"))
		let heading: NSFont = try #require(try attribute(.font, at: "Plan", in: string))
		#expect(heading.pointSize > MessageAttributedText.Style.body.pointSize)
	}

	@Test func aListItemsWrappedLinesHangUnderItsText() throws {
		let string = built()
		let style: NSParagraphStyle = try #require(try attribute(.paragraphStyle, at: "one", in: string))
		#expect(style.firstLineHeadIndent == 0, "the marker at the margin")
		#expect(style.headIndent > 0 && style.tabStops.first?.location == style.headIndent, "the text, and its wrapped lines, after it")
		let nested: NSParagraphStyle = try #require(try attribute(.paragraphStyle, at: "nested", in: string))
		#expect(nested.firstLineHeadIndent == style.headIndent && nested.headIndent > style.headIndent)
	}

	@Test func aCodeBlockIsOneParagraphMarkedWithItsCode() throws {
		let string = built()
		#expect(try attribute(.messageCodeBlock, at: "let a = 1", in: string) == "let a = 1\nprint(a)")
		#expect(string.string.contains("let a = 1\u{2028}print(a)"), "one paragraph, so the block keeps one fill and one spacing")
		let font: NSFont = try #require(try attribute(.font, at: "print", in: string))
		#expect(font.fontDescriptor.symbolicTraits.contains(.monoSpace))
	}

	@Test func aQuoteIsIndentedAndMarked() throws {
		let string = built()
		#expect(try attribute(.messageQuoteDepth, at: "quoted", in: string) == 1)
		let style: NSParagraphStyle = try #require(try attribute(.paragraphStyle, at: "quoted", in: string))
		#expect(style.headIndent == MessageAttributedText.quoteIndent)
	}

	@Test func aMermaidBlockIsADiagramOnlyWhereDiagramsAreDrawn() throws {
		let markdown = "```mermaid\ngraph TD\n```"
		var found: MessageAttachment?
		let drawn = built(markdown, diagrams: true)
		drawn.enumerateAttribute(.attachment, in: NSRange(location: 0, length: drawn.length)) { value, _, _ in found = value as? MessageAttachment }
		#expect(found?.kind == .diagram("graph TD"))
		#expect(MessageCopy.plain(drawn) == "graph TD", "copied as its source")
		#expect(try attribute(.messageCodeBlock, at: "graph TD", in: built(markdown, diagrams: false)) == "graph TD")
	}

	@Test func theRichCopyKeepsTheStylesAndDropsTheColours() throws {
		for name in [NSAppearance.Name.aqua, .darkAqua] {
			let rich = try NSAppearance(named: name).map { appearance in
				var result: NSAttributedString!
				appearance.performAsCurrentDrawingAppearance { result = MessageCopy.rich(built(theme: .onBubble)) }
				return result!
			}!
			let whole = NSRange(location: 0, length: rich.length)
			for key: NSAttributedString.Key in [.foregroundColor, .backgroundColor, .paragraphStyle] {
				var found = false
				rich.enumerateAttribute(key, in: whole) { value, _, _ in if value != nil { found = true } }
				#expect(!found, "\(key.rawValue) in \(name.rawValue)")
			}
			let bold: NSFont = try #require(try attribute(.font, at: "bold", in: rich))
			#expect(bold.fontDescriptor.symbolicTraits.contains(.bold))
			#expect(try attribute(.link, at: "link", in: rich) == URL(string: "https://example.com"))
		}
	}

	@Test func aCopyPutsPlainAndRichTextOnThePasteboard() throws {
		let pasteboard = NSPasteboard.withUniqueName()
		defer { pasteboard.releaseGlobally() }
		let copy = CodeCopy(pasteboard: { pasteboard }, wait: { _ in })
		let string = built()
		copy.copy(string.attributedSubstring(from: try range(of: "two\n•\tnested", in: string)))

		#expect(pasteboard.string(forType: .string) == "two\n\t•\tnested")
		let rtf = try #require(pasteboard.data(forType: .rtf))
		let rich = try NSAttributedString(data: rtf, options: [.documentType: NSAttributedString.DocumentType.rtf], documentAttributes: nil)
		#expect(rich.string == "two\n\t•\tnested")
		var coloured = false
		rich.enumerateAttribute(.foregroundColor, in: NSRange(location: 0, length: rich.length)) { value, _, _ in
			// RTF read back gives black where there was no colour.
			if let colour = value as? NSColor, colour.usingColorSpace(.sRGB) != NSColor.black.usingColorSpace(.sRGB) { coloured = true }
		}
		#expect(!coloured)
	}
}
