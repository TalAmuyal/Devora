@testable import AppShell
import CoreBindings
import Foundation
import Layers
import Store
import Testing
import TestSupport

private func workspace(_ id: String, title: String = "", repos: [String] = [], active: Bool = true) -> Workspace {
	Workspace(id: id, path: "/profile/workspaces/\(id)", profilePath: "/profile", title: title, repos: repos, active: active)
}

private func repo(_ name: String, modified: UInt32 = 0, untracked: UInt32 = 0) -> RepoStatus {
	RepoStatus(name: name, branch: "main", isDetached: false, modified: modified, untracked: untracked)
}

/// The Workspace Hub's list: which workspaces it shows, their dots, and the cursor over them.
struct WorkspaceListTests {
	let workspaces = [
		workspace("ws-1", title: "Fix the Build", repos: ["api"]),
		workspace("ws-2", repos: ["web"], active: false),
		workspace("ws-3", title: "Docs", repos: ["Website"]),
	]

	@Test func categoriesSplitActiveFromInactive() {
		#expect(workspaces.filtered(category: .active, filter: "").map(\.id) == ["ws-1", "ws-3"])
		#expect(workspaces.filtered(category: .inactive, filter: "").map(\.id) == ["ws-2"])
		#expect(workspaces.filtered(category: .all, filter: "").map(\.id) == ["ws-1", "ws-2", "ws-3"])
	}

	@Test func theFilterIgnoresCaseAndMatchesTheTitleTheIdOrARepo() {
		#expect(workspaces.filtered(category: .all, filter: "build").map(\.id) == ["ws-1"])
		#expect(workspaces.filtered(category: .all, filter: "WS-2").map(\.id) == ["ws-2"])
		#expect(workspaces.filtered(category: .all, filter: "web").map(\.id) == ["ws-2", "ws-3"])
		#expect(workspaces.filtered(category: .active, filter: "web").map(\.id) == ["ws-3"])
	}

	@Test func theDotShowsChangesOnceTheStatusIsInAndAnUnreadableStatusAboveAll() {
		let active = workspace("ws-1", title: "Task")
		#expect(active.dot(status: nil) == .pending)
		#expect(active.dot(status: WorkspaceStatus(repos: [repo("a")], error: nil)) == .clean)
		#expect(active.dot(status: WorkspaceStatus(repos: [repo("a"), repo("b", untracked: 1)], error: nil)) == .modified)
		#expect(active.dot(status: WorkspaceStatus(repos: [], error: "gone")) == .error)

		let inactive = workspace("ws-2", active: false)
		#expect(inactive.dot(status: WorkspaceStatus(repos: [repo("a", modified: 2)], error: nil)) == .pending)
		#expect(inactive.dot(status: WorkspaceStatus(repos: [], error: "gone")) == .error)
	}

	@Test func theCursorStopsAtEitherEndAndFollowsAShorterList() {
		var cursor = ListCursor()
		#expect(cursor.position(in: 0) == nil)
		cursor.move(by: -1, in: 3)
		#expect(cursor.position(in: 3) == 0)
		cursor.move(by: 5, in: 3)
		#expect(cursor.position(in: 3) == 2)
		#expect(cursor.position(in: 2) == 1, "a refresh that drops rows keeps the last one selected")
		cursor.filterChanged(count: 2)
		#expect(cursor.position(in: 2) == 0, "a filter that drops the selected row starts over at the top")
	}
}

struct VimScrollTests {
	@Test func gSequenceAndModifiersHaveOneSharedInterpretation() {
		var keys = VimKeyParser()
		let g = KeyPress(keyCode: 0x05, characters: "g")
		#expect(keys.motion(for: g) == .pending)
		#expect(keys.motion(for: g) == .top)
		#expect(keys.motion(for: g) == .pending)
		#expect(keys.motion(for: KeyPress(keyCode: 0x26, characters: "j")) == .line(1))
		#expect(keys.motion(for: g) == .pending)
		#expect(keys.motion(for: KeyPress(keyCode: 0x05, modifiers: .shift, characters: "G")) == .bottom)
		#expect(keys.motion(for: KeyPress(keyCode: 0x26, modifiers: .command, characters: "j")) == nil)
	}

	@Test func motionsAreFractionsOfTheViewport() {
		#expect(VimScroll.delta(for: KeyPress(keyCode: 0x26, characters: "j"), viewportHeight: 500) == 50)
		#expect(VimScroll.delta(for: KeyPress(keyCode: KeyCode.upArrow), viewportHeight: 500) == -50)
		#expect(VimScroll.delta(for: KeyPress(keyCode: KeyCode.d, modifiers: .control, characters: "\u{04}"), viewportHeight: 500) == 250)
		#expect(VimScroll.delta(for: KeyPress(keyCode: KeyCode.u, modifiers: .control, characters: "\u{15}"), viewportHeight: 500) == -250)
		#expect(VimScroll.delta(for: KeyPress(keyCode: 0x26, modifiers: .shift, characters: "J"), viewportHeight: 500) == nil)
	}
}

/// The hub's keys and the filter field: while it is being edited, keys type into it, and Escape leaves it.
@MainActor
struct WorkspaceHubKeyTests {
	final class Focus {
		var editing = false
		var cleared = 0
	}

	let focus = Focus()
	let model: WorkspaceHubModel

	init() throws {
		let log = try AppLog.open(path: FileManager.default.temporaryDirectory.appending(path: "hub-\(UUID()).log").path)
		let store = Store(configPath: "/nonexistent/config.json", state: .inMemory, log: log)
		let focus = focus
		model = WorkspaceHubModel(store: store, isEditingText: { focus.editing }, clearFocus: { focus.cleared += 1 })
	}

	@Test func qAndEscapeAreLeftToTheStacksDismissal() {
		#expect(!model.handleKey(KeyPress(keyCode: 0x0C, characters: "q")))
		#expect(!model.handleKey(KeyPress(keyCode: KeyCode.escape, characters: "\u{1B}")))
	}

	@Test func fFocusesTheFilterAndDigitsPickTheCategory() {
		#expect(model.handleKey(KeyPress(keyCode: 0x03, characters: "f")))
		#expect(model.filterFocused)
		#expect(model.handleKey(KeyPress(keyCode: 0x14, characters: "3")))
		#expect(model.kind == .workspaces && model.workspaces.category == .all)
	}

	@Test func whileTheFilterIsEditedKeysTypeAndEscapeLeavesIt() {
		focus.editing = true
		model.filterFocused = true
		#expect(!model.handleKey(KeyPress(keyCode: 0x0C, characters: "q")))
		#expect(!model.handleKey(KeyPress(keyCode: 0x14, characters: "3")))
		#expect(model.workspaces.category == .active)

		#expect(model.handleKey(KeyPress(keyCode: KeyCode.escape, characters: "\u{1B}")))
		#expect(!model.filterFocused)
		#expect(focus.cleared == 1)
	}
}

/// The hub against the real core: the agents alone never list the workspaces, each kind keeps its cursor, and switching
/// kinds clears the filter, so that a filter typed for one kind can't empty the other's list unseen; and a workspace's
/// deletion.
@MainActor
@Suite(.timeLimit(.minutes(1)))
struct WorkspaceHubKindTests {
	final class Asked {
		var confirmations: [String] = []
		var newAgents = 0
		var newTasks = 0
		var opened: [String] = []
	}

	let store: Store
	let model: WorkspaceHubModel
	let asked = Asked()
	let home: String

	/// A profile with two active workspaces and three agent spaces, which list as invalid, since they have no database,
	/// and a second one, Home, with the agent Echo alone.
	init() throws {
		let directory = FileManager.default.temporaryDirectory.appending(path: "hub-kinds-\(UUID().uuidString)")
		let profile = directory.appending(path: "Work")
		try FileManager.default.createDirectory(at: profile.appending(path: "repos"), withIntermediateDirectories: true)
		try #"{"name": "Work"}"#.write(to: profile.appending(path: "config.json"), atomically: true, encoding: .utf8)
		for (id, title) in [("ws-1", "Fix alpha"), ("ws-2", "Fix beta")] {
			let workspace = profile.appending(path: "workspaces/\(id)")
			try FileManager.default.createDirectory(at: workspace, withIntermediateDirectories: true)
			try Data().write(to: workspace.appending(path: "initialized"))
			try #"{"title": "\#(title)"}"#.write(to: workspace.appending(path: "task.json"), atomically: true, encoding: .utf8)
		}
		for name in ["Bravo", "Delta", "Vitus"] {
			try FileManager.default.createDirectory(at: profile.appending(path: "agent-spaces/\(name)"), withIntermediateDirectories: true)
		}
		home = directory.appending(path: "Home").path
		try FileManager.default.createDirectory(atPath: home + "/agent-spaces/Echo", withIntermediateDirectories: true)
		try FileManager.default.createDirectory(atPath: home + "/repos", withIntermediateDirectories: true)
		try #"{"name": "Home"}"#.write(toFile: home + "/config.json", atomically: true, encoding: .utf8)
		let config = directory.appending(path: "config.json")
		try #"{"repo-update":{"enabled":false},"profiles": ["\#(profile.path)", "\#(home)"]}"#.write(to: config, atomically: true, encoding: .utf8)
		store = Store(configPath: config.path, state: .inMemory, log: try AppLog.open(path: directory.appending(path: "app.log").path))
		model = WorkspaceHubModel(store: store, kind: .agents, isEditingText: { false }, clearFocus: {})
		let asked = asked
		model.agents.confirm = { confirmation, _ in asked.confirmations.append(confirmation.title) }
		model.agents.newAgent = { asked.newAgents += 1 }
		model.agents.open = { asked.opened.append($0.name) }
		model.workspaces.newTask = { _ in asked.newTasks += 1 }
	}

	private func press(_ characters: String) {
		_ = model.handleKey(KeyPress(keyCode: 0, characters: characters))
	}

	@Test func theAgentsListNoWorkspacesOnOpeningNorOnRefreshAndAWorkspaceCategoryListsThem() async throws {
		model.load()
		try await eventually { model.agents.loaded }
		#expect(model.agents.items.map(\.name) == ["Bravo", "Delta", "Vitus"])
		#expect(store.workspaces.isEmpty, "the agents alone list no workspaces")
		#expect(store.workspaceStatuses.isEmpty)

		press("R")
		try await eventually { model.toast == "Refreshed successfully" }
		#expect(store.workspaces.isEmpty, "refreshing the agents lists no workspaces either")

		press("1")
		#expect(model.kind == .workspaces)
		try await eventually { model.workspaces.loaded }
		#expect(model.workspaces.items.map(\.title) == ["Fix alpha", "Fix beta"])
	}

	@Test func eachKindKeepsItsCursorAndSwitchingKindsClearsTheFilter() async throws {
		model.load()
		try await eventually { model.agents.loaded }
		press("j")
		press("j")
		#expect(model.agents.focused?.name == "Vitus")

		press("1")
		try await eventually { model.workspaces.loaded }
		model.filter = "beta"
		#expect(model.workspaces.items.map(\.title) == ["Fix beta"])

		press("a")
		#expect(model.filter.isEmpty)
		#expect(model.agents.focused?.name == "Vitus", "the agents' cursor is where it was left")
		press("2")
		#expect(model.workspaces.filter.isEmpty, "the filter left with the workspaces is cleared too")
		#expect(model.workspaces.category == .inactive)
	}

	@Test func nAndDActOnTheShownKind() async throws {
		model.load()
		try await eventually { model.agents.loaded }
		press("n")
		#expect(asked.newAgents == 1 && asked.newTasks == 0)
		press("d")
		#expect(asked.confirmations == ["Delete agent “Bravo”?"], "deleting an agent asks first")

		press("1")
		try await eventually { model.workspaces.loaded }
		press("n")
		press("d")
		#expect(asked.newAgents == 1 && asked.newTasks == 1)
		#expect(asked.confirmations.count == 1, "d deletes no workspace")
	}

	/// Deleting a workspace takes as long as its worktrees and files do, so from the press until it's gone from the list
	/// its row says so, and Enter doesn't open it.
	@Test func aWorkspaceBeingDeletedSaysSoAndOpensNotUntilItsGone() async throws {
		let asked = asked
		model.workspaces.openWorkspace = { asked.opened.append($0.id) }
		// The Hub offers Delete only on a workspace without a task, and the core refuses one that has one. Without its task a workspace is inactive, so it is listed under All.
		let task = URL(filePath: home).deletingLastPathComponent().appending(path: "Work/workspaces/ws-2/task.json")
		try FileManager.default.removeItem(at: task)
		press("1")
		press("3")
		try await eventually { model.workspaces.loaded }
		let doomed = try #require(model.workspaces.items.first { $0.id == "ws-2" })
		model.workspaces.select(doomed)

		model.workspaces.deleteWorkspace(doomed)
		#expect(model.workspaces.isDeleting(doomed), "at once, before the core has done anything")
		_ = model.handleKey(KeyPress(keyCode: KeyCode.returnKey, characters: "\r"))
		#expect(asked.opened.isEmpty)

		// The list is listed again inside the deletion, and the flag clears a suspension after it, so the flag is the one to wait for.
		try await eventually { !model.workspaces.isDeleting(doomed) }
		#expect(!model.workspaces.items.contains { $0.id == "ws-2" })
		#expect(!FileManager.default.fileExists(atPath: doomed.path))
		#expect(model.workspaces.items.map(\.id) == ["ws-1"])
	}

	@Test func enterOpensNoInvalidAgent() async throws {
		model.load()
		try await eventually { model.agents.loaded }
		#expect(model.agents.focused?.error != nil)
		_ = model.handleKey(KeyPress(keyCode: KeyCode.returnKey, characters: "\r"))
		#expect(asked.opened.isEmpty)
	}

	/// Each kind lists again, once, for a profile selected while it wasn't shown.
	@Test func aKindListedForAnotherProfileListsAgainOnceWhenShown() async throws {
		model.load()
		try await eventually { model.agents.loaded }
		press("1")
		try await eventually { model.workspaces.loaded }
		model.selectProfile(home)
		try await eventually { store.selectedProfilePath == home && model.workspaces.items.isEmpty }
		press("a")
		try await eventually { model.agents.items.map(\.name) == ["Echo"] }
		press("1")
		#expect(model.workspaces.loaded, "the workspaces, listed for Home already, don't list again")
	}

	@Test func theFilterMatchesAnAgentsNameIgnoringCase() async throws {
		model.load()
		try await eventually { model.agents.loaded }
		model.filter = "DEL"
		#expect(model.agents.items.map(\.name) == ["Delta"])
	}
}

/// `Ctrl+S` shows the agents: it opens the hub on them, and inside the hub it switches to them, never closing it.
@MainActor
struct WorkspaceHubShortcutTests {
	let surfaces: Surfaces

	init() throws {
		let log = try AppLog.open(path: FileManager.default.temporaryDirectory.appending(path: "hub-shortcut-\(UUID()).log").path)
		surfaces = Surfaces(store: Store(configPath: "/nonexistent/config.json", state: .inMemory, log: log))
	}

	@Test func ctrlSOpensTheHubOnTheAgents() throws {
		surfaces.workspaceHubShortcut()
		#expect(try #require(surfaces.hub).kind == .agents)
	}

	@Test func ctrlSInsideTheHubShowsTheAgentsAndKeepsItOpen() throws {
		surfaces.openWorkspaceHub()
		let hub = try #require(surfaces.hub)
		#expect(hub.kind == .workspaces, "a launch with no tabs opens it on the workspaces")
		surfaces.workspaceHubShortcut()
		#expect(surfaces.hub === hub)
		#expect(hub.kind == .agents)
	}
}
