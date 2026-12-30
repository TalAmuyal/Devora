@testable import AppShell
import CoreBindings
import Foundation
import Observation
import Store
import TestSupport
import Testing

/// What the app follows from the store at its level, which a view's `onChange` would leave as it was after a skipped
/// last change: the old appearance or palette, or no launch after the startup problem is answered.
@MainActor
struct AppFollowingTests {
	private let directory = FileManager.default.temporaryDirectory.appending(path: "app-following-\(UUID().uuidString)")

	private func store(state: StateStorage = .inMemory) throws -> Store {
		try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
		let config = directory.appending(path: "config.json")
		try "{}".write(to: config, atomically: true, encoding: .utf8)
		return Store(configPath: config.path, state: state, log: try AppLog.open(path: directory.appending(path: "app.log").path))
	}

	@Test func theAppearanceAndTheTerminalsPaletteFollowTheSettingsAndTheEffectiveAppearance() async throws {
		let store = try store()
		let system = SystemAppearance()
		var appearances: [Appearance] = []
		var palettes: [String] = []
		let following = AppFollowing(
			store: store, effective: { system.effective },
			effects: .init(
				applyAppearance: { appearances.append($0) },
				applyPalette: { palettes.append("\($0) \($1)") },
				launch: { Issue.record("no startup problem was answered") }))
		#expect(palettes.isEmpty, "nothing before it's started")
		following.start()
		#expect(palettes == ["selenized light"], "the palette as it is now")

		#expect(await store.setConfigSetting(profilePath: nil, key: "appearance", value: "dark"))
		try await eventually { appearances == [.dark] }
		#expect(await store.setConfigSetting(profilePath: nil, key: "terminal.palette", value: "gruvbox"))
		try await eventually { palettes.last == "gruvbox light" }
		system.effective = .dark
		try await eventually { palettes.last == "gruvbox dark" }
		withExtendedLifetime(following) {}
	}

	@Test func answeringTheStartupProblemLaunches() async throws {
		let state = directory.appending(path: "state.db")
		try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
		try Data(repeating: 0x5a, count: 8192).write(to: state)
		let store = try store(state: .file(path: state.path))
		try #require(store.startupProblem != nil)
		var launches = 0
		let following = AppFollowing(
			store: store, effective: { .light },
			effects: .init(applyAppearance: { _ in }, applyPalette: { _, _ in }, launch: { launches += 1 }))
		following.start()
		#expect(launches == 0, "not while the problem waits for its answer")
		store.dispatch(.startFresh)
		try await eventually { launches == 1 }
		withExtendedLifetime(following) {}
	}
}

@MainActor
@Observable
private final class SystemAppearance {
	var effective: AppAppearance.Effective = .light
}
