import CoreBindings
import Foundation
@testable import Store
import Testing
import TestSupport

/// The inbox's drafts through the store, on a state kept in a file: what a relaunch finds of a reply's draft and of the
/// new message.
@MainActor
@Suite(.timeLimit(.minutes(2)))
final class UserInboxDraftsTests {
	private let fixture: Fixture
	private let statePath: String

	init() throws {
		fixture = try Fixture()
		statePath = fixture.root.appending(path: "state/state.db").path
	}

	private func launch() throws -> Store {
		Store(configPath: fixture.configPath, state: .file(path: statePath), log: try fixture.log())
	}

	/// A conversation the user started with Echo, an agent that isn't running.
	private func conversation(_ store: Store) async throws -> Int64 {
		let profile = try fixture.makeProfile("agents")
		let core = try DevoraCore(configPath: fixture.configPath, statePath: nil, log: fixture.log())
		let creation = try core.createAgentSpace(
			profilePath: profile,
			form: AgentCreationForm(name: "Echo", role: nil, repos: [], inputs: [:], keepCodingInstructions: true, model: nil, githubIdentity: nil, introEntry: nil, sections: []),
			launchInputs: [:])
		while !(try await creation.events.nextBatch(max: 100)).contains(where: { if case .done = $0 { true } else { false } }) {}
		try creation.events.close()
		try await core.shutdownAgents()
		guard case .started(let thread, _) = await store.startUserInboxConversation(
			profile: profile, agent: "Echo", subject: "Notes", body: "Draft them.")
		else { throw CancellationError() }
		return thread
	}

	@Test func aDraftAndTheNewMessageOutliveARelaunch() async throws {
		var first: Store? = try launch()
		let thread = try await conversation(first!)
		first!.setUserInboxDraft(thread: thread, text: "Looks good")
		first!.setUserInboxNewMessage(UserInboxNewMessage(to: "Echo", subject: "More", body: String(repeating: "x", count: 5_000)))
		#expect(first!.flushUserInboxDrafts(), "as a quit writes them")
		first = nil

		let second = try launch()
		#expect(second.userInboxDrafts.isEmpty, "read when the inbox opens")
		await second.readUserInboxDrafts()
		#expect(second.userInboxDrafts == [thread: "Looks good"])
		#expect(second.userInboxNewMessage == UserInboxNewMessage(to: "Echo", subject: "More", body: String(repeating: "x", count: 5_000)),
			"longer than a message can be: it's being cut down")
	}

	@Test func aQuitBeforeTheInboxWasOpenedLeavesTheDraftsAsTheyAre() async throws {
		var first: Store? = try launch()
		let thread = try await conversation(first!)
		first!.setUserInboxDraft(thread: thread, text: "Looks good")
		first!.setUserInboxNewMessage(UserInboxNewMessage(to: "Echo"))
		first!.flushUserInboxDrafts()
		first = nil

		var second: Store? = try launch()
		#expect(second!.flushUserInboxDrafts(), "a quit, the inbox never opened")
		second = nil

		let third = try launch()
		await third.readUserInboxDrafts()
		#expect(third.userInboxDrafts == [thread: "Looks good"])
		#expect(third.userInboxNewMessage?.to == "Echo")
	}

	@Test func aSentReplysDraftDoesntComeBackButANewerOneStays() async throws {
		var first: Store? = try launch()
		let thread = try await conversation(first!)
		// Sent within the pending write's 250 ms: the send writes it first, so nothing lands after the clear.
		first!.setUserInboxDraft(thread: thread, text: "Thanks")
		#expect(first!.userInboxDraftSave != nil)
		first!.flushUserInboxDrafts()
		#expect(first!.userInboxDraftSave == nil, "no write left to land after the send")
		#expect(await first!.replyInUserInbox(thread: thread, body: "Thanks") == nil)
		first!.sentUserInboxReply(thread: thread, text: "Thanks")
		#expect(first!.userInboxDrafts.isEmpty)
		first = nil

		var second: Store? = try launch()
		await second!.readUserInboxDrafts()
		#expect(second!.userInboxDrafts.isEmpty, "the sent reply is no draft")
		second!.setUserInboxDraft(thread: thread, text: "One more")
		second!.flushUserInboxDrafts()
		#expect(await second!.replyInUserInbox(thread: thread, body: "One more") == nil)
		second!.setUserInboxDraft(thread: thread, text: "One more thing")
		second!.sentUserInboxReply(thread: thread, text: "One more")
		#expect(second!.userInboxDrafts == [thread: "One more thing"], "written since the send")
		second!.flushUserInboxDrafts()
		second = nil

		let third = try launch()
		await third.readUserInboxDrafts()
		#expect(third.userInboxDrafts == [thread: "One more thing"])
	}

	@Test func aDeletedConversationsDraftDoesntComeBack() async throws {
		var first: Store? = try launch()
		let thread = try await conversation(first!)
		first!.setUserInboxDraft(thread: thread, text: "Looks good")
		first!.flushUserInboxDrafts()
		#expect(await first!.deleteInUserInbox(thread: thread))
		first!.forgetUserInboxDrafts([thread])
		#expect(first!.flushUserInboxDrafts(), "nothing left to write for it")
		first = nil

		let second = try launch()
		await second.readUserInboxDrafts()
		#expect(second.userInboxDrafts.isEmpty)
	}
}
