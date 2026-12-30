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

	/// The user's own new conversation comes in as any new message does: first, read.
	@Test func aConversationTheUserStartedGoesFirstLikeAnyNewOne() {
		let shown = [row(2, latest: 20), row(1, latest: 10)]
		var started = row(5, latest: 50)
		started.senderKind = .user
		started.sender = "You"
		started.recipient = "Echo"
		let merged = UserInboxRows.merge(shown: shown, fresh: [started, row(2, latest: 20)])
		#expect(merged.met)
		#expect(threads(merged.rows) == [5, 2, 1])
		#expect(merged.rows[0].recipient == "Echo")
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
		row.kind = .suggestion
		#expect(UserInboxRow.label(row) == "Echo, Suggestion, What next?, unread")
		row.kind = .fyi
		row.unread = false
		row.senderKind = .user
		#expect(UserInboxRow.label(row) == "You, What next?")
		// A conversation the user started reads "To" its agent whenever the user wrote last, after the agent's answers too.
		row.recipient = "Echo"
		#expect(UserInboxRow.label(row) == "To Echo, What next?")
		row.senderKind = .agent
		#expect(UserInboxRow.label(row) == "Echo, What next?")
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
		conversation.preview = "Status:\n- build green"
		#expect(UserInboxRow.preview(conversation) == "Status: build green", "a message's lines, on one line")
		conversation.senderKind = .subscription
		conversation.preview = "* 3 _failed_\n# done"
		#expect(UserInboxRow.preview(conversation) == "* 3 _failed_ # done", "a program's output, as it came, on one line")
	}
}

@MainActor
struct UserInboxNewConversationTests {
	private func agent(_ name: String, _ profile: String, running: Bool = true) -> UserInboxAgent {
		UserInboxAgent(name: name, profilePath: "/p/\(profile)", inboxProfile: "/real/\(profile)", profileName: profile, running: running)
	}

	private var agents: [UserInboxAgent] {
		[agent("Bravo", "Devora"), agent("Vitus", "Devora", running: false), agent("Ada", "Work"), agent("Vera", "Work"), agent("Ada", "Devora")]
	}

	@Test func toSuggestsTheAgentsWhoseNameStartsWithWhatsTypedTheFilteredProfilesFirst() {
		#expect(UserInboxRecipient.suggestions(agents, typed: "", profile: nil).isEmpty, "nothing until something is typed")
		#expect(UserInboxRecipient.suggestions(agents, typed: "v", profile: nil).map(\.name) == ["Vitus", "Vera"])
		#expect(UserInboxRecipient.suggestions(agents, typed: "V", profile: "/real/Work").map(\.name) == ["Vera", "Vitus"])
		#expect(UserInboxRecipient.suggestions(agents, typed: "a", profile: "/real/Devora").map(\.profileName) == ["Devora", "Work"])
		#expect(UserInboxRecipient.suggestions(agents, typed: "x", profile: nil).isEmpty)
		#expect(UserInboxRecipient.suggestions(agents, typed: "bravo", profile: nil).isEmpty, "a chosen agent's completion")
		#expect(UserInboxRecipient.suggestions(agents, typed: "Ada", profile: nil).count == 2, "a shared name still to choose")
		#expect(UserInboxRecipient.suggestions(agents, typed: "Ada (Work)", profile: nil).isEmpty)
	}

	@Test func tabInToFillsInTheTopSuggestionUnlessNoneShowsOrTheArrowsMovedThroughThem() {
		let tab = { (typed: String, profile: String?, arrowed: Bool) in
			UserInboxRecipient.tabCompletion(agents, typed: typed, profile: profile, arrowed: arrowed)
		}
		#expect(tab("v", nil, false) == "Vitus")
		#expect(tab("v", "/real/Work", false) == "Vera", "the filtered profile's first")
		#expect(tab("ada", "/real/Devora", false) == "Ada (Devora)", "with its profile, when its name is shared")
		#expect(tab("v", nil, true) == nil, "a row the arrows highlighted isn't known: Return takes it")
		#expect(tab("", nil, false) == nil, "no suggestions: Tab moves on")
		#expect(tab("x", nil, false) == nil)
		#expect(tab("Bravo", nil, false) == nil, "already chosen")
	}

	@Test func aKeptNewMessageToAnAgentSinceDeletedIsRefusedAsATypedNameWouldBe() {
		// Kept across a relaunch, To still reads "Echo", whom no profile has any more.
		#expect(UserInboxRecipient.resolve("Echo", among: agents, profile: nil)
			== .refused("No agent is named Echo. Choose one from the list."))
		#expect(UserInboxRecipient.resolve("Ve", among: agents, profile: nil) == .incomplete, "unless a name starts with it")
	}

	@Test func aSuggestionCompletesToItsNameOrWithItsProfileWhenTheNameIsShared() {
		#expect(UserInboxRecipient.completion(agents[0], among: agents) == "Bravo")
		#expect(UserInboxRecipient.completion(agents[2], among: agents) == "Ada (Work)")
		#expect(UserInboxRecipient.completion(agents[4], among: agents) == "Ada (Devora)")
	}

	@Test func toNamesOneAgentOrSaysWhyNot() {
		#expect(UserInboxRecipient.resolve("", among: agents, profile: nil) == .incomplete)
		#expect(UserInboxRecipient.resolve("bra", among: agents, profile: nil) == .incomplete, "the start of a name")
		#expect(UserInboxRecipient.resolve("bravo", among: agents, profile: nil) == .agent(agents[0]), "in any case")
		#expect(UserInboxRecipient.resolve(" Ada (Work) ", among: agents, profile: nil) == .agent(agents[2]))
		#expect(UserInboxRecipient.resolve("Ada", among: agents, profile: "/real/Devora") == .agent(agents[4]), "the filter's profile's")
		#expect(UserInboxRecipient.resolve("Ada", among: agents, profile: nil)
			== .refused("More than one profile has an agent named Ada: choose one from the list."))
		#expect(UserInboxRecipient.resolve("Bob", among: agents, profile: nil) == .refused("No agent is named Bob. Choose one from the list."))
	}

	@Test func aConversationTheUserStartedIsItsAgentsAndItsRowSaysWhoItsTo() {
		var row = UserInboxConversation(
			thread: 9, profile: "/p", subject: "Release notes", latest: 9, senderKind: .user, sender: "You", kind: nil,
			preview: "Draft them?", latestAtMs: 0, messages: 1, unread: false, archived: false, recipient: "Bravo")
		#expect(UserInboxRow.sender(row) == "To Bravo")
		#expect(UserInboxRow.label(row) == "To Bravo, Release notes")
		row.recipient = nil
		#expect(UserInboxRow.sender(row) == "You", "the user's reply in an agent's conversation")

		let first = UserInboxMessage(
			id: 9, profile: "/p", thread: 9, senderKind: .user, sender: "You", kind: nil, subject: "Release notes",
			body: "Draft them?", createdAtMs: 0, read: true, archived: false, recipient: "Bravo")
		#expect(UserInboxModel.agent(of: first) == "Bravo")
	}

	@Test func devorasOwnMessageHasNoAgentToReplyTo() {
		let report = UserInboxMessage(
			id: 3, profile: "/p", thread: 3, senderKind: .devora, sender: "Devora", kind: .fyi, subject: "Please report it",
			body: "Devora couldn't read a message from Claude Code.", createdAtMs: 0, read: false, archived: false, recipient: nil)
		#expect(UserInboxModel.agent(of: report) == nil, "so the conversation has no reply bar")
	}

	@Test func aConversationOpensOnTheLaterOfTheUsersLastMessageAndTheLastTheyRead() {
		func message(_ id: Int64, user: Bool = false, read: Bool) -> UserInboxMessage {
			UserInboxMessage(
				id: id, profile: "/p", thread: 1, senderKind: user ? .user : .agent, sender: user ? "You" : "Bravo", kind: .fyi,
				subject: "Plan", body: "\(id)", createdAtMs: 0, read: read, archived: false, recipient: nil)
		}
		#expect(UserInboxModel.lastKnown([message(1, read: true), message(2, read: true), message(3, read: false)]) == 2)
		#expect(UserInboxModel.lastKnown([message(1, read: true), message(2, user: true, read: true), message(3, read: false)]) == 2)
		#expect(
			UserInboxModel.lastKnown([message(1, read: false), message(2, user: true, read: false), message(3, read: false)]) == 2,
			"the user's own message is known, whatever its mark")
		#expect(UserInboxModel.lastKnown([message(1, read: true), message(2, read: true)]) == 2, "all read: the last one")
		#expect(UserInboxModel.lastKnown([message(1, read: false), message(2, read: false)]) == nil, "nothing known: the start")
	}

	@Test func onlyAScrollTakesTheUserFromTheConversationsEnd() {
		func at(_ offset: CGFloat, content: CGFloat = 1000, view: CGFloat = 300) -> UserInboxScrollGeometry {
			UserInboxScrollGeometry(offset: offset, content: content, view: view)
		}
		func after(_ was: Bool, _ old: UserInboxScrollGeometry, _ new: UserInboxScrollGeometry) -> Bool {
			UserInboxScrollGeometry.userAtEnd(was: was, from: old, to: new)
		}
		let end = at(700)
		#expect(!after(true, end, at(600)), "scrolled up")
		#expect(after(true, end, at(680)), "a nudge is still at the end")
		#expect(after(false, at(600), end), "scrolled back down")
		#expect(after(true, end, at(700, content: 1100)), "a message arrived")
		#expect(after(true, end, at(700, view: 200)), "the reply bar grew")
		#expect(after(true, end, at(710, content: 1200, view: 250)), "laid out again, the offset with it")
		#expect(!after(false, at(400), at(400, content: 1100)), "reading above the end, a message arrived")
		#expect(after(false, at(0), at(0, content: 280)), "it all fits")
	}

	@Test func aNewMessageIsEmptyUntilSomethingIsWritten() {
		#expect(UserInboxNewMessage(to: " ", subject: "\n", body: "").isEmpty)
		#expect(!UserInboxNewMessage(to: "Bra").isEmpty)
		#expect(!UserInboxNewMessage(body: "Hi").isEmpty)
	}
}
