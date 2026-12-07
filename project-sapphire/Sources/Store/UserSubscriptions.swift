import Foundation
import CoreBindings

extension UserSubscriptionsSubscription: BatchSubscription {}

/// The user's own subscriptions (`devora-core`'s `user_subscriptions`): pull requests, commands and timers that report
/// into the user inbox. They exist only with the inbox, so the same reason makes both unavailable.
extension Store {
	/// Follows the subscriptions' summary from the core's own events: at once, then after every change of them or of
	/// their health. Each change also bumps `userSubscriptionsRevision`, which an open list reads again on.
	func pullUserSubscriptions(_ core: DevoraCore) -> Task<Void, Never>? {
		let subscription: UserSubscriptionsSubscription
		do {
			subscription = try core.subscribeUserSubscriptions()
		} catch {
			// The inbox's own status says why there is none.
			return nil
		}
		return Task.detached { [weak self] in
			do {
				for try await batch in Batches(subscription) {
					for case .changed(let summary) in batch {
						await MainActor.run { [weak self] in self?.receivedUserSubscriptions(summary) }
					}
				}
			} catch {
				await MainActor.run { [weak self] in
					self?.showError("the user's subscriptions' events stopped: \(Self.describe(error))")
				}
			}
		}
	}

	private func receivedUserSubscriptions(_ summary: InboxSummary) {
		userSubscriptionsSummary = summary
		userSubscriptionsRevision += 1
	}

	/// The user's subscriptions, each with its health; nil, with a banner, when the call failed.
	public func userSubscriptions() async -> Inbox? {
		guard let core else { return nil }
		do {
			return try await core.listUserSubscriptions()
		} catch {
			_ = shown(error, of: "list_user_subscriptions")
			return nil
		}
	}

	/// Subscribes the user. Answers why it was refused (the form's input breaks a rule), which the form shows in place
	/// of a banner, or nil once subscribed.
	public func subscribeUser(profile: String, subject: String, source: UserSource) async -> String? {
		guard let core else { return "the core isn't running" }
		do {
			_ = try await core.subscribeUser(profilePath: profile, subject: subject, source: source)
			return nil
		} catch {
			return Self.describe(error)
		}
	}

	/// Removes the user's subscription; false, with a banner, when it failed.
	@discardableResult
	public func removeUserSubscription(_ id: Int64) async -> Bool {
		guard let core else { return false }
		do {
			try await core.removeUserSubscription(id: id)
			return true
		} catch {
			_ = shown(error, of: "remove_user_subscription")
			return false
		}
	}
}
