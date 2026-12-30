import Observation

/// Keeps something in step with observable state: calls `apply` with what `value` reads, and again after each change of
/// what it read, until cancelled or released.
///
/// App logic follows the store with this, from the object that owns it, never from a view's `onChange` or `task(id:)`:
/// SwiftUI can skip a view's last change (a quit that never finished), and a handler that only keeps something in step
/// doesn't heal on a later update, since it runs again only when the value changes again. Each call reads the value as
/// it is then, so the last one applied is always the current one.
///
/// Like `onChange`, it acts on the main actor's next turn after a change, not at it, and changes made in between are
/// applied as one.
///
/// Never create one in a view's `init`: SwiftUI may run it more than once, and the first read, made while SwiftUI
/// evaluates the view, makes the caller depend on what it read (the window's content was built again after each
/// change of the appearance, and set it back). Create it in an object the view keeps, from its `task` or later.
@MainActor
final class Following {
	/// Reads the value, observed, and returns what applies it, which runs unobserved; nil once cancelled.
	private var read: (() -> () -> Void)?

	/// `initial` applies the value as it is now too; else the first call is for the first change. A change back to the
	/// value last applied, before it was seen, calls nothing.
	init<Value: Equatable>(
		_ value: @escaping @MainActor () -> Value, initial: Bool = true, apply: @escaping @MainActor (Value) -> Void
	) {
		var last: Value?
		var started = false
		read = {
			let current = value()
			return {
				if started, current == last { return }
				let first = !started
				started = true
				last = current
				if !first || initial { apply(current) }
			}
		}
		observe()
	}

	func cancel() { read = nil }

	private func observe() {
		guard let read else { return }
		let apply = withObservationTracking(read) { [weak self] in
			Task { @MainActor [weak self] in self?.observe() }
		}
		apply()
	}
}
