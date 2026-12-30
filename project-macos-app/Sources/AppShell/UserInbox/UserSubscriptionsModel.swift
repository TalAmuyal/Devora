import CoreBindings
import Foundation
import Observation
import Store

/// The user's own subscriptions as the inbox shows them: the card on the empty pane (from the store's summary), the
/// Manage sheet with the list and the subscribe form, and the removal asked in an alert.
@MainActor
@Observable
final class UserSubscriptionsModel {
	enum Kind: String, CaseIterable {
		case pullRequest = "Pull Request"
		case command = "Command"
		case timer = "Timer"
	}

	/// The subscribe form's fields, as typed.
	struct Form: Equatable {
		var kind = Kind.pullRequest
		var subject = ""
		var pullRequest = ""
		var command = ""
		var everySeconds = "60"
		var once = false
		/// Each line the command prints is a keyed message, to its key's own conversation (the core's `structured.rs`).
		var structured = false
		var at = Date.now.addingTimeInterval(3600)
		/// The profile's path as the inbox keys it.
		var profile: String?
	}

	let store: Store
	/// Whether the Manage sheet is up, and whether it shows the form rather than the list.
	var managing = false
	var subscribing = false
	var form = Form()
	/// Why the core refused the form, shown in it.
	private(set) var refusal: String?
	/// While a subscribe is in flight: the first of a run waits for the login shell (seconds, 30 at most). The form
	/// can't be changed or cancelled meanwhile, since the core can't drop a subscribe it has been asked for; a
	/// subscription the user didn't mean to keep is removed from the list.
	private(set) var busy = false
	/// The subscriptions and their health, read at the start and after every change.
	private(set) var inbox: Inbox?
	/// The subscription whose removal the alert asks about.
	var removing: InboxSubscription?
	@ObservationIgnored private var following = false
	/// How a subscribe reaches the core (the store); a test holds it to see the form while one is in flight.
	@ObservationIgnored var subscribeUser: (_ profile: String, _ subject: String, _ source: UserSource) async -> String?

	init(store: Store) {
		self.store = store
		subscribeUser = { await store.subscribeUser(profile: $0, subject: $1, source: $2) }
	}

	var summary: InboxSummary? { store.userSubscriptionsSummary }

	/// Opens the sheet on the list; `profile` is the inbox's profile filter, the form's first choice.
	func manage(profile: String?) async {
		// The profiles as they are now, for the form's pop-up: one may have been added since they were last listed.
		await store.listProfiles()
		form = Form(profile: profile ?? store.profiles.first.map(store.userInboxProfilePath))
		refusal = nil
		subscribing = summary?.subscriptions == 0
		managing = true
		await load()
	}

	/// Starts following the subscriptions, with a first read.
	func start() async {
		follow()
		await load()
	}

	func load() async {
		inbox = await store.userSubscriptions()
	}

	/// Reads the list again on each change, for the sheet and the conversation footer.
	private func follow() {
		guard !following else { return }
		following = true
		withObservationTracking { _ = store.userSubscriptionsRevision } onChange: { [weak self] in
			Task { @MainActor [weak self] in
				guard let self else { return }
				self.following = false
				self.follow()
				await self.load()
			}
		}
	}

	func startSubscribing() {
		refusal = nil
		subscribing = true
	}

	func cancelForm() {
		guard !busy else { return }
		refusal = nil
		if inbox?.subscriptions.isEmpty ?? true { managing = false } else { subscribing = false }
	}

	var canSubscribe: Bool {
		guard !busy, form.profile != nil, !form.subject.trimmingCharacters(in: .whitespaces).isEmpty else { return false }
		switch form.kind {
		case .pullRequest: return !form.pullRequest.trimmingCharacters(in: .whitespaces).isEmpty
		case .command: return !form.command.trimmingCharacters(in: .whitespaces).isEmpty
		case .timer: return true
		}
	}

	/// What the form asks for; a number of seconds that isn't one is refused here, everything else by the core.
	var source: UserSource? {
		switch form.kind {
		case .pullRequest: return .pullRequest(pull: form.pullRequest)
		case .command:
			guard let seconds = UInt64(form.everySeconds.trimmingCharacters(in: .whitespaces)) else { return nil }
			return .command(command: form.command, everySeconds: seconds, once: form.once, structured: form.structured)
		case .timer: return .timer(atMs: UInt64(max(0, form.at.timeIntervalSince1970 * 1000)))
		}
	}

	/// Subscribes; the form stays up with the refusal when the core says no, and goes back to the list once it's done.
	func subscribe() async {
		guard canSubscribe, let profile = form.profile else { return }
		guard let source else {
			refusal = "Run it again after a whole number of seconds."
			return
		}
		busy = true
		let refused = await subscribeUser(profile, form.subject, source)
		busy = false
		if let refused {
			refusal = refused
			return
		}
		form = Form(profile: profile)
		refusal = nil
		subscribing = false
		await load()
	}

	/// Removes what the alert asked about; the caller reads `removing` before the alert's dismissal clears it.
	func confirmRemoval(of subscription: InboxSubscription) async {
		removing = nil
		await store.removeUserSubscription(subscription.id)
		await load()
	}

	/// The subscription a conversation's messages come from: they're sent as "Subscription #N" (`devora-core`'s
	/// `user_subscriptions`); nil once it has ended or been removed.
	func subscription(sentAs sender: String) -> InboxSubscription? {
		inbox?.subscriptions.first { "Subscription #\($0.id)" == sender }
	}

	func done() {
		managing = false
		subscribing = false
		refusal = nil
	}
}
