@testable import AppShell
import CoreBindings
import Foundation
import Store
import Testing

@MainActor
struct UserInboxTests {
	private func row(_ thread: Int64, latest: Int64, unread: Bool = false) -> UserInboxConversation {
		UserInboxConversation(
			thread: thread, profile: "/profiles/work", subject: "S\(thread)", latest: latest, senderKind: .agent,
			sender: "Echo", kind: .fyi, preview: "", latestAtMs: latest, messages: 1, unread: unread, archived: false, recipient: nil)
	}

	private func threads(_ rows: [UserInboxConversation]) -> [Int64] { rows.map(\.thread) }

	@Test func nothingNewLeavesTheListAsItIs() {
		let shown = [row(3, latest: 30), row(2, latest: 20), row(1, latest: 10)]
		let merged = UserInboxRows.merge(shown: shown, fresh: [row(3, latest: 30), row(2, latest: 20)])
		#expect(merged.met)
		#expect(merged.rows == shown)
	}

	@Test func aNewConversationGoesFirst() {
		let shown = [row(2, latest: 20), row(1, latest: 10)]
		let merged = UserInboxRows.merge(shown: shown, fresh: [row(4, latest: 40, unread: true), row(2, latest: 20)])
		#expect(merged.met)
		#expect(threads(merged.rows) == [4, 2, 1])
	}

	@Test func aConversationWithANewMessageMovesToTheTopAsItIsNow() {
		let shown = [row(3, latest: 30), row(2, latest: 20), row(1, latest: 10)]
		let moved = row(1, latest: 50, unread: true)
		let merged = UserInboxRows.merge(shown: shown, fresh: [moved, row(3, latest: 30)])
		#expect(merged.met)
		#expect(threads(merged.rows) == [1, 3, 2])
		#expect(merged.rows[0] == moved, "the shown row is replaced, not kept beside it")
	}

	@Test func untilAShownRowIsMetTheNextPageIsToBeRead() {
		let shown = [row(1, latest: 10)]
		let merged = UserInboxRows.merge(shown: shown, fresh: [row(3, latest: 30), row(2, latest: 20)])
		#expect(!merged.met)
		#expect(threads(merged.rows) == [3, 2, 1])
	}

	@Test func anEmptyListTakesWhatComes() {
		let merged = UserInboxRows.merge(shown: [], fresh: [row(1, latest: 10)])
		#expect(merged.met)
		#expect(threads(merged.rows) == [1])
	}

	@Test func timesReadAsTheirDistanceFromNow() throws {
		var calendar = Calendar(identifier: .gregorian)
		calendar.timeZone = try #require(TimeZone(identifier: "UTC"))
		let locale = Locale(identifier: "en_US_POSIX")
		let now = try #require(calendar.date(from: DateComponents(year: 2026, month: 12, day: 5, hour: 15)))
		func ms(_ day: Int, _ hour: Int) throws -> Int64 {
			let date = try #require(calendar.date(from: DateComponents(year: 2026, month: 12, day: day, hour: hour, minute: 41)))
			return Int64(date.timeIntervalSince1970 * 1000)
		}
		let today = try ms(5, 12)
		#expect(UserInboxTime.text(today, now: now, calendar: calendar, locale: locale).contains("41"))
		#expect(UserInboxTime.full(today, now: now, calendar: calendar, locale: locale).hasPrefix("Today at "))
		#expect(UserInboxTime.text(try ms(4, 12), now: now, calendar: calendar, locale: locale) == "Yesterday")
		#expect(UserInboxTime.text(try ms(1, 12), now: now, calendar: calendar, locale: locale).count <= 4, "a weekday within the week")
		#expect(UserInboxTime.text(try ms(20, 12) - 30 * 86_400_000, now: now, calendar: calendar, locale: locale).contains("/"),
			"a date further back")
	}

	@Test func theButtonSaysTheCountOrWhyThereIsNoInbox() {
		let counts = UserInboxCounts(unread: 2, byProfile: [])
		#expect(UserInboxButton.label(.counts(counts)) == "Inbox, 2 unread")
		#expect(UserInboxButton.tooltip(.counts(counts)) == "Inbox: 2 unread")
		#expect(UserInboxButton.label(.counts(UserInboxCounts(unread: 0, byProfile: []))) == "Inbox")
		#expect(UserInboxButton.label(.loading) == "Inbox")
		#expect(UserInboxButton.tooltip(.unavailable("it's unreadable")) == "The inbox isn't available: it's unreadable")
	}

	@Test func deletingTheArchiveSaysHowManyGoAndWhose() {
		#expect(UserInboxView.deleteArchivedTitle(count: 1, profile: nil) == "Delete the archived conversation?")
		#expect(UserInboxView.deleteArchivedTitle(count: 3, profile: nil) == "Delete all 3 archived conversations?")
		#expect(UserInboxView.deleteArchivedTitle(count: 1, profile: "Work") == "Delete Work's 1 archived conversation?")
		#expect(UserInboxView.deleteArchivedTitle(count: nil, profile: nil) == "Delete all archived conversations?",
			"no number while pages are unread")
		#expect(UserInboxView.deleteArchivedTitle(count: nil, profile: "Work") == "Delete all of Work's archived conversations?")
	}
}

@MainActor
struct UserInboxRowLabelTests {
	@Test func aRowReadsItsSenderKindSubjectAndUnreadState() {
		var row = UserInboxConversation(
			thread: 1, profile: "/p", subject: "What next?", latest: 1, senderKind: .agent, sender: "Echo", kind: .question,
			preview: "", latestAtMs: 0, messages: 1, unread: true, archived: false, recipient: nil)
		#expect(UserInboxRow.label(row) == "Echo, Question, What next?, unread")
		row.kind = .fyi
		row.unread = false
		row.senderKind = .user
		#expect(UserInboxRow.label(row) == "You, What next?")
	}

	@Test func aPreviewDropsTheMarkdownOfAnAgentOrTheUserButNotOfASubscription() {
		var conversation = UserInboxConversation(
			thread: 1, profile: "/p", subject: "Build 7", latest: 1, senderKind: .agent, sender: "Echo", kind: .fyi,
			preview: "", latestAtMs: 0, messages: 1, unread: false, archived: false, recipient: nil)
		conversation.preview = "**Build 7** failed:\nsee [the run](https://example.invalid/7)"
		#expect(UserInboxRow.preview(conversation) == "Build 7 failed: see the run")
		conversation.senderKind = .user
		#expect(UserInboxRow.preview(conversation) == "Build 7 failed: see the run")
		// The core's preview is the body's start, cut anywhere.
		conversation.preview = "Build 7 failed: see [the run](https://exa"
		#expect(UserInboxRow.preview(conversation) == "Build 7 failed: see the run", "cut inside a link's target")
		conversation.preview = "Build 7 failed: see [the r"
		#expect(UserInboxRow.preview(conversation) == "Build 7 failed: see the r", "cut inside a link's text")
		conversation.preview = "**Build 7 failed** in **tests/inbox "
		#expect(UserInboxRow.preview(conversation) == "Build 7 failed in tests/inbox", "cut inside bold")
		conversation.preview = "Build 7 failed in `tests/in"
		#expect(UserInboxRow.preview(conversation) == "Build 7 failed in tests/in", "cut inside code")
		conversation.senderKind = .subscription
		conversation.preview = "* 3 _failed_\n# done"
		#expect(UserInboxRow.preview(conversation) == "* 3 _failed_ # done", "a program's output, as it came, on one line")
	}
}
