import AppKit
import Foundation
import SwiftUI
import TestSupport
import Testing

@testable import TranscriptKit

private func item(_ sequence: UInt64, _ content: TranscriptContent) -> TranscriptItem {
	TranscriptItem(sequence: sequence, cliSession: "s", parentToolUseId: nil, state: .complete, content: content, createdAt: nil)
}

private func json(_ object: Any) throws -> String {
	String(decoding: try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]), as: UTF8.self)
}

/// The rows the core folds from what Claude Code reports of itself: where the account stands against its usage limits,
/// and a message of a known kind that didn't decode.
@MainActor
@Suite(.timeLimit(.minutes(1)))
struct ProtocolRowTests {
	/// In UTC and en_US, so that the reset times read the same on every Mac.
	let calendar: Calendar = {
		var calendar = Calendar(identifier: .gregorian)
		calendar.timeZone = TimeZone(identifier: "UTC")!
		calendar.locale = Locale(identifier: "en_US")
		return calendar
	}()

	/// Draws the row open, and waits for it to announce a code block.
	private func showsACodeBlock(_ item: TranscriptItem) async throws {
		var controls: [CodeBlockCopyControl] = []
		let row = TranscriptRow(model: TranscriptRowModel(item, document: nil, expanded: true, now: .now, calendar: calendar))
			.frame(width: 600)
			.environment(\.codeBlockAppeared) { controls.append($0) }
		let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 600, height: 400), styleMask: [.titled], backing: .buffered, defer: false)
		window.isReleasedWhenClosed = false
		defer { window.close() }
		let host = NSHostingView(rootView: row)
		host.frame = window.contentView!.bounds
		window.contentView!.addSubview(host)
		window.layoutIfNeeded()
		try await eventually { controls.count == 1 }
	}

	@Test func aUsageRowOpensToEachWindowWithItsResetTimeInTheUsersClock() throws {
		let detail = try json([
			"info": ["status": "allowed"],
			"windows": [
				["label": "5-hour", "percent": 15, "resets_at": 1_796_647_200],
				["label": "7-day", "percent": 7, "resets_at": 1_797_138_000],
			],
		])
		let usage = item(3, .system(kind: .rateLimit, text: "Usage: 15% of the 5-hour limit, 7% of the 7-day limit", detailJson: detail))
		// The first reset is later the same day as `now`, the second days later.
		let now = Date(timeIntervalSince1970: 1_796_640_000)
		let closed = TranscriptRowModel(usage, document: nil, now: now, calendar: calendar)
		#expect(closed.collapsible)
		#expect(closed.accessibilityValue == "Usage: 15% of the 5-hour limit, 7% of the 7-day limit")
		func resets(_ seconds: TimeInterval) -> String {
			TranscriptTime(Date(timeIntervalSince1970: seconds), now: now, calendar: calendar).shown
		}
		#expect(resets(1_796_647_200) == "12:40\u{202F}PM", "a reset today shows only its time")
		#expect(closed.usage == "5-hour: 15%, resets \(resets(1_796_647_200))\n7-day: 7%, resets \(resets(1_797_138_000))")
		let open = TranscriptRowModel(usage, document: nil, expanded: true, now: now, calendar: calendar)
		#expect(open.accessibilityValue.hasSuffix("7-day: 7%, resets \(resets(1_797_138_000))"))
		#expect(usage.visibility == .system, "shown only with system messages on")
		#expect(RowHeights.guess(.item(usage), expanded: true, width: 600) > RowHeights.guess(.item(usage), width: 600))
	}

	@Test func aDriftWarningOpensToTheMessageAsItCame() async throws {
		let message: [String: Any] = ["type": "system", "subtype": "future_subtype", "data": 10]
		let text = "Claude protocol drift: known kind system, subtype future_subtype, decoded as Raw"
		let warning = item(4, .system(kind: .warning, text: text, detailJson: try json(["message": message])))
		let pretty = "{\n  \"data\" : 10,\n  \"subtype\" : \"future_subtype\",\n  \"type\" : \"system\"\n}"
		let closed = TranscriptRowModel(warning, document: nil, now: .now, calendar: calendar)
		#expect(closed.collapsible)
		#expect(closed.driftMessage == pretty)
		#expect(closed.source == "\(text)\n\n\(pretty)", "the row's Copy takes the message too")
		#expect(warning.visibility == .always, "a warning shows whatever the switch says")
		// Any other warning is the plain row it was.
		#expect(!TranscriptRowModel(item(5, .system(kind: .warning, text: "w", detailJson: "{}")), document: nil, now: .now, calendar: calendar).collapsible)

		// Open, the message is a code block, with the code blocks' copy button (`CodeBlockCopyTests`).
		try await showsACodeBlock(warning)
	}
}
