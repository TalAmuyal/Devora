import AppKit
import CoreBindings
import CoreGraphics
import Network
import Store

/// What macOS says of the Mac, for the core's count of an agent's failures and its subscriptions' runs
/// (`Store.watchSystem`): online while the network path is satisfied (`NWPathMonitor`), awake between `NSWorkspace`'s
/// wake and sleep (which a dark wake with the lid closed posts neither of), and attended while it's awake, its screens
/// are awake and its screen isn't locked.
@MainActor
final class MacSystemMonitor: SystemMonitor {
	private let path = NWPathMonitor()
	private var online = true
	private var awake = true
	private var screensAwake = true
	private var unlocked = !MacSystemMonitor.lockedAtLaunch()
	private var changed: (@MainActor (SystemState) -> Void)?
	private var observers: [(NotificationCenter, NSObjectProtocol)] = []

	/// The lock is undocumented both ways: the session dictionary's `CGSSessionScreenIsLocked` key at launch, and the
	/// distributed `com.apple.screenIsLocked` and `com.apple.screenIsUnlocked` after it, which report changes only. If
	/// macOS changes either, a locked Mac counts as attended, which is how it was before the core counted at all.
	private static func lockedAtLaunch() -> Bool {
		guard let session = CGSessionCopyCurrentDictionary() as? [String: Any] else { return false }
		return session["CGSSessionScreenIsLocked"] as? Bool ?? false
	}

	func start(_ changed: @escaping @MainActor (SystemState) -> Void) {
		self.changed = changed
		report()
		path.pathUpdateHandler = { [weak self] path in
			let online = path.status == .satisfied
			Task { @MainActor in
				self?.online = online
				self?.report()
			}
		}
		path.start(queue: DispatchQueue(label: "dev.devora.sapphire.network-path"))
		let workspace = NSWorkspace.shared.notificationCenter
		observe(workspace, NSWorkspace.willSleepNotification) { $0.awake = false }
		observe(workspace, NSWorkspace.didWakeNotification) { $0.awake = true }
		observe(workspace, NSWorkspace.screensDidSleepNotification) { $0.screensAwake = false }
		observe(workspace, NSWorkspace.screensDidWakeNotification) { $0.screensAwake = true }
		let distributed = DistributedNotificationCenter.default()
		observe(distributed, Notification.Name("com.apple.screenIsLocked")) { $0.unlocked = false }
		observe(distributed, Notification.Name("com.apple.screenIsUnlocked")) { $0.unlocked = true }
	}

	private func observe(_ center: NotificationCenter, _ name: Notification.Name, _ apply: @escaping @MainActor (MacSystemMonitor) -> Void) {
		let observer = center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
			MainActor.assumeIsolated {
				guard let self else { return }
				apply(self)
				self.report()
			}
		}
		observers.append((center, observer))
	}

	private func report() {
		changed?(SystemState(online: online, attended: awake && screensAwake && unlocked, awake: awake))
	}

	isolated deinit {
		path.cancel()
		for (center, observer) in observers { center.removeObserver(observer) }
	}
}
