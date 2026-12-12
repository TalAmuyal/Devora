import Foundation

/// The transcript's row heights: exact for a row measured at its current content, expansion and width, estimated
/// otherwise.
///
/// Measuring a hosted SwiftUI row costs about a millisecond, and `NSTableView` asks for hundreds of heights at once, so
/// the table never measures when it asks: it gets an estimate, and the rows are measured near the visible ones first.
/// A row's estimate is its last measured height when only the width changed, and otherwise a guess from its kind and
/// text length, scaled by how far such guesses were from the measurements so far.
struct RowHeights {
	private struct Entry {
		let row: TranscriptEntry
		let expanded: Bool
		let drawn: Int
		let width: CGFloat
		let height: CGFloat
	}

	private var entries: [TranscriptEntry.Key: Entry] = [:]
	/// Per kind and expansion: the sum of measured heights and of the guesses for those same rows.
	private var calibration: [Shape: (measured: CGFloat, guessed: CGFloat)] = [:]

	/// `drawn` fingerprints what the row draws beyond its item: its Mermaid diagrams as drawn (none, placeholders, images)
	/// and its time as shown, so an image arriving, or a day passing, makes the row's height an estimate again.
	/// Anything else a row draws that can change its height must be part of this key, or the row keeps a stale height.
	func isExact(_ row: TranscriptEntry, expanded: Bool = false, drawn: Int = 0, width: CGFloat) -> Bool {
		guard let entry = entries[row.key] else { return false }
		return entry.width == width && entry.row == row && entry.expanded == expanded && entry.drawn == drawn
	}

	func height(_ row: TranscriptEntry, expanded: Bool = false, width: CGFloat) -> CGFloat {
		if let entry = entries[row.key], entry.expanded == expanded {
			// A diagram drawn since: the old height is the closest estimate until the row is measured again.
			if entry.row == row { return entry.height }
			// Streaming grows a row; its old height is closer than a guess, and the row is measured again soon anyway.
			if Kind(row) == Kind(entry.row) { return max(entry.height, estimate(row, expanded: expanded, width: width)) }
		}
		return estimate(row, expanded: expanded, width: width)
	}

	mutating func record(_ row: TranscriptEntry, expanded: Bool = false, drawn: Int = 0, width: CGFloat, height: CGFloat) {
		let shape = Shape(row, expanded: expanded)
		var sums = calibration[shape] ?? (0, 0)
		sums.measured += height
		sums.guessed += Self.guess(row, expanded: expanded, width: width)
		calibration[shape] = sums
		entries[row.key] = Entry(row: row, expanded: expanded, drawn: drawn, width: width, height: height)
	}

	/// Forgets the rows no longer in the transcript.
	mutating func keep(only keys: Set<TranscriptEntry.Key>) {
		entries = entries.filter { keys.contains($0.key) }
	}

	func estimate(_ row: TranscriptEntry, expanded: Bool = false, width: CGFloat) -> CGFloat {
		let guess = Self.guess(row, expanded: expanded, width: width)
		guard let sums = calibration[Shape(row, expanded: expanded)], sums.guessed > 0 else { return guess }
		return (guess * min(3, max(0.3, sums.measured / sums.guessed))).rounded()
	}

	/// A rough height: a kind's chrome plus its text's lines, at a body font's line height and average glyph width.
	/// A collapsed thinking or tool row is only its summary.
	static func guess(_ row: TranscriptEntry, expanded: Bool = false, width: CGFloat) -> CGFloat {
		let text: String
		var chrome: CGFloat = 24
		switch row {
		case .card(let card):
			// The tool, the reason and the buttons, around the input and the rules.
			text = prettyJSON(card.question.inputJson) + "\n" + (card.rules ?? []).joined(separator: "\n")
			chrome = 110
		case .item(let item):
			switch item.content {
			case .user(let body, let error, _): text = body + (error ?? "")
			case .assistant(let body, _): text = body
			case .thinking(let body, _):
				guard expanded else { return 32 }
				text = body
				chrome = 44
			case .tool(_, _, let input, _, let result):
				guard expanded else { return 32 }
				text = input + "\n" + (result?.text ?? "")
				chrome = 48
			// A batch of notifications is its one line until the reader opens it.
			case .system(.notifications, let body, _):
				guard expanded else { return 32 }
				text = body
				chrome = 44
			// A refreshed session's first turn is its one line until the reader opens it to what the session started from.
			case .system(.sessionRefresh, let body, let detailJson):
				guard expanded else { return 32 }
				text = body + "\n" + (TranscriptRowModel.startedFrom(item.content) ?? detailJson)
				chrome = 44
			// A usage row and a drift warning are their one line until the reader opens them.
			case .system(.rateLimit, let body, let detailJson):
				guard expanded else { return 32 }
				text = body + "\n" + detailJson
				chrome = 44
			case .system(.warning, let body, _) where TranscriptRowModel.driftMessage(item.content) != nil:
				guard expanded else { return 32 }
				text = body + "\n" + TranscriptRowModel.driftMessage(item.content)!
				chrome = 60
			// The divider where the session restarted.
			case .system(.sessionRestarted, _, _): return 32
			case .system(_, let body, _): text = body
			case .unknown(let json): text = json
			}
		}
		let columns = max(10, (width - 120) / 7.5)
		let lines = text.split(separator: "\n", omittingEmptySubsequences: false)
			.reduce(CGFloat(0)) { $0 + max(1, (CGFloat($1.count) / columns).rounded(.up)) }
		return (chrome + lines * 18).rounded()
	}

	enum Kind: Hashable {
		case user, assistant, thinking, tool, system, card

		init(_ row: TranscriptEntry) {
			switch row {
			case .card: self = .card
			case .item(let item): self.init(item)
			}
		}

		init(_ item: TranscriptItem) {
			switch item.content {
			case .user: self = .user
			case .assistant: self = .assistant
			case .thinking: self = .thinking
			case .tool: self = .tool
			case .system, .unknown: self = .system
			}
		}
	}

	/// What a guess is calibrated by: collapsed and expanded rows of one kind differ far more than guesses can say.
	private struct Shape: Hashable {
		let kind: Kind
		let expanded: Bool

		init(_ row: TranscriptEntry, expanded: Bool) {
			kind = Kind(row)
			self.expanded = expanded
		}
	}
}

extension RowHeights {
	func isExact(_ item: TranscriptItem, expanded: Bool = false, width: CGFloat) -> Bool {
		isExact(.item(item), expanded: expanded, width: width)
	}

	func height(_ item: TranscriptItem, expanded: Bool = false, width: CGFloat) -> CGFloat {
		height(.item(item), expanded: expanded, width: width)
	}

	mutating func record(_ item: TranscriptItem, expanded: Bool = false, width: CGFloat, height: CGFloat) {
		record(.item(item), expanded: expanded, width: width, height: height)
	}

	func estimate(_ item: TranscriptItem, expanded: Bool = false, width: CGFloat) -> CGFloat {
		estimate(.item(item), expanded: expanded, width: width)
	}

	static func guess(_ item: TranscriptItem, expanded: Bool = false, width: CGFloat) -> CGFloat {
		guess(.item(item), expanded: expanded, width: width)
	}

	mutating func keep(only sequences: Set<UInt64>) {
		keep(only: Set(sequences.map(TranscriptEntry.Key.item)))
	}
}
