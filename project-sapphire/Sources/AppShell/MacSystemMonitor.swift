import AppKit
import CoreBindings
import CoreGraphics
import Network
import Store

/// Whether the Mac reaches the network, as it says once a wake has settled: at a wake the path monitor's last word is
/// from before the sleep, and at a real wake that "satisfied" was reported with the wake, an instant before the path
/// monitor's own "unsatisfied", with the network not back: a subscription's first run could then fail as if online,
/// and be told. So after a wake it is offline until the path monitor's first word after it, or `settlesAfter` without one
/// (a network that stayed up says nothing).
struct NetworkAfterWake {
	static let settlesAfter: Duration = .seconds(5)
	private(set) var pathOnline = true
	private var settling = false

	var online: Bool { pathOnline && !settling }

	mutating func woke() { settling = true }

	mutating func pathSaid(online: Bool) {
		pathOnline = online
		settling = false
	}

	mutating func settled() { settling = false }
}

/// What macOS says of the Mac, for the core's count of an agent's failures and its subscriptions' runs
/// (`Store.watchSystem`): online while the network path is satisfied (`NWPathMonitor`), awake between `NSWorkspace`'s
/// wake and sleep (which a dark wake with the lid closed posts neither of), and attended while it's awake, its screens
/// are awake and its screen isn't locked.
@MainActor
final class MacSystemMonitor: SystemMonitor {
	private let path = NWPathMonitor()
	private var network = NetworkAfterWake()
	/// Counts the wakes, so that the settling time of one that has since ended does nothing.
	private var wakes = 0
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
				self?.network.pathSaid(online: online)
				self?.report()
			}
		}
		path.start(queue: DispatchQueue(label: "dev.devora.sapphire.network-path"))
		let workspace = NSWorkspace.shared.notificationCenter
		observe(workspace, NSWorkspace.willSleepNotification) { $0.awake = false }
		observe(workspace, NSWorkspace.didWakeNotification) { $0.woke() }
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

	private func woke() {
		awake = true
		network.woke()
		wakes += 1
		let wake = wakes
		Task { @MainActor [weak self] in
			try? await Task.sleep(for: NetworkAfterWake.settlesAfter)
			guard let self, self.wakes == wake else { return }
			self.network.settled()
			self.report()
		}
	}

	private func report() {
		changed?(SystemState(online: network.online, attended: awake && screensAwake && unlocked, awake: awake))
	}

	isolated deinit {
		path.cancel()
		for (center, observer) in observers { center.removeObserver(observer) }
	}
}
