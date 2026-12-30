import CoreBindings
import Foundation
import Testing
import TestSupport

@testable import Store

@MainActor
@Suite(.timeLimit(.minutes(2)))
struct GlobalPauseTests {
	@Test func globalPauseFoldsAndKeepsARefusedPromptInTheDraft() async throws {
		let fixture = try Fixture()
		let store = Store(configPath: fixture.configPath, state: .inMemory, log: try fixture.log())
		let core = try #require(store.core)
		try core.dispatch(command: .openSession(title: "Draft", kind: .shell, profilePath: "/profile"))
		let tab = try #require(core.snapshot().window.tabs.first)
		let model = try AgentChat(store: store, core: core, tab: tab, name: "Draft")
		model.apply(.started(chat: Chat(tab: tab.id, generation: 1, phase: .running, turnRunning: false, agentTurn: false, pause: .none, sessionId: "cli", items: [], error: nil, questions: [], usageJson: nil, context: nil, plan: ChatPlan(subscription: nil, windows: [], overage: nil, spend: nil), model: nil, effort: nil, step: nil, command: nil, instructions: ChatInstructions(pending: false, failure: nil, missing: []))))
		model.draft = "Keep this prompt"
		await store.dispatch(.setGlobalPaused(true)).value
		try await eventually { store.app.globalPaused }
		#expect(model.globallyPaused)
		#expect(!model.canSend)
		await model.send()
		#expect(model.draft == "Keep this prompt")
		#expect(model.flushDraft())
		#expect(try core.snapshot().agentViews.first?.draft == "Keep this prompt")
		await store.dispatch(.setGlobalPaused(false)).value
		try await eventually { !store.app.globalPaused }
		#expect(model.canSend)
		#expect(model.draft == "Keep this prompt")
	}
}
