import CoreBindings
import AppKit
import Foundation
import Layers
import Observation
import Store

/// The inbox tab: the list of conversations, the one selected with its messages, and the reply being written.
///
/// The list follows the inbox without reloading it. Only new messages add to it (an agent's, a subscription's, or the
/// user's own, a new conversation's among them), and only the user changes its flags or deletes, here; so a change
/// from elsewhere is new messages, which bring their conversations to the top. On each change the model reads from the top until it meets a conversation it shows as it is
/// (`UserInboxRows.merge`), and the user's own actions update their rows at once. Archived is the exception: a new
/// message takes its conversation out of the archive, which reading from the top can't see, so it reads the pages it
/// shows again.
@MainActor
@Observable
final class UserInboxModel {
	static let layerName = "user-inbox"
	/// Rows per page; the list asks for the next as its end comes into view.
	static let pageSize: UInt32 = 50

	private(set) var rows: [UserInboxConversation] = []
	private(set) var hasMore = false
	private(set) var loaded = false
	var filter: UserInboxFilter = .inbox { didSet { if filter != oldValue { restart() } } }
	/// The profile shown, by its canonical path, or every profile.
	var profile: String? { didSet { if profile != oldValue { restart() } } }

	private(set) var selected: Int64?
	/// The selected conversation's messages, oldest first.
	private(set) var messages: [UserInboxMessage] = []
	/// The first message under the "New" divider, the conversation's bookmark: where the user marked it (Mark "New" from
	/// Here), or the first that came while it was open; nil without one.
	private(set) var newFrom: Int64?
	/// Where the open conversation is to scroll: on opening, to the last message the user knows (`lastKnown`); then to
	/// its end when the user's reply is sent, or a message arrives while they are there (`userAtEnd`).
	private(set) var scrollRequest: UserInboxScrollRequest?
	/// The last scroll the conversation's view made, and how many it has made, for the bridge.
	@ObservationIgnored private(set) var scrolled: (request: UserInboxScrollRequest, count: Int)?
	/// Whether any of the "New" divider is in the conversation view's visible part, as the view last measured it; nil
	/// while no divider is shown. For the bridge: `scrolled` says a scroll was made, this says where the view ended up.
	@ObservationIgnored var dividerVisible: Bool?
	/// Whether the user is at the open conversation's end, where a message that arrives is followed; above it, they are
	/// reading, and the view stays where it is.
	@ObservationIgnored private var userAtEnd = false
	/// For the bridge, as the conversation's view last measured, nil before it did: its scroll geometry, and how far below
	/// the visible top the last scroll's message is (negative above it).
	@ObservationIgnored private(set) var scrollGeometry: UserInboxScrollGeometry?
	@ObservationIgnored var scrolledMessageTop: CGFloat?

	/// The conversation's view scrolled, or was laid out in another size.
	func scrollGeometryChanged(from old: UserInboxScrollGeometry, to new: UserInboxScrollGeometry) {
		scrollGeometry = new
		// Drawn before its messages are read, the view is empty, which measures as at its end.
		guard !messages.isEmpty else { return }
		userAtEnd = UserInboxScrollGeometry.userAtEnd(was: userAtEnd, from: old, to: new)
	}

	/// The view scrolled as `request` asked.
	func didScroll(_ request: UserInboxScrollRequest) {
		scrolled = (request, (scrolled?.count ?? 0) + 1)
	}
	/// Why the last reply was refused (its agent deleted since); cleared by the next send or selection.
	private(set) var replyRefusal: String?
	private(set) var sending = false
	/// The global `agent.enter-sends` and `agent.prompt-editor`, which the composers follow: the inbox has no profile.
	/// Read again on each focus.
	private(set) var composerSettings = ComposerSettings.standard
	/// What the delete alert asks about; nil while it's closed.
	var confirming: Deletion?

	/// Whether the right pane holds the new message being written (`Store.userInboxNewMessage`).
	private(set) var composing = false
	/// Every profile's agents, for the new message's To; read each time it opens.
	private(set) var agents: [UserInboxAgent] = []
	/// Why the new message was refused (no such agent); cleared by the next Send.
	private(set) var startRefusal: String?
	/// Cancel's question, with something written: keep it as a draft, or discard it.
	var confirmingCancel = false
	/// Bumped by Shift+Tab in the new message's text, and by Control+k at the top of its Neovim editor, for the pane to
	/// focus Subject.
	private(set) var subjectFocusRequests = 0
	/// Whether an arrow key moved through To's suggestions since To was last edited (`UserInboxRecipient.tabCompletion`).
	@ObservationIgnored private var toArrowed = false

	enum Deletion: Equatable {
		case conversation(Int64)
		/// `count` is nil while the list has pages not read yet, which may hold more.
		case archived(count: Int?, profile: String?)
	}

	@ObservationIgnored let store: Store
	@ObservationIgnored let composer = ComposerFocus()
	/// The new message's text.
	@ObservationIgnored let newMessageComposer = ComposerFocus()
	/// The user's own subscriptions: the empty pane's card, the Manage sheet, and a subscription conversation's footer.
	let subscriptions: UserSubscriptionsModel
	/// Bumped by each reload, so a slower, earlier read can't land after it.
	@ObservationIgnored private var generation = 0

	init(store: Store) {
		self.store = store
		subscriptions = UserSubscriptionsModel(store: store)
		newMessageComposer.onEdge = { [weak self] direction in
			if direction == .up { self?.subjectFocusRequests += 1 }
		}
		// Each only while its editor is the one shown: Neovim's notice may arrive after the user switched.
		composer.onEscape = { [weak self] in
			if self?.composing == false { self?.escaped() }
		}
		newMessageComposer.onEscape = { [weak self] in
			if self?.composing == true { self?.escaped() }
		}
		follow()
		Task { await store.readUserInboxDrafts() }
		Task { await reload() }
		Task { [subscriptions] in await subscriptions.start() }
	}

	/// Follows `Store.userInboxRevision` whether or not the tab is shown, so a message that comes while another tab is
	/// active still goes under the "New" divider. One read at a time; a change during one reads again after it.
	private func follow() {
		withObservationTracking { _ = store.userInboxRevision } onChange: { [weak self] in
			Task { @MainActor [weak self] in
				guard let self else { return }
				follow()
				await revisionChanged()
			}
		}
	}

	@ObservationIgnored private var changing = false
	@ObservationIgnored private var changedAgain = false

	private func revisionChanged() async {
		if changing {
			changedAgain = true
			return
		}
		changing = true
		repeat {
			changedAgain = false
			await changed()
		} while changedAgain
		changing = false
	}

	var selectedConversation: UserInboxConversation? { rows.first { $0.thread == selected } }

	/// The agent the selected conversation is with, whom a reply goes to: the one that started it, or the one the user
	/// started it with (the core's `conversation_agent`); nil for a subscription's or Devora's own.
	var replyTo: String? { messages.first.flatMap(Self.agent) }

	/// What the reply's `/` and `@` complete for: the agent the selected conversation is with, as the inbox lists it.
	var replyCompletion: ComposerCompletion? {
		guard let first = messages.first, let name = Self.agent(of: first),
			let agent = agents.first(where: { $0.name == name && $0.inboxProfile == first.profile })
		else { return nil }
		return ComposerCompletion(profilePath: agent.profilePath, agent: agent.name, store: store)
	}

	/// What the new message's `/` and `@` complete for: the agent To names, once it names one.
	var newMessageCompletion: ComposerCompletion? {
		guard case .agent(let agent) = recipient else { return nil }
		return ComposerCompletion(profilePath: agent.profilePath, agent: agent.name, store: store)
	}

	/// The agent a conversation is with, from its first message.
	static func agent(of first: UserInboxMessage) -> String? {
		switch first.senderKind {
		case .agent: first.sender
		case .user: first.recipient
		case .subscription, .devora: nil
		}
	}

	/// Whether the selected conversation has anything to mark unread: one the user started has nothing until its agent
	/// writes.
	var canMarkUnread: Bool { messages.contains { $0.senderKind != .user } }

	var draft: String {
		get { selected.flatMap { store.userInboxDrafts[$0] } ?? "" }
		set { if let selected { store.setUserInboxDraft(thread: selected, text: newValue) } }
	}

	var canSend: Bool { !sending && !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

	// MARK: Reading

	func reload() async {
		generation += 1
		let generation = generation
		let wanted = max(UInt32(rows.count), Self.pageSize)
		var fresh: [UserInboxConversation] = []
		var more = true
		while more, fresh.count < wanted {
			guard let page = await store.userInboxConversations(page(before: fresh.last?.latest)) else { return }
			guard generation == self.generation else { return }
			fresh += page
			more = page.count == Self.pageSize
		}
		rows = fresh
		hasMore = more
		loaded = true
		await selectionChanged()
	}

	/// A new filter: the list from its top.
	private func restart() {
		rows = []
		Task { await reload() }
	}

	/// The next page, once the list's end is in view.
	func more() async {
		guard hasMore, let last = rows.last else { return }
		let generation = generation
		guard let page = await store.userInboxConversations(page(before: last.latest)), generation == self.generation else { return }
		rows += page.filter { row in !rows.contains { $0.thread == row.thread } }
		hasMore = page.count == Self.pageSize
	}

	/// The inbox changed (`Store.userInboxRevision`): brings in what's new.
	func changed() async {
		guard loaded else { return }
		if filter == .archived { return await reload() }
		let generation = generation
		var fresh: [UserInboxConversation] = []
		var merged: (rows: [UserInboxConversation], met: Bool)
		repeat {
			guard let page = await store.userInboxConversations(page(before: fresh.last?.latest)), generation == self.generation else { return }
			fresh += page
			merged = UserInboxRows.merge(shown: rows, fresh: fresh)
			if page.count < Self.pageSize { break }
		} while !merged.met
		let shown = Dictionary(rows.map { ($0.thread, $0.latest) }, uniquingKeysWith: { first, _ in first })
		rows = merged.rows
		if let selected, fresh.contains(where: { $0.thread == selected && shown[selected] != $0.latest }) {
			if opening == selected {
				arrivedWhileOpening = true
			} else {
				await readThread(.arriving)
			}
		}
	}

	private func page(before: Int64?) -> UserInboxPage {
		UserInboxPage(profile: profile, filter: filter, before: before, limit: Self.pageSize)
	}

	/// The tab has the keys again: the settings may have changed since.
	func focus() {
		Task {
			guard let settings = await store.configSettings(profilePath: nil) else { return }
			composerSettings = await ComposerSettings(settings)
		}
		// Without a reply bar, nothing of the tab's takes the keys, which mustn't reach another tab's terminal; the new
		// message's view focuses its own fields.
		if composing { return }
		if composer.isAttached { composer.focus() } else { NSApp.keyWindow?.makeFirstResponder(nil) }
	}

	// MARK: Selection

	/// Opens a conversation, which marks it read unless it's bookmarked; nil closes the right pane.
	func select(_ thread: Int64?) async {
		// Opening a conversation leaves the new message, which stays as a draft.
		if thread != nil { composing = false }
		guard thread != selected else { return }
		store.flushUserInboxDrafts()
		selected = thread
		newFrom = nil
		replyRefusal = nil
		messages = []
		(scrollGeometry, scrolledMessageTop) = (nil, nil)
		await selectionChanged()
		// The reply completes for the conversation's agent, found among the agents (`replyCompletion`), read afresh as
		// the new message reads them.
		if thread != nil { agents = await store.userInboxAgents() }
	}

	private func selectionChanged() async {
		guard let selected else { return }
		guard rows.contains(where: { $0.thread == selected }) else {
			self.selected = nil
			messages = []
			newFrom = nil
			return
		}
		opening = selected
		arrivedWhileOpening = false
		let opened = await readThread(.opening)
		// Another conversation was opened meanwhile: that open goes on.
		guard opening == selected, self.selected == selected else { return }
		opening = nil
		// Only a conversation read in full, its bookmark included, and found without one is marked read: a failed read
		// mustn't take the bookmark away.
		if opened, newFrom == nil { await markRead(true) }
		if arrivedWhileOpening {
			arrivedWhileOpening = false
			await readThread(.arriving)
		}
	}

	/// The conversation being opened, while its reads are under way; what arrives meanwhile is read after them
	/// (`arrivedWhileOpening`), since until then nothing counts as shown and every message would read as new.
	@ObservationIgnored private var opening: Int64?
	@ObservationIgnored private var arrivedWhileOpening = false

	/// Why the selected conversation is read: it's opening, messages are arriving while it's open, or the user's reply
	/// was sent.
	private enum Reading { case opening, arriving, sent }

	/// Reads the selected conversation, opening on its bookmark's divider if it has one; messages arriving while it's
	/// open go under the divider, which becomes its bookmark, and leave it unread until the user has seen them (Escape).
	/// The view follows them when the user is at the conversation's end.
	/// False when the conversation or its bookmark couldn't be read (a banner says why), or another was selected meanwhile.
	@discardableResult
	private func readThread(_ reading: Reading) async -> Bool {
		guard let thread = selected, let read = await store.userInboxThread(thread), thread == selected else { return false }
		let arriving = reading == .arriving
		if reading == .opening {
			guard let bookmark = await store.userInboxBookmark(thread), thread == selected else { return false }
			newFrom = bookmark
		}
		// The reply took the bookmark with it, in the core.
		if reading == .sent { newFrom = nil }
		let shown = Set(messages.map(\.id))
		if arriving, newFrom == nil, let first = read.first(where: { !shown.contains($0.id) && $0.senderKind != .user }) {
			newFrom = first.id
			await store.markUserInboxNewFrom(thread: thread, message: first.id)
		}
		let lastShown = messages.last?.id
		messages = read
		guard let last = read.last?.id else { return true }
		switch reading {
		case .opening:
			let known = Self.lastKnown(read)
			// By the choice, until the view has made this scroll and measures where the user is.
			userAtEnd = known == last
			requestScroll(to: known.map { .message($0) } ?? .start)
		case .arriving where last == lastShown || !userAtEnd: break
		case .arriving, .sent: requestScroll(to: .end)
		}
		return true
	}

	/// Where a conversation opens, as a chat app opens one: on the last message the user knows, the later of their own
	/// last message and the last they had read (by the read marks as they stood before this open), whose top is put at
	/// the view's top with what they haven't read under it. With nothing unread that is the last message, and the view
	/// stops at its end. Nil, the conversation's start, when the user knows none of it. A bookmark has no rule of its
	/// own: what follows it is unread, so its divider comes right under the message chosen, unless the user marked it
	/// above a message of their own.
	static func lastKnown(_ messages: [UserInboxMessage]) -> Int64? {
		messages.last { $0.senderKind == .user || $0.read }?.id
	}

	/// Each request is new, even to the same place: the conversation's view is made again each time it opens, and
	/// scrolls on a change of request, or on appearing to one it hasn't made (`didScroll`), since the request may come
	/// first.
	private func requestScroll(to place: UserInboxScrollRequest.Place) {
		scrollRequest = UserInboxScrollRequest(place: place, serial: (scrollRequest?.serial ?? 0) + 1)
	}

	/// Whether Mark "New" from Here has anything to mark from `message` on: a message not the user's.
	func canMarkNew(from message: Int64) -> Bool {
		messages.contains { $0.id >= message && $0.senderKind != .user }
	}

	/// Mark "New" from Here: `message` and what follows are unread, what came before read, and the divider moves there;
	/// opening the conversation keeps it so until Escape. On the user's own message it starts from the next one not theirs.
	func markNew(from message: Int64) async {
		guard let thread = selected,
			let from = messages.first(where: { $0.id >= message && $0.senderKind != .user })?.id,
			await store.markUserInboxNewFrom(thread: thread, message: message), thread == selected
		else { return }
		newFrom = from
		update(thread) { $0.unread = true }
	}

	/// Escape: clears the "New" divider, marking the conversation read, then closes the right pane; from the reply bar
	/// too, since its draft is kept with its conversation. False once there's nothing left to close, or while the reply
	/// bar keeps Escape (an input method composing in it, or Neovim, which passes it on from Normal mode: `escaped`).
	func escape() -> Bool {
		if (composing ? newMessageComposer : composer).keepsEscape { return false }
		return escaped()
	}

	/// Escape's action, once nothing in the editor wants the key.
	@discardableResult
	private func escaped() -> Bool {
		if composing {
			cancelCompose()
			return true
		}
		if newFrom != nil {
			newFrom = nil
			Task { await markRead(true) }
			return true
		}
		guard selected != nil else { return false }
		Task { await select(nil) }
		return true
	}

	/// Whether the right pane is the empty one, with its New Message… button.
	private var offersNewMessage: Bool {
		if case .unavailable = store.userInboxStatus { return false }
		return !composing && selected == nil
	}

	func handle(_ key: KeyPress) -> Bool {
		if key.keyCode == KeyCode.escape, key.modifiers.isEmpty { return escape() }
		if offersNewMessage, key.characters == "n", key.modifiers.isEmpty {
			Task { await compose() }
			return true
		}
		guard composing else { return composer.handle(key) }
		// Also out of Neovim, which keeps Escape: from the subject, Escape cancels the new message.
		if key.keyCode == KeyCode.tab, key.modifiers == .shift, newMessageComposer.isFocused, !newMessageComposer.isComposing {
			subjectFocusRequests += 1
			return true
		}
		return newMessageComposer.handle(key)
	}

	// MARK: The new message

	var newMessage: UserInboxNewMessage {
		get { store.userInboxNewMessage ?? UserInboxNewMessage() }
		set { store.setUserInboxNewMessage(newValue) }
	}

	/// Who the To field names, among every profile's agents, the inbox's profile's first.
	var recipient: UserInboxRecipient { UserInboxRecipient.resolve(newMessage.to, among: agents, profile: profile) }
	var toSuggestions: [UserInboxAgent] { UserInboxRecipient.suggestions(agents, typed: newMessage.to, profile: profile) }

	func editTo(_ to: String) {
		toArrowed = false
		newMessage.to = to
	}

	func arrowedInTo() { toArrowed = true }

	/// Tab in To: fills in what `UserInboxRecipient.tabCompletion` says, keeping the focus there; false when it fills in
	/// nothing, for Tab to move on.
	func tabInTo() -> Bool {
		guard let completion = UserInboxRecipient.tabCompletion(agents, typed: newMessage.to, profile: profile, arrowed: toArrowed)
		else { return false }
		editTo(completion)
		return true
	}

	/// To names an agent and there's something to say; the subject may be left empty ("[no subject]").
	var canStart: Bool {
		guard !sending, case .agent = recipient else { return false }
		return !newMessage.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
	}

	/// New Message…: the right pane holds the new message, its draft if there is one, with the agents read afresh.
	func compose() async {
		await select(nil)
		startRefusal = nil
		composing = true
		agents = await store.userInboxAgents()
	}

	/// Cancel: with nothing written it just closes; else it asks whether to keep a draft or discard it.
	func cancelCompose() {
		if newMessage.isEmpty {
			discardDraft()
		} else {
			confirmingCancel = true
		}
	}

	func keepDraft() {
		confirmingCancel = false
		store.flushUserInboxDrafts()
		composing = false
	}

	func discardDraft() {
		confirmingCancel = false
		store.setUserInboxNewMessage(nil)
		store.flushUserInboxDrafts()
		composing = false
	}

	/// Send: starts the conversation and opens it. A message stored but whose agent couldn't be told still opens, saying
	/// why above its reply bar; a refused one (no such agent) stays here, with the reason.
	func start() async {
		guard canStart, case .agent(let agent) = recipient else { return }
		let message = newMessage
		// What's sent is written first, so a pending write can't bring it back as a draft after the send clears it.
		store.flushUserInboxDrafts()
		sending = true
		startRefusal = nil
		let result = await store.startUserInboxConversation(
			profile: agent.profilePath, agent: agent.name, subject: message.subject, body: message.body)
		sending = false
		switch result {
		case .refused(let reason):
			startRefusal = reason
		case .started(let thread, let notTold):
			if store.userInboxNewMessage == message {
				store.setUserInboxNewMessage(nil)
				store.flushUserInboxDrafts()
			}
			composing = false
			// The new conversation is in the inbox, under every profile's or its own.
			if filter == .archived { filter = .inbox }
			if let profile, profile != agent.inboxProfile { self.profile = nil }
			await reload()
			await select(thread)
			replyRefusal = notTold
		}
	}

	// MARK: Actions

	/// Marks the open conversation read, which clears its bookmark, or unread (Mark as Unread), which leaves a bookmark
	/// where it is: everything from it on is unread already.
	func markRead(_ read: Bool) async {
		guard let thread = selected else { return }
		if read { newFrom = nil }
		guard await store.markUserInbox(thread: thread, read: read) else { return }
		update(thread) { $0.unread = !read }
	}

	func setArchived(_ archived: Bool) async {
		guard let thread = selected, await store.archiveInUserInbox(thread: thread, archived: archived) else { return }
		if filter == .all {
			update(thread) { $0.archived = archived }
		} else {
			remove(thread)
		}
	}

	func confirmDelete() {
		guard let thread = selected else { return }
		confirming = .conversation(thread)
	}

	/// The archived conversations listed, which Delete All Archived deletes: the profile's, under a profile filter.
	var archivedCount: Int { rows.filter(\.archived).count }

	func confirmDeleteArchived() {
		confirming = .archived(count: hasMore ? nil : archivedCount, profile: profile)
	}

	func delete(_ deletion: Deletion) async {
		confirming = nil
		switch deletion {
		case .conversation(let thread):
			// A pending write landing after the core's delete would be refused, with a banner, for a draft being deleted.
			store.flushUserInboxDrafts()
			guard await store.deleteInUserInbox(thread: thread) else { return }
			remove(thread)
			store.forgetUserInboxDrafts([thread])
		case .archived(_, let profile):
			store.flushUserInboxDrafts()
			guard await store.deleteArchivedInUserInbox(profile: profile) != nil else { return }
			let gone = rows.filter(\.archived).map(\.thread)
			gone.forEach(remove)
			store.forgetUserInboxDrafts(gone)
		}
	}

	func send() async {
		guard canSend, let thread = selected else { return }
		let text = draft
		store.flushUserInboxDrafts()
		sending = true
		replyRefusal = await store.replyInUserInbox(thread: thread, body: text)
		sending = false
		guard replyRefusal == nil else { return }
		store.sentUserInboxReply(thread: thread, text: text)
		if thread == selected { await readThread(.sent) }
	}

	private func update(_ thread: Int64, _ change: (inout UserInboxConversation) -> Void) {
		guard let index = rows.firstIndex(where: { $0.thread == thread }) else { return }
		change(&rows[index])
	}

	private func remove(_ thread: Int64) {
		rows.removeAll { $0.thread == thread }
		if selected == thread {
			selected = nil
			messages = []
			newFrom = nil
		}
	}
}

/// How the list takes in what's new, without reloading.
enum UserInboxRows {
	/// `fresh` is the list read from the top; the rows above the first one shown as it is (the same conversation at the
	/// same latest message) are new or changed, and go first, newest first, in place of their old rows. `met` says
	/// whether that row was reached, past which nothing changed; until it is, the next page is to be read.
	static func merge(shown: [UserInboxConversation], fresh: [UserInboxConversation]) -> (rows: [UserInboxConversation], met: Bool) {
		let shownLatest = Dictionary(shown.map { ($0.thread, $0.latest) }, uniquingKeysWith: { first, _ in first })
		guard let meet = fresh.firstIndex(where: { shownLatest[$0.thread] == $0.latest }) else {
			// Every row read is new: the shown rows follow them, but for those they replace.
			let threads = Set(fresh.map(\.thread))
			return (fresh + shown.filter { !threads.contains($0.thread) }, shown.isEmpty)
		}
		let changed = fresh[..<meet]
		let threads = Set(changed.map(\.thread))
		return (Array(changed) + shown.filter { !threads.contains($0.thread) }, true)
	}
}

/// A scroll the open conversation asks for.
struct UserInboxScrollRequest: Equatable {
	/// Not the end by its last message: the New divider above a message shares its row's id, and a scroll to that id stops
	/// at the divider's bottom, with the message below the view.
	enum Place: Equatable {
		case start, end
		/// The message's top at the view's top.
		case message(Int64)
	}

	let place: Place
	let serial: Int

	var message: Int64? { if case .message(let id) = place { id } else { nil } }
}

/// Where a conversation's scroll view is, in points.
struct UserInboxScrollGeometry: Equatable {
	/// How close to the end counts as at it: as in the agents' chats (`TranscriptScrollView.followSlack`).
	static let endSlack: CGFloat = 24

	let offset: CGFloat
	let content: CGFloat
	let view: CGFloat

	func isAtEnd(within slack: CGFloat) -> Bool { offset + view >= content - slack }

	/// Whether the user is at the end after a change, given whether they were. Only a scroll takes them away from it: a
	/// message that arrives, a taller reply bar or a smaller window moves the end, not them. A scroll is told by the
	/// offset changing alone, not by its phases, which a click in the scroller's track doesn't have.
	static func userAtEnd(was: Bool, from old: Self, to new: Self) -> Bool {
		if new.isAtEnd(within: endSlack) { return true }
		let scrolled = new.offset != old.offset && new.content == old.content && new.view == old.view
		return was && !scrolled
	}
}
