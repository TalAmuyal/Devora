@testable import AppShell
import CoreBindings
import Foundation
import Layers
@testable import Store
import SwiftUI
@testable import TerminalKit
import TestSupport
import Testing

/// The window's tabs are followed from `Surfaces`, not from the tab view's `onChange`, whose skipped last change would
/// leave a new tab without its terminal, a closed one's still running, the keys going to the tab the user left, or an
/// exited terminal's tab open.
@MainActor
struct TabFollowingTests {
	@Test func eachTabsTerminalAndStackFollowTheWindowsTabsAndTheActiveTabGetsTheFocus() async throws {
		let log = try AppLog.open(path: FileManager.default.temporaryDirectory.appending(path: "tabs-\(UUID()).log").path)
		let store = Store(configPath: "/nonexistent/config.json", state: .inMemory, log: log)
		let surfaces = Surfaces(store: store)
		let terminals = Terminals()
		surfaces.follow(terminals: terminals)

		store.dispatch(.openShell)
		store.dispatch(.openShell)
		try await eventually { store.app.window.tabs.count == 2 }
		let (first, second) = (store.app.window.tabs[0], store.app.window.tabs[1])
		try await eventually { terminals.sessions.count == 2 && surfaces.tabStacks.count == 2 }
		// The new tab, active once opened, got the focus: its stack and terminal were there when the focus looked.
		try await eventually { terminals.session(for: second)?.wantsFocus == true }

		var focused: [String] = []
		var marker = LayerSpec(name: "marker") { EmptyView() }
		marker.focus = { focused.append("second") }
		try #require(surfaces.tabStacks[second.id]).push(marker)
		store.dispatch(.activateTab(id: first.id))
		try await eventually { store.app.window.activeTab == first.id }
		// What the push may have focused by itself.
		focused = []
		store.dispatch(.activateTab(id: second.id))
		try await eventually { focused == ["second"] }

		store.dispatch(.closeTab(id: first.id))
		try await eventually { terminals.session(for: first) == nil && surfaces.tabStacks[first.id] == nil }
		let session = try #require(terminals.session(for: second))

		// Its process exits: the tab closes.
		session.markExited(code: 0)
		try await eventually { store.app.window.tabs.isEmpty }
	}
}

/// A held quit finishes from `Surfaces`' own following of the pause, not the toolbar's `onChange`.
@MainActor
struct HeldQuitTests {
	/// Paused, with an idle agent: the quit waits only on the pause, so the resume is what lets it go on, and nothing in
	/// the running agents changes to say so.
	@Test func aResumeFinishesAQuitThatWaitedOnlyOnThePause() async throws {
		let log = try AppLog.open(path: FileManager.default.temporaryDirectory.appending(path: "quit-\(UUID()).log").path)
		let store = Store(configPath: "/nonexistent/config.json", state: .inMemory, log: log)
		// The core's own chat loop would also set the running agents (its snapshot's, none), so it's stopped first.
		store.agentChats?.cancel()
		await store.agentChats?.value
		let surfaces = Surfaces(store: store)
		var quits = 0
		surfaces.terminate = { quits += 1 }
		surfaces.follow(terminals: Terminals())
		let idle = RunningAgents(total: 1, running: [RunningAgent(profilePath: "/profile", name: "Echo", tab: 1, activity: .idle)])
		await store.pullAgentStatuses(from: OneBatch([.running(running: idle)])).value
		store.dispatch(.setGlobalPaused(true))
		try await eventually { store.app.globalPaused }

		#expect(!surfaces.mayQuit(), "the pause holds the idle agent, so the quit waits")
		store.dispatch(.setGlobalPaused(false))
		try await eventually { quits == 1 }
		#expect(!surfaces.quitPending)
	}
}

/// A chat subscription that delivers one batch, then ends.
private final class OneBatch: BatchSubscription, @unchecked Sendable {
	private var batch: [ChatEvent]?

	init(_ batch: [ChatEvent]) {
		self.batch = batch
	}

	func nextBatch(max: UInt32) async throws -> [ChatEvent] {
		defer { batch = nil }
		return batch ?? []
	}

	func close() throws {}
}
