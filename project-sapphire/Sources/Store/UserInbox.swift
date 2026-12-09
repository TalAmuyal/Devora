import Foundation
import CoreBindings

extension UserInboxSubscription: BatchSubscription {}

/// What the user inbox comes to for the toolbar button and the tab: its unread counts, or why there's no inbox this
/// run (its file couldn't be opened, `devora-ffi`'s `user_inbox.rs`), which the button and the tab say.
public enum UserInboxStatus: Equatable, Sendable {
	case loading
	case counts(UserInboxCounts)
	case unavailable(String)

	public var unread: UInt32 {
		if case .counts(let counts) = self { counts.unread } else { 0 }
	}
}

/// The user inbox (`devora-user-inbox`): what agents send the user, read and answered as conversations. Its calls go
/// off the main actor: the core's database sits behind a lock the agents' own messages take too.
extension Store {
	/// Follows the inbox's counts from the core's own events: the counts at once, then after every change, whoever made
	/// it. Each change also bumps `userInboxRevision`, which an open inbox reads what's new on.
	func pullUserInbox(_ core: DevoraCore) -> Task<Void, Never>? {
		let subscription: UserInboxSubscription
		do {
			subscription = try core.subscribeUserInbox()
		} catch {
			// The core reported it when it opened the inbox; the button and the tab say it from here.
			userInboxStatus = .unavailable(Self.describe(error))
			return nil
		}
		return Task.detached { [weak self] in
			do {
				for try await batch in Batches(subscription) {
					for case .changed(let counts) in batch {
						await MainActor.run { [weak self] in self?.receivedUserInbox(counts) }
					}
				}
			} catch {
				await MainActor.run { [weak self] in
					self?.showError("the user inbox's events stopped: \(Self.describe(error))")
				}
			}
		}
	}

	private func receivedUserInbox(_ counts: UserInboxCounts) {
		userInboxStatus = .counts(counts)
		userInboxRevision += 1
	}

	/// One page of the inbox's conversations, newest first; nil, with a banner, when the call failed.
	public func userInboxConversations(_ page: UserInboxPage) async -> [UserInboxConversation]? {
		guard let core else { return nil }
		return try? await call("user_inbox_list") { try core.userInboxList(page: page) }
	}

	/// A conversation's messages, oldest first; nil, with a banner, when the call failed.
	public func userInboxThread(_ thread: Int64) async -> [UserInboxMessage]? {
		guard let core else { return nil }
		return try? await call("user_inbox_thread") { try core.userInboxThread(thread: thread) }
	}

	/// The message a conversation is bookmarked at (`markUserInboxNewFrom`), or `.none` without a bookmark; nil, with a
	/// banner, when the call failed.
	public func userInboxBookmark(_ thread: Int64) async -> Int64?? {
		guard let core else { return nil }
		do {
			return .some(try await call("user_inbox_bookmark") { try core.userInboxBookmark(thread: thread) })
		} catch {
			return nil
		}
	}

	/// Bookmarks a conversation at one of its messages: it and what follows stay unread until the conversation is marked
	/// read; false, with a banner, when it failed.
	@discardableResult
	public func markUserInboxNewFrom(thread: Int64, message: Int64) async -> Bool {
		guard let core else { return false }
		return (try? await call("user_inbox_mark_new_from") { try core.userInboxMarkNewFrom(thread: thread, message: message) }) != nil
	}

	/// The user's reply in a conversation, which its agent is told of. Answers why it was refused (an agent deleted
	/// since), which the reply bar shows in place of a banner, or nil once sent.
	public func replyInUserInbox(thread: Int64, body: String) async -> String? {
		guard let core else { return "the core isn't running" }
		do {
			_ = try await core.userInboxReply(thread: thread, body: body)
			return nil
		} catch {
			return Self.describe(error)
		}
	}

	/// A new conversation with the agent `agent` of the profile at `profile`, which the agent is told of.
	public func startUserInboxConversation(profile: String, agent: String, subject: String, body: String) async -> UserInboxStart {
		guard let core else { return .refused("the core isn't running") }
		do {
			let started = try await core.userInboxStart(profilePath: profile, agent: agent, subject: subject, body: body)
			return .started(thread: started.thread, notTold: started.notTold)
		} catch {
			return .refused(Self.describe(error))
		}
	}

	/// Every profile's agents, for a new message's To: by name in each profile, the profiles in their order, with
	/// whether each runs now. A profile whose agents couldn't be listed is left out, with a banner.
	public func userInboxAgents() async -> [UserInboxAgent] {
		guard let core else { return [] }
		let running = Set(runningAgents.running.map { inboxKey(profile: $0.profilePath, name: $0.name) })
		var agents: [UserInboxAgent] = []
		for profile in profiles {
			guard let spaces = try? await call("list_agent_spaces", { try core.listAgentSpaces(profilePath: profile.path) }) else { continue }
			for space in spaces.sorted(by: { $0.name.localizedStandardCompare($1.name) == .orderedAscending }) where space.error == nil {
				let key = inboxKey(profile: profile.path, name: space.name)
				agents.append(UserInboxAgent(
					name: space.name, profilePath: profile.path, inboxProfile: key.profile, profileName: profile.name,
					running: running.contains(key)))
			}
		}
		return agents
	}

	/// Marks a whole conversation read or unread; false, with a banner, when it failed.
	@discardableResult
	public func markUserInbox(thread: Int64, read: Bool) async -> Bool {
		guard let core else { return false }
		return (try? await call(read ? "user_inbox_mark_read" : "user_inbox_mark_unread") {
			try read ? core.userInboxMarkRead(thread: thread) : core.userInboxMarkUnread(thread: thread)
		}) != nil
	}

	/// Archives a conversation, or moves it back to the inbox; false, with a banner, when it failed.
	@discardableResult
	public func archiveInUserInbox(thread: Int64, archived: Bool) async -> Bool {
		guard let core else { return false }
		return (try? await call("user_inbox_set_archived") { try core.userInboxSetArchived(thread: thread, archived: archived) }) != nil
	}

	/// Deletes a conversation for good; false, with a banner, when it failed.
	@discardableResult
	public func deleteInUserInbox(thread: Int64) async -> Bool {
		guard let core else { return false }
		return (try? await call("user_inbox_delete") { try core.userInboxDelete(thread: thread) }) != nil
	}

	/// Deletes every archived conversation, of one profile or of all; how many went, or nil, with a banner.
	public func deleteArchivedInUserInbox(profile: String?) async -> UInt32? {
		guard let core else { return nil }
		return try? await call("user_inbox_delete_archived") { try core.userInboxDeleteArchived(profile: profile) }
	}
}

/// What starting a conversation came to: its thread, with why its agent wasn't told when it couldn't be (the message
/// is stored, so the conversation opens and says so), or why it was refused (no such agent), with nothing stored.
public enum UserInboxStart: Equatable {
	case started(thread: Int64, notTold: String?)
	case refused(String)
}

/// An agent a new message can go to.
public struct UserInboxAgent: Equatable, Identifiable, Sendable {
	public let name: String
	/// Its profile's path as registered, which the core takes, and as the inbox keys it.
	public let profilePath: String
	public let inboxProfile: String
	public let profileName: String
	public let running: Bool
	public var id: String { "\(inboxProfile)/\(name)" }

	public init(name: String, profilePath: String, inboxProfile: String, profileName: String, running: Bool) {
		self.name = name
		self.profilePath = profilePath
		self.inboxProfile = inboxProfile
		self.profileName = profileName
		self.running = running
	}
}

/// A new message being written: who to (as typed), its subject and its text.
public struct UserInboxNewMessage: Equatable, Sendable {
	public var to = ""
	public var subject = ""
	public var body = ""
	public init(to: String = "", subject: String = "", body: String = "") {
		self.to = to
		self.subject = subject
		self.body = body
	}
	public var isEmpty: Bool { [to, subject, body].allSatisfy { $0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty } }
}

extension Store {
	/// The inbox's profiles go by their canonical path; this is how the list names one: the registered profile's name,
	/// or, for a profile removed since, its directory's.
	public func userInboxProfileName(_ path: String) -> String {
		profiles.first { inboxKey(profile: $0.path, name: "").profile == path }?.name ?? (path as NSString).lastPathComponent
	}

	/// A registered profile's path as the inbox keys it.
	public func userInboxProfilePath(_ profile: Profile) -> String {
		inboxKey(profile: profile.path, name: "").profile
	}
}
