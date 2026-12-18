import AppKit

/// What copying a part of a message gives: its plain text, with its line breaks, a blank line between blocks, list
/// markers indented by their depth, code and a table's cells, and the same as rich text, keeping bold, italics, the code
/// font and links.
///
/// The rich text has no colours: they are the transcript's for its appearance (near-white text in Dark), unreadable or
/// boxed in grey once pasted into a document in Light. It has no paragraph spacing either, which is the transcript's
/// layout, not the text's.
enum MessageCopy {
	static func plain(_ text: NSAttributedString) -> String {
		expanded(text).string
	}

	static func rich(_ text: NSAttributedString) -> NSAttributedString {
		let result = expanded(text)
		let whole = NSRange(location: 0, length: result.length)
		for key: NSAttributedString.Key in [
			.foregroundColor, .backgroundColor, .paragraphStyle, .messageCodeBlock, .messageQuoteDepth, .messageBlockEnd, .messageListDepth,
		] {
			result.removeAttribute(key, range: whole)
		}
		return result
	}

	/// `text` with its line separators as newlines, a blank line after each block followed by another, a tab per level
	/// in front of a nested list's marker, and each attachment as its text.
	private static func expanded(_ text: NSAttributedString) -> NSMutableAttributedString {
		let result = NSMutableAttributedString(attributedString: text)
		// At one location, the blank line goes before the tabs: a quote's paragraph inside a list item may end where its
		// nested list's marker starts.
		var blankLines = Set<Int>()
		var tabs: [Int: String] = [:]
		let whole = NSRange(location: 0, length: result.length)
		result.enumerateAttribute(.messageBlockEnd, in: whole) { value, range, _ in
			// Not at the selection's end: a selection of a whole paragraph ends on its newline already.
			if value != nil, NSMaxRange(range) < result.length { blankLines.insert(NSMaxRange(range)) }
		}
		result.enumerateAttribute(.messageListDepth, in: whole) { value, range, _ in
			// At a nested marker's start, and at the selection's start, which may be inside a marker and still gets its depth.
			if let depth = value as? Int, depth > 1, range.location == 0 || text.attribute(.messageListDepth, at: range.location - 1, effectiveRange: nil) == nil {
				tabs[range.location] = String(repeating: "\t", count: depth - 1)
			}
		}
		for location in blankLines.union(tabs.keys).sorted(by: >) {
			let string = (blankLines.contains(location) ? "\n" : "") + (tabs[location] ?? "")
			var attributes = location < result.length ? result.attributes(at: location, effectiveRange: nil) : [:]
			attributes[.attachment] = nil
			result.insert(NSAttributedString(string: string, attributes: attributes), at: location)
		}
		result.mutableString.replaceOccurrences(
			of: MessageAttributedText.lineSeparator, with: "\n", range: NSRange(location: 0, length: result.length))
		var attachments: [(NSRange, MessageAttachment)] = []
		result.enumerateAttribute(.attachment, in: NSRange(location: 0, length: result.length)) { value, range, _ in
			if let attachment = value as? MessageAttachment { attachments.append((range, attachment)) }
		}
		for (range, attachment) in attachments.reversed() {
			var attributes = result.attributes(at: range.location, effectiveRange: nil)
			attributes[.attachment] = nil
			result.replaceCharacters(in: range, with: NSAttributedString(string: attachment.copyText, attributes: attributes))
		}
		return result
	}
}

extension CodeCopy {
	/// Puts a selection on the pasteboard as plain and rich text.
	@MainActor
	func copy(_ text: NSAttributedString) {
		let pasteboard = pasteboard()
		pasteboard.clearContents()
		let rich = MessageCopy.rich(text)
		let item = NSPasteboardItem()
		item.setString(MessageCopy.plain(text), forType: .string)
		if let rtf = rich.rtf(from: NSRange(location: 0, length: rich.length), documentAttributes: [:]) {
			item.setData(rtf, forType: .rtf)
		}
		pasteboard.writeObjects([item])
	}
}
