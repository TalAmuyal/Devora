@testable import AppShell
import CoreBindings
import Foundation
import Store
import TestSupport
import Testing

/// The fallback fold, on a real store with no display link: the test ticks its clock by hand.
@MainActor
@Suite(.timeLimit(.minutes(1)))
struct FoldFallbackTests {
	/// A clock the test ticks; it counts how often it was started and stopped.
	@MainActor
	final class Clock {
		var ticks: [@MainActor () -> Void] = []
		var stops = 0

		var clock: FoldFallback.Clock {
			{ [unowned self] tick in
				ticks.append(tick)
				return { [unowned self] in MainActor.assumeIsolated { stops += 1 } }
			}
		}

		func tick() { ticks.last?() }
	}

	private func store() throws -> Store {
		let log = try AppLog.open(path: FileManager.default.temporaryDirectory.appending(path: "fold-\(UUID()).log").path)
		return Store(configPath: "/nonexistent/config.json", state: .inMemory, log: log)
	}

	/// Opens a shell with the fallback as the store's only way to fold, and returns once its clock runs: the store has asked
	/// for a fold. Nothing but the clock's ticks drains the inbox from then on; the shell's events may still be arriving.
	private func openShellWithTheClockRunning(_ store: Store, _ fallback: FoldFallback) async throws {
		store.requestFrame = { fallback.requested() }
		store.dispatch(.openShell)
		try await eventually { fallback.isRunning }
	}

	@Test func eventsFoldWithNoDisplayLinkTickAndTheClockStopsOnceNoneArePending() async throws {
		let store = try store()
		let clock = Clock()
		let fallback = FoldFallback(store: store, clock: clock.clock)
		try await openShellWithTheClockRunning(store, fallback)
		#expect(store.app.window.tabs.isEmpty, "Nothing folds before the clock ticks")

		try await eventually {
			clock.tick()
			return store.app.window.tabs.count == 1
		}
		try await eventually {
			clock.tick()
			return !fallback.isRunning
		}
		#expect(!store.hasPendingEvents && clock.stops == clock.ticks.count, "Every clock started stops once nothing is pending")
	}

	@Test func aTickAfterTheDisplayLinkTickedLeavesTheFoldingToIt() async throws {
		let store = try store()
		let clock = Clock()
		let fallback = FoldFallback(store: store, clock: clock.clock)
		try await openShellWithTheClockRunning(store, fallback)

		fallback.linkTicked()
		clock.tick()
		#expect(store.hasPendingEvents && store.app.window.tabs.isEmpty, "The tick after a link tick folds nothing")
		#expect(fallback.isRunning, "and keeps the clock while events are pending")

		try await eventually {
			clock.tick()
			return store.app.window.tabs.count == 1
		}
	}

	@Test func atMostOneClockRuns() async throws {
		let store = try store()
		let clock = Clock()
		let fallback = FoldFallback(store: store, clock: clock.clock)
		fallback.requested()
		fallback.requested()
		#expect(clock.ticks.count == 1, "A second request while the clock runs starts no other")
		fallback.cancel()
		#expect(!fallback.isRunning && clock.stops == 1)
	}
}
