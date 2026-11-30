import AppKit
import Foundation
import Testing

@testable import TranscriptKit

private func item(_ sequence: UInt64, _ content: TranscriptContent) -> TranscriptItem {
	TranscriptItem(sequence: sequence, cliSession: "s", parentToolUseId: nil, state: .complete, content: content, createdAt: nil)
}

/// A batch's row as the core stores it: its text, and its events in its detail.
private func batch(_ sequence: UInt64, resent: Bool = false, waiting: Int = 0) -> TranscriptItem {
	let detail: [String: Any] = [
		"turn": "t", "resent": resent, "waiting": waiting,
		"events": [
			["subject": "PR #7", "line": "CI passed", "pointer": "gh pr checks 7"],
			["subject": "Task 12", "line": "moved to Done", "pointer": NSNull()],
			["subject": "PR #7", "line": "merged", "pointer": NSNull()],
		],
	]
	let json = String(data: try! JSONSerialization.data(withJSONObject: detail), encoding: .utf8)!
	return item(
		sequence,
		.system(kind: .notifications, text: "Devora delivered 3 notifications to the agent:\n\nPR #7\n- CI passed", detailJson: json))
}

private func model(_ item: TranscriptItem, expanded: Bool = false) -> TranscriptRowModel {
	TranscriptRowModel(item, document: nil, expanded: expanded, now: .now, calendar: .current)
}

@MainActor
struct NotificationsRowTests {
	@Test func aBatchSaysHowManyAndAboutWhatAndListsItsEventsUnderTheirSubjects() throws {
		let row = model(batch(1))
		let held = try #require(row.notifications)
		#expect(held.title == "3 notifications")
		#expect(held.subjects == "PR #7 (2), Task 12")
		#expect(held.groups.map(\.subject) == ["PR #7", "Task 12"])
		#expect(held.groups[0].events.map(\.line) == ["CI passed", "merged"])
		#expect(held.groups[0].events[0].pointer == "gh pr checks 7")
		#expect(held.groups[1].events[0].pointer == nil)
		#expect(held.waitingNote == nil)

		// Collapsed, VoiceOver reads what the batch is about; open, its events. The row's text is the whole batch either way.
		#expect(row.collapsible)
		#expect(row.accessibilityLabel == "3 notifications, collapsed")
		#expect(row.accessibilityValue == "PR #7 (2), Task 12")
		let open = model(batch(1), expanded: true)
		#expect(open.accessibilityLabel == "3 notifications, expanded")
		#expect(open.accessibilityValue == "PR #7\nCI passed\nmerged\n\nTask 12\nmoved to Done")
		#expect(row.plainText.hasPrefix("Devora delivered 3 notifications to the agent:"))
	}

	@Test func aBatchSaysThatItWasSentBeforeAndWhatItLeftInTheQueue() throws {
		let held = try #require(model(batch(1, resent: true, waiting: 12)).notifications)
		#expect(held.title == "3 notifications, resent")
		#expect(held.waitingNote == "12 more wait in the queue")
		#expect(held.spoken.hasSuffix("12 more wait in the queue"))
		#expect(try #require(model(batch(1, waiting: 1)).notifications).waitingNote == "1 more waits in the queue")
	}

	@Test func aBatchWhoseDetailDoesntSayWhatItHeldShowsAsItsText() {
		for detail in ["{}", #"{"events":[]}"#, #"{"events":[{"subject":"PR #7"}]}"#, "not JSON"] {
			let row = model(item(1, .system(kind: .notifications, text: "Devora delivered 1 notification", detailJson: detail)))
			#expect(row.notifications == nil, "\(detail)")
			#expect(!row.collapsible)
			#expect(row.accessibilityLabel == "System")
			#expect(row.accessibilityValue == "Devora delivered 1 notification")
		}
	}

	// The batch shows whatever the System messages toggle says, starts as its one line, and opens below it.
	@Test func aBatchStartsCollapsedAndOpensInPlace() throws {
		let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 600, height: 400), styleMask: [.borderless], backing: .buffered, defer: false)
		window.isReleasedWhenClosed = false
		defer { window.close() }
		let view = TranscriptScrollView(anchor: nil)
		view.hasVerticalScroller = false
		view.frame = window.contentView!.bounds
		window.contentView!.addSubview(view)
		window.layoutIfNeeded()
		view.apply([
			item(1, .user(text: "Wait for the review.", error: nil, delivery: nil)), batch(2), item(3, .assistant(text: "CI is green.", model: nil)),
		])
		let row = try #require(view.items.firstIndex { $0.sequence == 2 })
		let collapsed = view.table.rect(ofRow: row)
		view.toggle(2)
		#expect(view.table.rect(ofRow: row).height > collapsed.height + 60, "Its three events open below its line")
		#expect(view.table.rect(ofRow: row).minY == collapsed.minY)
		view.toggle(2)
		#expect(view.table.rect(ofRow: row).height == collapsed.height)
	}
}
