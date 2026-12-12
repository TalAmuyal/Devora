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

/// The row the core folds from a Claude Code message of a known kind that didn't decode.
@MainActor
@Suite(.timeLimit(.minutes(1)))
struct ProtocolDriftRowTests {
	let calendar = Calendar.current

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

	@Test func aDriftRowOpensToTheMessageAsItCameAndHidesWithSystemMessages() async throws {
		let message: [String: Any] = ["type": "system", "subtype": "future_subtype", "data": 10]
		let text = "Claude protocol drift: known kind system, subtype future_subtype, decoded as Raw"
		let drift = item(4, .system(kind: .protocolDrift, text: text, detailJson: try json(["message": message])))
		let pretty = "{\n  \"data\" : 10,\n  \"subtype\" : \"future_subtype\",\n  \"type\" : \"system\"\n}"
		let closed = TranscriptRowModel(drift, document: nil, now: .now, calendar: calendar)
		#expect(closed.collapsible)
		#expect(closed.driftMessage == pretty)
		#expect(closed.source == "\(text)\n\n\(pretty)", "the row's Copy takes the message too")
		#expect(drift.visibility == .system, "Messages only hides it")
		#expect(drift.drawnRed)
		// A warning still shows whatever the switch says.
		let warning = item(5, .system(kind: .warning, text: "w", detailJson: "{}"))
		#expect(warning.visibility == .always && warning.drawnRed)
		#expect(!TranscriptRowModel(warning, document: nil, now: .now, calendar: calendar).collapsible)

		// Open, the message is a code block, with the code blocks' copy button (`CodeBlockCopyTests`).
		try await showsACodeBlock(drift)
	}
}
