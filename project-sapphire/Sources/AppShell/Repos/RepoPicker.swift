import CoreBindings
import Layers

/// The selection of a dialog's filterable repo list (Add Repo's, New Task's and New Agent's): its filter, its active
/// row (the cursor), and, in a multi-select list, the repos chosen; drawn by `RepoListView`.
///
/// It owns only the list's own keys, for its dialog to hand over while the filter has the focus (`handleListKey`); the
/// focus, Tab, Escape and Space are the dialog's.
struct RepoPicker: Equatable {
	let mode: RepoListView.Mode
	/// The repos the profile has, in its order.
	private(set) var repos: [RepoInfo]
	/// A new filter moves the cursor to its first match; SwiftUI writes the field's same text back as it leaves the field,
	/// which moves nothing.
	var filter = "" {
		didSet { if filter != oldValue { cursor.select(0) } }
	}
	private(set) var cursor = ListCursor()
	/// The paths of the repos chosen, in a multi-select list; a single-select list's choice is its active row.
	private(set) var selected: Set<String>

	init(mode: RepoListView.Mode, repos: [RepoInfo], selected: Set<String> = []) {
		self.mode = mode
		self.repos = repos
		self.selected = selected
	}

	/// The repos whose name contains the filter, ignoring case and the spaces around it.
	var visible: [RepoInfo] { repos.matching(filter) }

	/// The cursor's row; none while the filter matches no repo.
	var active: RepoInfo? {
		let visible = visible
		return cursor.position(in: visible.count).map { visible[$0] }
	}

	/// The chosen repos' paths, in the profile's order.
	var selectedPaths: [String] { repos.map(\.path).filter(selected.contains) }

	func isSelected(_ repo: RepoInfo) -> Bool {
		mode == .single ? repo == active : selected.contains(repo.path)
	}

	/// Moves the cursor by `delta` rows, stopping at either end.
	mutating func move(by delta: Int) {
		cursor.move(by: delta, in: visible.count)
	}

	/// Makes `repo` the active row, as selecting it in the list does, without choosing it.
	mutating func activate(_ repo: RepoInfo) {
		if let index = visible.firstIndex(of: repo) { cursor.select(index) }
	}

	/// Chooses `repo`, or unchooses it; a single-select list has no choice apart from its active row.
	mutating func toggle(_ repo: RepoInfo) {
		guard mode == .multi else { return }
		if selected.remove(repo.path) == nil { selected.insert(repo.path) }
	}

	/// A click on a repo's row: it becomes the active one, and in a multi-select list it's chosen or unchosen, as Ember's.
	mutating func click(_ repo: RepoInfo) {
		toggle(repo)
		activate(repo)
	}

	/// After a clone: the profile's repos, listed again, with the clone chosen too, as Ember's `refreshAfterClone` does;
	/// the choices still there and the filter are kept.
	mutating func reposChanged(_ repos: [RepoInfo], selecting path: String) {
		self.repos = repos
		selected = selected.intersection(repos.map(\.path))
		if mode == .multi { selected.insert(path) }
	}

	/// The list's keys, while its filter has the focus: ↑ and ↓ move the cursor, and in a multi-select list Enter
	/// chooses or unchooses the active repo. Returns whether the key was one of them; any other is the dialog's.
	mutating func handleListKey(_ key: Layers.KeyPress) -> Bool {
		switch key.keyCode {
		case KeyCode.downArrow:
			move(by: 1)
		case KeyCode.upArrow:
			move(by: -1)
		case KeyCode.returnKey where mode == .multi, KeyCode.keypadEnter where mode == .multi:
			if let active { toggle(active) }
		default:
			return false
		}
		return true
	}
}
