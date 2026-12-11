import CoreBindings
import Layers
import Store
import SwiftUI

/// One opening of the Workspace Hub: the kind it shows, its filter, its toast and its menus, over its two sections, the agents and the workspaces.
///
/// It lives as long as the hub's layer, so closing the hub forgets the filters, as Ember's `unload` does.
/// Each kind is listed the first time it is shown in an opening, so the agents alone never list the workspaces or load their statuses.
@MainActor
@Observable
final class WorkspaceHubModel {
	static let layerName = "workspace-hub"

	/// "Refreshing…" stays up at least this long, even when the reload is instant; "Refreshed successfully" stays this long.
	static let refreshingMinimum = Duration.seconds(1)
	static let refreshedDuration = Duration.seconds(3)
	let store: Store
	let agents: AgentsSection
	let workspaces: WorkspacesSection
	private(set) var kind: HubKind
	/// Whether the filter field should have the keyboard focus; the view keeps it in step with the field's focus.
	var filterFocused = false
	private(set) var toast: String?
	/// The header's open dropdown; its popup layer (`Surfaces`) keeps this in step.
	var openMenu: HubMenu?
	/// Where each dropdown's trigger is drawn, in the hub's coordinates, to anchor the open panel under it.
	var menuTriggers: [HubMenu: CGRect] = [:]
	/// The first-run welcome's profile form, while the latest listing found no profiles; the hub can't be closed meanwhile, since there is nothing behind it.
	private(set) var welcome: ProfileFormModel?

	@ObservationIgnored var showCheatsheet: () -> Void = {}
	/// Opens a header dropdown, closing the other one; closes it if it is the one open.
	@ObservationIgnored var toggleMenu: (HubMenu) -> Void = { _ in }
	@ObservationIgnored var closeMenu: () -> Void = {}
	/// Opens the Settings Hub, on the active profile or on the New Profile form.
	@ObservationIgnored var openSettings: (SettingsHubModel.Opening) -> Void = { _ in }
	/// Opens the Health Hub.
	@ObservationIgnored var openHealth: () -> Void = {}
	@ObservationIgnored private let isEditingText: () -> Bool
	@ObservationIgnored private let clearFocus: () -> Void
	/// Each kind's latest listing; a later listing of a kind wins over an earlier one.
	@ObservationIgnored private var loadTasks: [HubKind: Task<Bool, Never>] = [:]
	@ObservationIgnored private var refreshTask: Task<Void, Never>?
	@ObservationIgnored private var toastTask: Task<Void, Never>?
	/// The profile each kind was last listed for in this opening, from the start of its listing: a kind not listed for the selected profile lists when it is shown.
	@ObservationIgnored private var listedFor: [HubKind: String?] = [:]
	/// The profile the latest listing listed: another one starts the cursors over.
	@ObservationIgnored private var listedProfile: String?

	init(store: Store, kind: HubKind = .workspaces, isEditingText: @escaping () -> Bool, clearFocus: @escaping () -> Void) {
		self.store = store
		self.kind = kind
		agents = AgentsSection(store: store)
		workspaces = WorkspacesSection(store: store)
		self.isEditingText = isEditingText
		self.clearFocus = clearFocus
	}

	var current: any HubSection {
		switch kind {
		case .agents: agents
		case .workspaces: workspaces
		}
	}

	/// The filter field's text, the shown kind's.
	var filter: String {
		get { current.filter }
		set { current.filter = newValue }
	}

	/// The key hints: the hub's, with the shown kind's in between.
	var hints: [(keys: String, description: String)] {
		[("j/k", "navigate"), ("Enter", "open"), ("f", "filter"), ("a/1/2/3", "agents/active/inactive/all")]
			+ current.hints
			+ [("P", "profiles"), ("R", "refresh"), ("q/Esc", "close"), ("?", "all shortcuts")]
	}

	/// Lists the shown kind from scratch.
	func load() {
		list(fresh: true, startingOver: true)
	}

	/// Lists the shown kind again silently when a page over the hub closes, keeping the filter, the cursor and the statuses already loaded;
	/// after the Settings Hub made another profile active, it lists that one from scratch.
	func reload() {
		list(fresh: false, startingOver: store.selectedProfilePath != listedProfile)
	}

	/// Shows the agents, or the workspaces; the filter is cleared, and a kind not listed yet for the selected profile in this opening is listed.
	func show(_ kind: HubKind) {
		guard kind != self.kind else { return }
		current.filter = ""
		self.kind = kind
		if listedFor[kind].map({ $0 != store.selectedProfilePath }) ?? true { list(fresh: true, startingOver: true) }
	}

	func show(_ category: HubCategory) {
		show(.workspaces)
		workspaces.category = category
	}

	/// Lists the shown kind again with a toast: "Refreshing…", then "Refreshed successfully" unless a call failed, which has its banner; the latest press wins.
	func refresh() {
		refreshTask?.cancel()
		toastTask?.cancel()
		refreshTask = Task { [weak self] in
			guard let self else { return }
			toast = "Refreshing…"
			let started = ContinuousClock.now
			let succeeded = await list(fresh: true, startingOver: false).value
			guard !Task.isCancelled else { return }
			try? await Task.sleep(until: started + Self.refreshingMinimum)
			guard !Task.isCancelled else { return }
			toast = nil
			guard succeeded else { return }
			toast = "Refreshed successfully"
			try? await Task.sleep(for: Self.refreshedDuration)
			guard !Task.isCancelled else { return }
			toast = nil
		}
	}

	/// The answer to `q` and Escape: the first-run welcome refuses them, as Ember's zero-profile lock does.
	func dismissDecision() -> DismissDecision {
		welcome == nil ? .close : .veto
	}

	/// After a profile was registered: it is selected, and the hub lists its workspaces from scratch, on Active, since the
	/// first-run welcome registers the first profile, which is where a new user starts, as the User Guide's first launch says.
	func profileRegistered(_ path: String) {
		current.filter = ""
		kind = .workspaces
		workspaces.category = .active
		list(selecting: path, fresh: true, startingOver: true)
	}

	func selectProfile(_ path: String) {
		guard path != store.selectedProfilePath else { return }
		list(selecting: path, fresh: true, startingOver: false)
	}

	/// Writes the latest load's latencies to the profile's `diagnostics/`, and says where in a toast.
	func saveLoadingLatencies() {
		Task {
			guard let path = await store.saveLoadingLatencies() else { return }
			flash("Loading latencies saved: \(path)")
		}
	}

	/// The rows of a header dropdown; all current menu actions are available.
	func menuItems(_ menu: HubMenu) -> [DropdownItem] {
		switch menu {
		case .profiles:
			return store.profiles.map { profile in
				.option(
					profile.name, detail: profile.repoCount == 1 ? "1 repo" : "\(profile.repoCount) repos",
					checked: profile.path == store.selectedProfilePath
				) { [weak self] in self?.selectProfile(profile.path) }
			} + [
				.separator,
				.action("New Profile…", systemImage: "plus") { [weak self] in self?.openSettings(.newProfile) },
				.action("Manage Profiles…", systemImage: "gearshape") { [weak self] in self?.openSettings(.list) },
			]
		case .main:
			var items: [DropdownItem] = []
			if !store.profiles.isEmpty {
				items.append(.action("Settings", systemImage: "gearshape") { [weak self] in self?.openSettings(.list) })
			}
			items.append(.action("Health", systemImage: "cross.case") { [weak self] in self?.openHealth() })
			if store.loadingLatencies != nil {
				items += [.separator, .action("Save loading latencies", systemImage: "square.and.arrow.down") { [weak self] in self?.saveLoadingLatencies() }]
			}
			return items
		}
	}

	/// The layer's cleanup: stops what is still loading, so nothing changes a closed hub.
	func close() {
		loadTasks.values.forEach { $0.cancel() }
		refreshTask?.cancel()
		toastTask?.cancel()
	}

	/// The hub's keys, then the shown kind's; `q` and Escape go on to the stack's dismissal, unless the filter has the focus, where Escape leaves the field and `q` types.
	/// A key that reaches the hub closes an open dropdown first: the dropdown's popup layer passes on what it doesn't claim, and closes on `q` and Escape itself.
	func handleKey(_ key: Layers.KeyPress) -> Bool {
		if openMenu != nil { closeMenu() }
		if let welcome { return handleWelcomeKey(key, form: welcome) }
		if isEditingText() {
			guard key.keyCode == KeyCode.escape else { return false }
			filterFocused = false
			clearFocus()
			return true
		}
		guard key.modifiers.isDisjoint(with: [.control, .option, .command]) else { return false }
		let section = current
		switch key.characters {
		case "?": showCheatsheet()
		case "f": filterFocused = true
		case "a": show(.agents)
		case "1": show(.active)
		case "2": show(.inactive)
		case "3": show(.all)
		case "n": section.create()
		case "P": openSettings(.list)
		case "H": openHealth()
		case "j": section.cursor.move(by: 1, in: section.count)
		case "k": section.cursor.move(by: -1, in: section.count)
		case "R": refresh()
		default:
			switch key.keyCode {
			case KeyCode.downArrow: section.cursor.move(by: 1, in: section.count)
			case KeyCode.upArrow: section.cursor.move(by: -1, in: section.count)
			case KeyCode.returnKey, KeyCode.keypadEnter: section.openFocused()
			default: return section.handleKey(key) || key.isUnusedOnAPage
			}
		}
		return true
	}

	/// Only the profile form is interactive on the first-run welcome: Tab and Shift+Tab move through it, Escape leaves a field, and the hub's own keys do nothing.
	private func handleWelcomeKey(_ key: Layers.KeyPress, form: ProfileFormModel) -> Bool {
		if key.keyCode == KeyCode.tab, key.modifiers.isSubset(of: .shift) {
			form.cycleFocus(backward: key.modifiers.contains(.shift))
			return true
		}
		if key.keyCode == KeyCode.escape, form.focus?.isTextField == true {
			form.focus = nil
			return true
		}
		return form.handleKey(key)
	}

	/// Shows the first-run welcome when the listing found no profiles, keeping the form typed into while there are still none.
	private func syncWelcome() {
		guard store.profilesListed, store.profiles.isEmpty else {
			if welcome != nil {
				welcome = nil
				clearFocus()
			}
			return
		}
		guard welcome == nil else { return }
		welcome = ProfileFormModel(
			store: store, initialPath: "~/devora", hasCancel: false, clearFocus: clearFocus,
			onRegistered: { [weak self] path in self?.profileRegistered(path) })
	}

	/// Shows a toast for a few seconds, replacing the one up.
	private func flash(_ text: String) {
		toastTask?.cancel()
		toast = text
		toastTask = Task { [weak self] in
			try? await Task.sleep(for: Self.refreshedDuration)
			guard !Task.isCancelled else { return }
			self?.toast = nil
		}
	}

	/// Lists the shown kind, selecting `profile` first when it is given, and tells whether every call succeeded.
	/// `startingOver` shows the loading placeholder meanwhile; a listing that finds another profile starts the cursors over, and the other kind lists again when it is shown.
	@discardableResult
	private func list(selecting profile: String? = nil, fresh: Bool, startingOver: Bool) -> Task<Bool, Never> {
		let kind = kind
		let section = current
		loadTasks[kind]?.cancel()
		if startingOver { section.reset() }
		listedFor[kind] = profile ?? store.selectedProfilePath
		let task = Task { [weak self] in
			let succeeded = await section.list(selecting: profile, fresh: fresh)
			guard let self, !Task.isCancelled else { return succeeded }
			listedFor[kind] = store.selectedProfilePath
			if store.selectedProfilePath != listedProfile {
				listedProfile = store.selectedProfilePath
				agents.cursor.select(0)
				workspaces.cursor.select(0)
			}
			syncWelcome()
			return succeeded
		}
		loadTasks[kind] = task
		return task
	}
}

/// The Workspace Hub's header dropdowns: the profiles, and the burger (☰) menu.
enum HubMenu: String {
	case profiles
	case main
}

extension Layers.KeyPress {
	/// A plain key a page has no use for: consumed, since the page took the focus from the terminal, so it would reach no view and AppKit would beep.
	/// `q`, Escape and Tab go on, to the stack's dismissal and to the window.
	var isUnusedOnAPage: Bool {
		modifiers.isDisjoint(with: [.control, .option, .command]) && characters != "q"
			&& keyCode != KeyCode.escape && keyCode != KeyCode.tab
	}
}
