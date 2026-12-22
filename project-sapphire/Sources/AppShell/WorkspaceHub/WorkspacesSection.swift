import CoreBindings
import Layers
import Store
import SwiftUI

/// The Workspace Hub's workspaces of a category, with their statuses, which load after the list is drawn.
@MainActor
@Observable
final class WorkspacesSection: HubSection {
	let store: Store
	var category = HubCategory.active {
		didSet { cursor.select(0) }
	}
	var filter = "" {
		didSet { cursor.filterChanged(count: count) }
	}
	var cursor = ListCursor()
	private(set) var loaded = false
	/// The workspaces being deleted, by path: from the press until the store has listed the workspaces again, since
	/// removing a workspace's worktrees and files can take a while, and meanwhile its row says so and nothing opens it.
	private(set) var deleting: Set<String> = []

	@ObservationIgnored var openWorkspace: (Workspace) -> Void = { _ in }
	/// Opens the New Task dialog; with a workspace, it duplicates that workspace's task.
	@ObservationIgnored var newTask: (_ duplicating: Workspace?) -> Void = { _ in }
	/// Opens the Add Repo dialog for an active workspace.
	@ObservationIgnored var addRepo: (Workspace) -> Void = { _ in }
	/// Asks with a confirmation dialog, then runs the action if the user confirms.
	@ObservationIgnored var confirm: (Confirmation, @escaping () -> Void) -> Void = { _, _ in }

	init(store: Store) {
		self.store = store
	}

	var items: [Workspace] { store.workspaces.filtered(category: category, filter: filter) }

	var count: Int { items.count }

	var focused: Workspace? {
		let items = items
		return cursor.position(in: items.count).map { items[$0] }
	}

	func status(of workspace: Workspace) -> WorkspaceStatus? {
		store.workspaceStatuses[workspace.path]
	}

	/// Lists the profiles and the workspaces, then loads the statuses, keeping those already loaded unless `fresh`.
	func list(selecting profile: String?, fresh: Bool) async -> Bool {
		let listed = await store.load(selecting: profile)
		loaded = true
		store.dispatch(.loadWorkspaceStatuses(fresh: fresh))
		return listed
	}

	func reset() {
		loaded = false
		cursor.select(0)
	}

	func select(_ workspace: Workspace) {
		if let index = items.firstIndex(where: { $0.path == workspace.path }) { cursor.select(index) }
	}

	func isDeleting(_ workspace: Workspace) -> Bool {
		deleting.contains(workspace.path)
	}

	func openFocused() {
		if let focused, !isDeleting(focused) { openWorkspace(focused) }
	}

	func create() {
		newTask(nil)
	}

	/// Ends an active workspace's task: at once when its repos are clean and detached, otherwise after a confirmation listing what will be lost.
	func removeTask(_ workspace: Workspace) {
		switch RemoveTaskDecision(status: status(of: workspace)) {
		case .removeNow:
			performRemoveTask(workspace)
		case .confirm(let problems):
			confirm(RemoveTaskDecision.confirmation(for: workspace, problems: problems)) { [weak self] in
				self?.performRemoveTask(workspace)
			}
		}
	}

	/// After a repo was added to a workspace: the store has listed the workspaces again and dropped that workspace's status, which loads again.
	func repoAdded() {
		store.dispatch(.loadWorkspaceStatuses(fresh: false))
	}

	/// Deletes an inactive or invalid workspace, with no confirmation, as Ember does.
	func deleteWorkspace(_ workspace: Workspace) {
		guard deleting.insert(workspace.path).inserted else { return }
		Task {
			defer { deleting.remove(workspace.path) }
			guard await store.deleteWorkspace(workspace) else { return }
			store.dispatch(.loadWorkspaceStatuses(fresh: false))
		}
	}

	func handleKey(_ key: Layers.KeyPress) -> Bool { false }

	var hints: [(keys: String, description: String)] { [("a", "agents"), ("1/2/3", "active/inactive/all"), ("n", "new task")] }

	private func performRemoveTask(_ workspace: Workspace) {
		Task {
			guard await store.removeTask(workspace) else { return }
			store.dispatch(.loadWorkspaceStatuses(fresh: false))
		}
	}
}
