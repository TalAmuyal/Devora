import CoreBindings
import Darwin
import Foundation

/// An agent by its canonical profile path and name, as the core publishes its inbox (`ChatEvent::Inbox`).
public struct AgentInboxKey: Hashable, Sendable {
	public let profile: String
	public let name: String
}

extension Store {
	/// What the agent's subscriptions and queue come to, as the core last said; nil until it has (its first read).
	/// Views call it from their body, so the profile's real path is resolved once per path, not on each lookup.
	public func inboxSummary(profile: String, name: String) -> InboxSummary? {
		agentInboxes[inboxKey(profile: profile, name: name)]
	}

	/// The agent as the core keys its inbox: the profile's real path (a temporary directory's `/var` is `/private/var`).
	func inboxKey(profile: String, name: String) -> AgentInboxKey {
		if let canonical = canonicalProfiles[profile] { return AgentInboxKey(profile: canonical, name: name) }
		var resolved = [CChar](repeating: 0, count: Int(PATH_MAX))
		let canonical = realpath(profile, &resolved) != nil ? String(cString: resolved) : profile
		canonicalProfiles[profile] = canonical
		return AgentInboxKey(profile: canonical, name: name)
	}

	/// The agent's subscriptions and the notifications waiting for it; nil when the core couldn't read them, which has its
	/// banner. The read also publishes the agent's summary.
	public func agentInbox(profile: String, name: String) async -> Inbox? {
		guard let core else { return nil }
		do {
			return try await core.agentInbox(profilePath: profile, name: name)
		} catch {
			_ = shown(error, of: "agent_inbox")
			return nil
		}
	}

	/// Removes the agent's subscription `id`, telling the agent, with `message` if the user wrote one; false when the core
	/// refused, which has its banner.
	public func removeAgentSubscription(profile: String, name: String, id: Int64, message: String?) async -> Bool {
		guard let core else { return false }
		let message = message.flatMap { $0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : $0 }
		do {
			try await core.removeAgentSubscription(profilePath: profile, name: name, id: id, message: message)
			return true
		} catch {
			_ = shown(error, of: "remove_agent_subscription")
			return false
		}
	}

	/// Drops the notification `id` queued for the agent, which isn't told; false when the core refused (it went out in a
	/// batch meanwhile), which has its banner.
	public func dropAgentQueued(profile: String, name: String, id: Int64) async -> Bool {
		guard let core else { return false }
		do {
			try await core.dropAgentQueued(profilePath: profile, name: name, id: id)
			return true
		} catch {
			_ = shown(error, of: "drop_agent_queued")
			return false
		}
	}

	func receivedInbox(_ inbox: AgentInbox) {
		let key = inboxKey(profile: inbox.profilePath, name: inbox.name)
		guard agentInboxes[key] != inbox.summary else { return }
		agentInboxes[key] = inbox.summary
	}
}

/// Where the Mac's state comes from (online; attended: awake and unlocked; awake: not asleep), which decides whether an
/// agent's failing subscription asks for the user, and whether subscriptions run at all (`devora-agent-space`'s `inbox`). The app's is macOS's (`MacSystemMonitor`); tests
/// inject their own.
@MainActor
public protocol SystemMonitor: AnyObject {
	/// Starts calling `changed` with the state now, then with each change.
	func start(_ changed: @escaping @MainActor (SystemState) -> Void)
}

extension Store {
	/// Tells the core what `monitor` says of the Mac, from now on; the monitor is kept for as long as the store.
	public func watchSystem(_ monitor: SystemMonitor) {
		systemMonitor = monitor
		monitor.start { [weak self] state in
			guard let self, self.systemState != state else { return }
			self.systemState = state
			// In the log, since what subscriptions did around a sleep is read from it.
			self.logInfo("The Mac is \(state.awake ? "awake" : "asleep"), \(state.online ? "online" : "offline"), \(state.attended ? "attended" : "unattended")")
			do {
				try setSystemState(state: state)
			} catch {
				self.showError("set_system_state failed: \(Self.describe(error))")
			}
		}
	}
}
