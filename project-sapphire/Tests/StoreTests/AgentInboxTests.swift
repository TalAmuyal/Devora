import CoreBindings
import Foundation
import Store
import Testing
import TestSupport

// A paused agent's inbox through the store: the read goes through its space, and publishes what it comes to, which
// the store keeps by the agent's canonical profile (a temporary directory's `/var` is `/private/var`).
@Test(.timeLimit(.minutes(1))) @MainActor func aPausedAgentsInboxIsReadThroughTheStoreWhichKeepsItsSummary() async throws {
	let fixture = try Fixture()
	let profile = try fixture.makeProfile("agents")
	let store = Store(configPath: fixture.configPath, state: .inMemory, log: try fixture.log())
	let core = try DevoraCore(configPath: fixture.configPath, statePath: nil, log: fixture.log())
	let creation = try core.createAgentSpace(
		profilePath: profile,
		form: AgentCreationForm(name: "Delta", role: nil, repos: [], inputs: [:], keepCodingInstructions: true, model: nil, githubIdentity: nil, introEntry: nil, sections: [], template: nil))
	while !(try await creation.events.nextBatch(max: 100)).contains(where: { if case .done = $0 { true } else { false } }) {}
	try creation.events.close()
	// Queued from outside, as a source would: the agent isn't running, so it waits in its space.
	try await core.notifyAgent(profilePath: profile, name: "Delta", subject: "PR #7", line: "ci passed", pointer: nil)

	let inbox = try #require(await store.agentInbox(profile: profile, name: "Delta"))
	#expect(inbox.subscriptions.isEmpty)
	#expect(inbox.queued.map(\.line) == ["ci passed"])
	try await eventually { store.inboxSummary(profile: profile, name: "Delta") == InboxSummary(subscriptions: 0, queued: 1, attention: 0) }
	let worded = try inboxWording(inbox: inbox, nowMs: inbox.queued[0].arrivedAt + 8_000)
	#expect(worded.arrivals == ["8s ago"])
	#expect(worded.widget == "1 queued")
	#expect(worded.attention == nil)
	#expect(try inboxSummaryLine(summary: InboxSummary(subscriptions: 5, queued: 1, attention: 2)) == "5 subscriptions · 1 queued · 2 need attention")

	#expect(await store.removeAgentSubscription(profile: profile, name: "Delta", id: 1, message: nil) == false)
	#expect(store.errorBanners.visible.last?.message.contains("There is no subscription #1 any more.") == true)

	let dropped = await store.dropAgentQueued(profile: profile, name: "Delta", id: inbox.queued[0].id)
	#expect(dropped)
	try await eventually { store.inboxSummary(profile: profile, name: "Delta") == InboxSummary(subscriptions: 0, queued: 0, attention: 0) }
	let again = await store.dropAgentQueued(profile: profile, name: "Delta", id: inbox.queued[0].id)
	#expect(again == false)
	#expect(store.errorBanners.visible.last?.message.contains("isn't queued any more") == true)
	try await core.shutdownAgents()
}

@MainActor private final class FakeMonitor: SystemMonitor {
	var changed: (@MainActor (SystemState) -> Void)?
	func start(_ changed: @escaping @MainActor (SystemState) -> Void) {
		self.changed = changed
		changed(SystemState(online: true, attended: true, awake: true))
	}
}

// The store tells the core what the monitor says, once per change.
@Test @MainActor func theStoreTellsTheCoreTheMacsStateAsItsMonitorSaysIt() async throws {
	let fixture = try Fixture()
	let store = Store(configPath: fixture.configPath, state: .inMemory, log: try fixture.log())
	let monitor = FakeMonitor()
	store.watchSystem(monitor)
	#expect(store.systemState == SystemState(online: true, attended: true, awake: true))
	monitor.changed?(SystemState(online: true, attended: false, awake: true))
	#expect(store.systemState == SystemState(online: true, attended: false, awake: true))
	// The core's state is the process's: leave it as every other test expects it.
	monitor.changed?(SystemState(online: true, attended: true, awake: true))
	#expect(store.systemState == SystemState(online: true, attended: true, awake: true))
}
