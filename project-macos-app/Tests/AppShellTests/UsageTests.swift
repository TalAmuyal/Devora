@testable import AppShell
import CoreBindings
import Foundation
import Layers
import Store
import TestSupport
import Testing

@MainActor
struct UsageTests {
	private func store() throws -> Store {
		let log = try AppLog.open(path: FileManager.default.temporaryDirectory.appending(path: "usage-\(UUID()).log").path)
		return Store(configPath: "/nonexistent/config.json", state: .inMemory, log: log)
	}

	@Test func aRunFromThePaletteCountsItsCommandAndEveryProfileSwitchCountsAsOne() {
		let profiles = [Profile(name: "Work", path: "/work", repoCount: 0), Profile(name: "Home", path: "/home", repoCount: 0)]
		let model = CommandPaletteModel(commands: PaletteCommand.commands(profiles: profiles, active: nil))
		var counted: [String] = []
		model.counted = { counted.append($0) }
		for filter in ["New Shell", "Switch Profile: Work", "Switch Profile: Home"] {
			model.filter = filter
			model.execute()
		}
		#expect(counted == ["new-shell", "switch-profile", "switch-profile"])
	}

	@Test func theCountsOfARunFromThePaletteReachTheCoreButAShortcutsDoNot() async throws {
		let store = try store()
		let surfaces = Surfaces(store: store)
		let shortcuts = AppShortcuts(store: store, windowStack: surfaces.windowStack, openWorkspaceHub: {}, openUserGuide: {})
		#expect(shortcuts.handle(KeyPress(keyCode: KeyCode.s, modifiers: .control)))
		surfaces.openCommandPalette()
		let palette = try #require(surfaces.palette)
		palette.filter = "Health Hub"
		palette.execute()
		// A read waits for the records asked for before it, so it sees the run at once.
		let usage = await store.commandUsage() ?? []
		#expect(usage.map(\.key) == ["health-hub"])
		#expect(usage.first?.last21Days == 1)
	}

	@Test func runningUsageWhileItsPageIsOpenReadsTheCountsAgain() async throws {
		let store = try store()
		let surfaces = Surfaces(store: store)
		// The page has read its first count before the second run, so only a read after that run can show 2.
		for runs in 1...2 {
			surfaces.openCommandPalette()
			let palette = try #require(surfaces.palette)
			palette.filter = "Usage"
			palette.execute()
			try await eventually { surfaces.usage?.rows?.first { $0.key == "usage" }?.last21Days == UInt64(runs) }
		}
	}

	@Test func everyCommandHasARowWithZerosWhenNeverRunAndTheMostRunComeFirst() {
		func used(_ key: String, _ last21: UInt64, on day: String) -> CommandUsage {
			CommandUsage(key: key, last3Days: 0, last7Days: 0, last21Days: last21, lastDay: day, lastUsed: day)
		}
		let rows = UsageRow.rows([
			used("health-hub", 2, on: "2026-12-10"),
			used("new-shell", 2, on: "2026-12-18"),
			used("close-session", 0, on: "2026-11-20"),
			used("switch-profile", 5, on: "2026-12-19"),
			used("a-command-since-retired", 9, on: "2026-12-20"),
		])
		#expect(Array(rows.map(\.key).prefix(4)) == ["switch-profile", "new-shell", "health-hub", "close-session"])
		// The rest keep the palette's order.
		#expect(rows[4].key == "workspace-hub")
		#expect(!rows.contains { $0.key == "a-command-since-retired" })
		#expect(Set(rows.map(\.key)).count == rows.count)
		let pause = rows.first { $0.key == "global-pause" }
		#expect(pause?.title == "Pause / Resume Devora")
		#expect(pause?.lastUsed == "Never")
		#expect(pause?.last21Days == 0)
		#expect(rows.first { $0.key == "switch-profile" }?.title == "Switch Profile")
		#expect(rows.contains { $0.key == "usage" })
	}

	@Test func resetAsksFirstAndThenClearsTheCounts() async throws {
		let store = try store()
		store.recordCommandUse("new-shell")
		let model = UsageModel(store: store)
		var asked: AppShell.Confirmation?
		var confirmed: () -> Void = {}
		model.confirm = { asked = $0; confirmed = $1 }
		#expect(model.handleKey(KeyPress(keyCode: 0x07, characters: "x")))
		#expect(asked == UsageModel.resetConfirmation)
		let before = await store.commandUsage()
		#expect(before?.isEmpty == false)
		confirmed()
		try await eventually { model.rows?.allSatisfy { $0.last21Days == 0 } == true }
		let cleared = await store.commandUsage()
		#expect(cleared?.isEmpty == true)
	}
}
