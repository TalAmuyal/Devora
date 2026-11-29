import CoreBindings
import Foundation
import Synchronization
import Testing

@testable import Store

@MainActor
@Suite(.timeLimit(.minutes(1)))
struct RunningAgentsTests {
	/// A held quit finishes from this call, so the last change, the one that empties the set, must reach it too.
	@Test func everyChangeOfTheRunningAgentsIsToldTheLastOneIncluded() async throws {
		let fixture = try Fixture()
		let store = Store(configPath: fixture.configPath, state: .inMemory, log: try fixture.log())
		// The core's own chat loop would also set the running agents (its snapshot's, none), so it's stopped first.
		store.agentChats?.cancel()
		await store.agentChats?.value
		let told = Told()
		store.runningAgentsChanged = { told.values.append(store.runningAgents) }
		let echo = { (activity: AgentActivity) in
			RunningAgents(total: 1, running: [RunningAgent(profilePath: "/profile", name: "Echo", tab: 1, activity: activity)])
		}
		let stopped = RunningAgents(total: 1, running: [])
		let chats = Chats([
			[.running(running: echo(.turn))],
			[.running(running: echo(.turn))],
			[.running(running: echo(.idle))],
			[.running(running: stopped)],
		])
		await store.pullAgentStatuses(from: chats).value
		#expect(told.values == [echo(.turn), echo(.idle), stopped])
	}
}

@MainActor
private final class Told {
	var values: [RunningAgents] = []
}

/// A chat subscription that delivers the given batches, one per pull, then ends.
private final class Chats: BatchSubscription {
	private let batches: Mutex<[[ChatEvent]]>

	init(_ batches: [[ChatEvent]]) {
		self.batches = Mutex(batches)
	}

	func nextBatch(max: UInt32) async throws -> [ChatEvent] {
		batches.withLock { $0.isEmpty ? [] : $0.removeFirst() }
	}

	func close() throws {}
}
