@testable import AppShell
import CoreBindings
import Foundation
@testable import Store
import TestSupport
import Testing

/// The chat panel shows its history once it's prepared, which the panel's model starts itself when the chat is past
/// opening, rather than a view's `task(id:)`, whose skipped change would leave the panel empty.
@MainActor
struct ChatHistoryPreparingTests {
	private func chat(_ phase: ChatPhase) throws -> (AgentChat, (ChatPhase) -> Void) {
		let directory = FileManager.default.temporaryDirectory.appending(path: "history-\(UUID().uuidString)")
		try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
		let store = Store(
			configPath: directory.appending(path: "config.json").path, state: .inMemory,
			log: try AppLog.open(path: directory.appending(path: "app.log").path))
		let core = try #require(store.core)
		_ = try core.dispatch(command: .openSession(title: "Delta", kind: .shell, profilePath: "/profile"))
		let tab = try #require(core.snapshot().window.tabs.first)
		let model = try AgentChat(store: store, core: core, tab: tab, name: "Delta")
		let start = { (phase: ChatPhase) in
			_ = model.apply(.started(chat: Chat(
				tab: tab.id, generation: 1, phase: phase, turnRunning: false, agentTurn: false, pause: .none,
				sessionId: "cli", items: [], error: nil, questions: [], usageJson: nil, context: nil,
				plan: ChatPlan(subscription: nil, windows: [], overage: nil, spend: nil), model: nil, effort: nil, step: nil,
				command: nil, instructions: ChatInstructions(pending: false, failure: nil, missing: []))))
		}
		start(phase)
		return (model, start)
	}

	@Test func aChatThatOpensLaterIsPreparedOnceItHas() async throws {
		let (chat, start) = try chat(.opening)
		let panel = AgentPanelModel(chat: chat)
		#expect(!panel.prepared, "nothing to prepare while it opens")
		start(.running)
		try await eventually { panel.prepared }
	}

	@Test func aChatAlreadyPastOpeningIsPreparedAtOnce() async throws {
		let (chat, _) = try chat(.running)
		let panel = AgentPanelModel(chat: chat)
		try await eventually { panel.prepared }
	}
}
