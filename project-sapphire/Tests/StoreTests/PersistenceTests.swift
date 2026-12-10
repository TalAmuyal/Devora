import CoreBindings
import Foundation
import Store
import Testing
import TestSupport

/// The store on an app state kept in a file: what a launch restores, and the problems it can meet opening it.
@MainActor
@Suite(.timeLimit(.minutes(2)))
struct PersistenceTests {
	@Test func droppingAStoreWithPendingEventsReleasesItsDatabase() throws {
		let fixture = try Fixture()
		let statePath = fixture.root.appending(path: "state.db").path
		var store: Store? = Store(configPath: fixture.configPath, state: .file(path: statePath), log: try fixture.log())
		store!.dispatch(.openShell)
		weak let released = store

		store = nil

		#expect(released == nil, "queued event delivery must not own the store before its main-actor hop")
		let replacement = Store(configPath: fixture.configPath, state: .file(path: statePath), log: try fixture.log())
		#expect(replacement.startupProblem == nil)
		#expect(!replacement.hasNoTabs())
	}

	@Test func aStateSubscriptionDoesNotKeepTheDatabaseLocked() throws {
		let fixture = try Fixture()
		let statePath = fixture.root.appending(path: "state.db").path
		var core: DevoraCore? = try DevoraCore(configPath: fixture.configPath, statePath: statePath, log: fixture.log())
		let subscription = try core!.subscribe()
		defer { try? subscription.close() }

		core = nil

		let replacement = try DevoraCore(configPath: fixture.configPath, statePath: statePath, log: fixture.log())
		#expect(try replacement.snapshot().window.tabs.isEmpty)
	}

	@Test func aLaunchRestoresTheTabs() async throws {
		let fixture = try Fixture()
		let statePath = fixture.root.appending(path: "state/state.db").path
		var first: Store? = Store(configPath: fixture.configPath, state: .file(path: statePath), log: try fixture.log())
		#expect(first!.hasNoTabs())
		first!.dispatch(.openShell)
		first!.dispatch(.openShell)
		try await eventually { first!.app.window.tabs.count == 2 }
		first!.dispatch(.activateTab(id: first!.app.window.tabs[0].id))
		try await eventually { first!.app.window.activeTab == first!.app.window.tabs[0].id }
		let left = first!.app
		first = nil

		let second = Store(configPath: fixture.configPath, state: .file(path: statePath), log: try fixture.log())

		#expect(!second.hasNoTabs(), "read from the core before any event folds")
		try await eventually { !second.app.window.tabs.isEmpty }
		#expect(second.startupProblem == nil)
		#expect(second.app == left)
	}

	@Test func aLaunchRestoresTheSelectedProfile() async throws {
		let fixture = try Fixture()
		let work = try fixture.makeProfile("work")
		let home = try fixture.makeProfile("home")
		try fixture.makeWorkspace(profile: home, id: "ws-7", title: "Home task")
		try fixture.registerProfiles([work, home])
		let statePath = fixture.root.appending(path: "state.db").path
		var first: Store? = Store(configPath: fixture.configPath, state: .file(path: statePath), log: try fixture.log())
		await first!.dispatch(.load).value
		await first!.dispatch(.selectProfile(path: home)).value
		first = nil

		let second = Store(configPath: fixture.configPath, state: .file(path: statePath), log: try fixture.log())
		await second.dispatch(.load).value

		#expect(second.selectedProfilePath == home)
		#expect(second.workspaces.map(\.title) == ["Home task"])
	}

	@Test func aLaunchWhoseRestoredProfileIsNoLongerRegisteredSelectsTheFirstAndForgetsIt() async throws {
		let fixture = try Fixture()
		let work = try fixture.makeProfile("work")
		let home = try fixture.makeProfile("home")
		try fixture.registerProfiles([work, home])
		let statePath = fixture.root.appending(path: "state.db").path
		var store: Store? = Store(configPath: fixture.configPath, state: .file(path: statePath), log: try fixture.log())
		await store!.load(selecting: home)
		store = nil
		let moved = fixture.root.appending(path: "home-moved").path
		try FileManager.default.moveItem(atPath: home, toPath: moved)
		try fixture.registerProfiles([work, moved])

		store = Store(configPath: fixture.configPath, state: .file(path: statePath), log: try fixture.log())
		await store!.dispatch(.load).value
		#expect(store!.selectedProfilePath == work)
		store = nil
		try FileManager.default.moveItem(atPath: moved, toPath: home)
		try fixture.registerProfiles([work, home])

		let relaunched = Store(configPath: fixture.configPath, state: .file(path: statePath), log: try fixture.log())
		await relaunched.dispatch(.load).value
		#expect(relaunched.selectedProfilePath == work)
		#expect(relaunched.scrapeErrors() == [])
	}

	@Test func anUnreadableStateIsSetAsideToStartFresh() async throws {
		let fixture = try Fixture()
		let statePath = fixture.root.appending(path: "state.db").path
		let corrupt = Data(repeating: 0x5a, count: 8192)
		try corrupt.write(to: URL(filePath: statePath))

		let store = Store(configPath: fixture.configPath, state: .file(path: statePath), log: try fixture.log())
		guard case .stateUnreadable(let path, let reason) = store.startupProblem else {
			Issue.record("expected an unreadable state, got \(String(describing: store.startupProblem))")
			return
		}
		#expect(path == statePath)
		#expect(reason.contains("couldn't open the app state"))

		store.dispatch(.startFresh)

		#expect(store.startupProblem == nil)
		#expect(store.hasNoTabs())
		let kept = try FileManager.default.contentsOfDirectory(atPath: fixture.root.path).filter { $0.hasPrefix("state-unreadable-") }
		#expect(kept.count == 1)
		#expect(try Data(contentsOf: fixture.root.appending(path: kept[0])) == corrupt)
	}

	/// Opening a state another store holds blocks for the core's busy timeout (1 s, `devora-sqlite`), so no other test should open a held state.
	@Test func aStateHeldByAnotherStoreIsInUse() throws {
		let fixture = try Fixture()
		let statePath = fixture.root.appending(path: "state.db").path
		let first = Store(configPath: fixture.configPath, state: .file(path: statePath), log: try fixture.log())

		let second = Store(configPath: fixture.configPath, state: .file(path: statePath), log: try fixture.log())

		#expect(first.startupProblem == nil)
		#expect(second.startupProblem == .stateInUse(path: statePath))
	}
}
