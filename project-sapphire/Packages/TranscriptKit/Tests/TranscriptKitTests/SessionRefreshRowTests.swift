import Foundation
import Testing

@testable import TranscriptKit

private func item(_ sequence: UInt64, _ content: TranscriptContent) -> TranscriptItem {
	TranscriptItem(sequence: sequence, cliSession: "s", parentToolUseId: nil, state: .complete, content: content, createdAt: nil)
}

private func model(_ item: TranscriptItem, expanded: Bool = false) -> TranscriptRowModel {
	TranscriptRowModel(item, document: nil, expanded: expanded, now: .now, calendar: .current)
}

/// The rows of a session the agent refreshed: the cut, and the new session's first turn, as the core stores them.
@MainActor
struct SessionRefreshRowTests {
	let details = "The agent started a new session from its handoff. It no longer has what's above."

	@Test func theCutIsADividerWhoseDetailsShowOnHoverAndAreRead() {
		let cut = model(item(9, .system(kind: .sessionRestarted, text: details, detailJson: "{}")))
		#expect(cut.helpTitle == details)
		#expect(cut.accessibilityLabel == "Session restarted")
		#expect(cut.accessibilityValue == details)
		#expect(!cut.collapsible)
	}

	@Test func theFirstTurnOpensToWhatTheSessionStartedFrom() throws {
		let detail = try JSONSerialization.data(withJSONObject: ["turn": "t", "prompt": "PR 612 waits for CI.\nNext: inventory."])
		let first = item(
			10,
			.system(
				kind: .sessionRefresh, text: "Started the new session from the agent's handoff (0.0 KB)",
				detailJson: String(data: detail, encoding: .utf8)!))
		let closed = model(first)
		#expect(closed.collapsible)
		#expect(closed.startedFrom == "PR 612 waits for CI.\nNext: inventory.")
		#expect(closed.accessibilityLabel == "System, collapsed")
		#expect(closed.accessibilityValue == "Started the new session from the agent's handoff (0.0 KB)")
		let open = model(first, expanded: true)
		#expect(open.accessibilityLabel == "System, expanded")
		#expect(open.accessibilityValue.hasSuffix("PR 612 waits for CI.\nNext: inventory."))
		#expect(RowHeights.guess(.item(first), expanded: true, width: 600) > RowHeights.guess(.item(first), width: 600))

		// A row of that kind without a prompt in its detail is a plain row.
		#expect(!model(item(11, .system(kind: .sessionRefresh, text: "Started", detailJson: "{}"))).collapsible)
	}
}
