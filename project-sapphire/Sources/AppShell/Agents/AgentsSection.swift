import CoreBindings
import Layers
import Store
import SwiftUI

/// The Workspace Hub's agents (ADR-012): the selected profile's Agent Spaces.
/// Listing them lists the profiles, never the workspaces, which only a workspace category needs.
@MainActor
@Observable
final class AgentsSection: HubSection {
	let store: Store
	var filter = "" {
		didSet { cursor.filterChanged(count: count) }
	}
	var cursor = ListCursor()
	private(set) var loaded = false

	@ObservationIgnored var open: (AgentSpace) -> Void = { _ in }
	@ObservationIgnored var newAgent: () -> Void = {}
	/// Asks with a confirmation dialog, then runs the action if the user confirms.
	@ObservationIgnored var confirm: (Confirmation, @escaping () -> Void) -> Void = { _, _ in }

	init(store: Store) {
		self.store = store
	}

	/// The agents whose name or role holds the filter, ignoring case.
	var items: [AgentSpace] {
		guard !filter.isEmpty else { return store.agentSpaces }
		return store.agentSpaces.filter {
			$0.name.localizedCaseInsensitiveContains(filter) || ($0.role?.localizedCaseInsensitiveContains(filter) ?? false)
		}
	}

	var count: Int { items.count }

	var focused: AgentSpace? {
		let items = items
		return cursor.position(in: items.count).map { items[$0] }
	}

	/// The statuses the open agents' tabs show, by name; a closed agent has none. Read once per render of the list, not per row.
	func statuses() -> [String: AgentStatus] {
		store.openAgentTabs().compactMapValues { store.agentStatuses[$0.id] }
	}

	func list(selecting profile: String?, fresh: Bool) async -> Bool {
		let profilesLoaded = await store.loadProfiles(selecting: profile)
		let listed = await store.listAgentSpaces()
		loaded = true
		return profilesLoaded && listed
	}

	func reset() {
		loaded = false
		cursor.select(0)
	}

	func select(_ space: AgentSpace) {
		if let index = items.firstIndex(of: space) { cursor.select(index) }
	}

	/// An invalid space (an interrupted creation, an unreadable database) can only be deleted.
	func openFocused() {
		guard let focused, focused.error == nil else { return }
		open(focused)
	}

	func create() {
		if store.selectedProfilePath != nil { newAgent() }
	}

	/// Deleting removes the space's worktrees, its memory and its conversation, so it always asks; an open agent's tab closes first.
	func delete(_ space: AgentSpace) {
		let confirmation = Confirmation(
			title: "Delete agent “\(space.name)”?",
			intro: "Its directory is deleted: \(space.path)",
			warning: "Its worktrees, its memory and its conversation can't be recovered. If it is open, its tab closes first.",
			confirmLabel: "Delete")
		confirm(confirmation) { [weak self] in
			guard let self else { return }
			Task { _ = await self.store.deleteAgentSpace(space.name) }
		}
	}

	func handleKey(_ key: Layers.KeyPress) -> Bool {
		guard key.characters == "d" else { return false }
		if let focused { delete(focused) }
		return true
	}

	var hints: [(keys: String, description: String)] { [("1/2/3", "workspaces"), ("n", "new agent"), ("d", "delete")] }
}
