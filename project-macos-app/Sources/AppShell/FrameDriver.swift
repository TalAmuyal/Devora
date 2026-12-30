import AppKit
import QuartzCore
import Store
import SwiftUI

/// Folds the store's pending core events once per display frame (ADR-010), from the window's display link, and on a
/// fallback clock when the link doesn't fire (`FoldFallback`).
///
/// The link only runs while events are pending, so an idle window doesn't wake the main thread every frame.
struct FrameDriver: NSViewRepresentable {
	let store: Store

	func makeNSView(context: Context) -> FrameDriverView {
		FrameDriverView(store: store)
	}

	func updateNSView(_ view: FrameDriverView, context: Context) {}
}

final class FrameDriverView: NSView {
	private let store: Store
	private let fallback: FoldFallback
	private var link: CADisplayLink?

	init(store: Store) {
		self.store = store
		fallback = FoldFallback(store: store, clock: FoldFallback.timer(every: FoldFallback.interval))
		super.init(frame: .zero)
	}

	@available(*, unavailable)
	required init?(coder: NSCoder) { fatalError() }

	override func viewDidMoveToWindow() {
		super.viewDidMoveToWindow()
		// The link retains its target, so it must go when the view leaves its window.
		link?.invalidate()
		link = nil
		fallback.cancel()
		store.requestFrame = nil
		// A pending frame request dies with the link, and the inbox only requests one when it was empty, so fold now.
		store.foldPending()
		guard window != nil else { return }
		let link = displayLink(target: self, selector: #selector(tick(_:)))
		link.isPaused = true
		link.add(to: .main, forMode: .common)
		self.link = link
		store.requestFrame = { [weak link, fallback] in
			link?.isPaused = false
			fallback.requested()
		}
	}

	@objc private func tick(_ link: CADisplayLink) {
		link.isPaused = true
		fallback.linkTicked()
		store.foldPending()
	}
}

/// Folds the store's pending events on a clock of its own while the display link doesn't fire: with the display off, or
/// for a window that isn't displayed, the link stands still, and the app's state would stand still with it (a tab the core
/// opened would never appear in it).
///
/// The link stays the normal path: a tick that comes after the link has ticked folds nothing. Both run on the main actor,
/// and `Store.foldPending` drains the whole inbox, in order, so neither can fold an event twice or out of order.
/// At most one clock runs, started when events are pending and stopped once none are.
@MainActor
final class FoldFallback {
	/// Starts a repeating tick and returns what stops it.
	typealias Clock = (_ tick: @escaping @MainActor () -> Void) -> () -> Void

	/// How long the display link has to fold before the fallback does: about six frames.
	static let interval: TimeInterval = 0.1

	static func timer(every interval: TimeInterval) -> Clock {
		{ tick in
			let timer = Timer(timeInterval: interval, repeats: true) { _ in MainActor.assumeIsolated { tick() } }
			RunLoop.main.add(timer, forMode: .common)
			return { timer.invalidate() }
		}
	}

	private let store: Store
	private let clock: Clock
	private var stop: (() -> Void)?
	private var linkTickedSinceLastTick = false

	var isRunning: Bool { stop != nil }

	init(store: Store, clock: @escaping Clock) {
		self.store = store
		self.clock = clock
	}

	/// Events are pending: tick until they have folded, unless the clock already runs.
	func requested() {
		guard stop == nil else { return }
		linkTickedSinceLastTick = false
		stop = clock { [weak self] in self?.tick() }
	}

	/// The display link folded: the next tick leaves the folding to it.
	func linkTicked() {
		linkTickedSinceLastTick = true
	}

	func cancel() {
		stop?()
		stop = nil
	}

	private func tick() {
		if linkTickedSinceLastTick {
			linkTickedSinceLastTick = false
		} else {
			store.foldPending()
		}
		if !store.hasPendingEvents { cancel() }
	}
}
