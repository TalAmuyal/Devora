import CoreBindings

/// The user inbox (`devora-user-inbox`): what agents send the user, read and answered as conversations. Its calls go
/// off the main actor: the core's database sits behind a lock the agents' own messages take too.
extension Store {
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
}
