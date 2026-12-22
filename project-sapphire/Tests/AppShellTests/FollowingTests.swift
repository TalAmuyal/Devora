@testable import AppShell
import Observation
import Testing
import TestSupport

@MainActor
struct FollowingTests {
	/// Several changes before it runs again: what it applies last is the value as it ends, which a handler of a skipped
	/// change never gets.
	@Test func itEndsOnTheLastValue() async throws {
		let state = Followed()
		var applied: [Int] = []
		let following = Following({ state.value }) { applied.append($0) }
		defer { following.cancel() }
		#expect(applied == [0], "the value as it is now")
		state.value = 1
		state.value = 2
		state.other = "read by no one"
		try await eventually { applied.last == 2 }
		state.value = 3
		try await eventually { applied.last == 3 }
		#expect(applied == applied.sorted(), "in order: \(applied)")
	}

	@Test func nothingIsAppliedOnceCancelled() async throws {
		let state = Followed()
		var applied: [Int] = []
		let following = Following({ state.value }) { applied.append($0) }
		following.cancel()
		state.value = 1
		// A follower started after the change, whose own call shows the change was delivered.
		var seen: [Int] = []
		let witness = Following({ state.value }) { seen.append($0) }
		defer { witness.cancel() }
		state.value = 2
		try await eventually { seen.last == 2 }
		#expect(applied == [0])
	}
}

@MainActor
@Observable
private final class Followed {
	var value = 0
	var other = ""
}
