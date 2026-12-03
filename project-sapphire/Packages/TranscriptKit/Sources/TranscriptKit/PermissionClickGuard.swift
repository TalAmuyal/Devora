import Foundation

/// Keeps a click that was meant for something else from answering a permission question: for a moment after a card's
/// buttons come on screen, clicks on them are dropped, as browsers do for their permission prompts. A card can land
/// under the pointer as it's clicked, when its row is inserted or scrolled into view.
///
/// The keys that answer (⌘Y, ⌘N, ⌘⇧Y) are deliberate and don't come through here. A card on screen for a while that
/// something pushes under the pointer isn't guarded.
@MainActor
final class PermissionClickGuard {
	/// How long a card's buttons ignore clicks after they come on screen.
	static let delay: Duration = .milliseconds(500)

	let delay: Duration
	private let now: () -> ContinuousClock.Instant
	/// When each question's buttons were first on screen, by its request ID.
	private var shown: [String: ContinuousClock.Instant] = [:]

	init(delay: Duration, now: @escaping () -> ContinuousClock.Instant) {
		self.delay = delay
		self.now = now
	}

	/// The app's guard: `delay`, or under `DEVORA_TEST_MODE` the seconds `DEVORA_TEST_PERMISSION_CLICK_DELAY` gives, for
	/// the XCUITests, whose clicks have no timing: 0 where a test clicks a button, a long one where it shows a click
	/// dropped.
	convenience init(environment: [String: String]) {
		self.init(delay: Self.delay(in: environment), now: { ContinuousClock.now })
	}

	static func delay(in environment: [String: String]) -> Duration {
		guard environment["DEVORA_TEST_MODE"] == "1", let seconds = environment["DEVORA_TEST_PERMISSION_CLICK_DELAY"].flatMap(Double.init),
			seconds >= 0, seconds.isFinite
		else { return delay }
		return .milliseconds(Int64(seconds * 1000))
	}

	/// The question's buttons are on screen: its delay starts, the first time.
	func noteShown(_ question: String) {
		if shown[question] == nil { shown[question] = now() }
	}

	/// Whether a click on one of the question's buttons answers it. A click can only reach buttons that are on screen, so
	/// one on a card not yet noted as shown starts its delay and is dropped like any early click: whatever the tracking
	/// missed, the buttons work half a second later.
	func accepts(_ question: String) -> Bool {
		guard let since = shown[question] else {
			shown[question] = now()
			return false
		}
		return now() - since >= delay
	}

	/// Drops the questions that are gone, so a transcript's guard holds only the cards it shows.
	func keep(_ questions: Set<String>) {
		shown = shown.filter { questions.contains($0.key) }
	}
}
