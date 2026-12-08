import CoreBindings
import Foundation

/// The inbox's drafts, kept in the core's `user-inbox.db` across a relaunch: each conversation's reply and the new
/// message. A change is written 250 ms after the last, as the chat's drafts are, and at once by `flushUserInboxDrafts`
/// (a quit, another conversation, a send). Only what changed in this run is written, so a quit before the inbox was
/// opened leaves the stored drafts as they are.
extension Store {
	/// Reads the stored drafts once a run, when the inbox opens; a draft already changed in this run keeps its text.
	public func readUserInboxDrafts() async {
		guard !userInboxDraftsRead, let core else { return }
		// Set before the reads, so a second call while they're out doesn't read again over what was written meanwhile.
		userInboxDraftsRead = true
		let drafts: [UserInboxDraft]
		let stored: UserInboxNewMessageDraft?
		do {
			drafts = try await call("user_inbox_drafts") { try core.userInboxDrafts() }
			stored = try await call("user_inbox_new_message") { try core.userInboxNewMessage() }
		} catch {
			userInboxDraftsRead = false
			return
		}
		for draft in drafts where !unsavedUserInboxDrafts.contains(draft.thread) { userInboxDrafts[draft.thread] = draft.text }
		if !unsavedUserInboxNewMessage, let stored {
			userInboxNewMessage = UserInboxNewMessage(to: stored.to, subject: stored.subject, body: stored.body)
		}
	}

	public func setUserInboxDraft(thread: Int64, text: String) {
		guard userInboxDrafts[thread, default: ""] != text else { return }
		userInboxDrafts[thread] = text.isEmpty ? nil : text
		unsavedUserInboxDrafts.insert(thread)
		saveUserInboxDraftsLater()
	}

	/// The new message as typed, or nil to discard it.
	public func setUserInboxNewMessage(_ message: UserInboxNewMessage?) {
		let message = message.flatMap { $0 == UserInboxNewMessage() ? nil : $0 }
		guard userInboxNewMessage != message else { return }
		userInboxNewMessage = message
		unsavedUserInboxNewMessage = true
		saveUserInboxDraftsLater()
	}

	/// Writes what changed now, cancelling the pending write; false, with a banner, when a write failed (what failed
	/// stays to be written).
	@discardableResult
	public func flushUserInboxDrafts() -> Bool {
		userInboxDraftSave?.cancel()
		userInboxDraftSave = nil
		guard let core else { return true }
		var saved = true
		for thread in unsavedUserInboxDrafts.sorted() {
			let text = userInboxDrafts[thread] ?? ""
			if (try? call("user_inbox_set_draft", { try core.userInboxSetDraft(thread: thread, text: text) })) != nil {
				unsavedUserInboxDrafts.remove(thread)
			} else {
				saved = false
			}
		}
		if unsavedUserInboxNewMessage {
			let message = userInboxNewMessage ?? UserInboxNewMessage()
			let draft = UserInboxNewMessageDraft(to: message.to, subject: message.subject, body: message.body)
			if (try? call("user_inbox_set_new_message", { try core.userInboxSetNewMessage(draft: draft) })) != nil {
				unsavedUserInboxNewMessage = false
			} else {
				saved = false
			}
		}
		return saved
	}

	/// A reply of `text` was sent: its draft goes, unless the user has written more since.
	public func sentUserInboxReply(thread: Int64, text: String) {
		guard userInboxDrafts[thread] == text, let core else { return }
		guard (try? call("user_inbox_clear_draft_if", { try core.userInboxClearDraftIf(thread: thread, text: text) })) != nil
		else { return }
		userInboxDrafts[thread] = nil
		unsavedUserInboxDrafts.remove(thread)
	}

	/// Conversations deleted in the core, whose drafts it deleted with them.
	public func forgetUserInboxDrafts(_ threads: [Int64]) {
		for thread in threads {
			userInboxDrafts[thread] = nil
			unsavedUserInboxDrafts.remove(thread)
		}
	}

	private func saveUserInboxDraftsLater() {
		userInboxDraftSave?.cancel()
		userInboxDraftSave = Task { [weak self] in
			do { try await Task.sleep(for: .milliseconds(250)) } catch { return }
			self?.flushUserInboxDrafts()
		}
	}
}
