import CoreBindings
import Layers
import Store
import SwiftUI

/// One open Add Repo dialog, Ember's `AddRepoDialog`: a filterable single-select list of the profile's repos and an optional name postfix, then the add's progress in its place (`RepoOperationPhase`), as a modal layer over the window (`Surfaces.openAddRepoDialog`).
///
/// Its keys: Escape cancels, Enter adds the selected repo from a field and presses a focused button (`DialogKeys`), ↑ and ↓ move the selection while the filter has the focus, and `q` goes on to the stack's dismissal, which types in a field and cancels on a button.
/// Tab and Shift+Tab move the focus around its fields and buttons without ever leaving it, and Space presses the focused button, whose focus it draws itself.
@MainActor
@Observable
final class AddRepoDialogModel {
	static let layerName = "add-repo-dialog"

	/// In Tab order, which is the order they are drawn in.
	enum Focus: CaseIterable {
		case filter
		case postfix
		case cancel
		case add

		var isTextField: Bool { self == .filter || self == .postfix }
	}

	let target: AddRepoTarget
	/// The repos of the workspace's profile, a single-select list: the repo to add is its active row.
	var picker: RepoPicker
	var postfix = ""
	var focus = Focus.filter {
		didSet { if !focus.isTextField { clearFocus() } }
	}
	/// Once the add has started, the dialog shows its progress instead of the form.
	private(set) var operation: RepoOperationPhase?

	@ObservationIgnored private let store: Store
	@ObservationIgnored private let clearFocus: () -> Void
	@ObservationIgnored private let close: () -> Void
	@ObservationIgnored private let onAdded: () -> Void

	/// `close` closes the dialog; `onAdded` runs once a repo was added, after the store has listed the workspaces again.
	init(
		target: AddRepoTarget, repos: [RepoInfo], store: Store,
		clearFocus: @escaping () -> Void, close: @escaping () -> Void, onAdded: @escaping () -> Void
	) {
		self.target = target
		picker = RepoPicker(mode: .single, repos: repos)
		self.store = store
		self.clearFocus = clearFocus
		self.close = close
		self.onAdded = onAdded
	}

	/// The repo to add, as Ember's single-select list has it: the active row; none while the filter matches no repo.
	var selectedRepo: RepoInfo? { picker.active }

	/// Adds the selected repo as `<repo>` or `<repo>-<postfix>`; the core rejects a name the workspace has, or one that leaves it, as the add's failure.
	func submit() {
		guard operation == nil, let repo = selectedRepo else { return }
		let dirName = AddRepoTarget.worktreeDirName(repo: repo.name, postfix: postfix)
		focus = .cancel
		operation = .start(
			title: "Adding: \(dirName)",
			request: .addRepo(workspacePath: target.workspacePath, sourceRepoPath: repo.path, worktreeDirName: dirName),
			store: store, close: close, onDone: { [onAdded] _ in onAdded() })
	}

	func cancel() {
		if operation == nil { close() }
	}

	/// `q` (outside a field) and a click on the backdrop: cancel the form; while the add runs, `q` goes to its progress.
	func dismiss() {
		if let operation { operation.closeOrCancel() } else { close() }
	}

	func cycleFocus(backward: Bool) {
		guard operation == nil else { return }
		focus = FocusRing.next(after: focus, in: Focus.allCases, backward: backward) ?? focus
	}

	func handleKey(_ key: Layers.KeyPress) -> Bool {
		if let operation { return operation.handleKey(key) }
		guard key.modifiers.isDisjoint(with: [.control, .option, .command]) else { return false }
		if focus == .filter, picker.handleListKey(key) { return true }
		switch DialogKeys.route(key, focus: focus, inField: focus.isTextField) {
		case .cancel: close()
		case .submit: submit()
		case .press(let button): button == .add ? submit() : close()
		case .swallow: break
		case .pass: return false
		}
		return true
	}
}

struct AddRepoDialogView: View {
	@Bindable var model: AddRepoDialogModel
	@FocusState private var field: AddRepoDialogModel.Focus?

	var body: some View {
		RepoDialogFrame(identifier: AddRepoDialogModel.layerName, onBackdropClick: model.cancel) {
			if let operation = model.operation {
				RepoOperationProgressView(phase: operation)
			} else {
				form
			}
		}
		.syncedFocus($model.focus, $field, toField: { $0.isTextField ? $0 : nil }, toModel: { $0 })
	}

	@ViewBuilder private var form: some View {
		Text("Add Repo").font(.title3.weight(.semibold))
		dialogFieldLabel("Repository")
		TextField("Filter repos…", text: $model.picker.filter)
			.textFieldStyle(.roundedBorder)
			.focused($field, equals: .filter)
			.accessibilityIdentifier("add-repo-filter")
		let picker = model.picker
		RepoListView(
			repos: picker.visible, filter: picker.filter, active: picker.active, mode: picker.mode,
			isSelected: picker.isSelected, click: { model.picker.click($0) }, activate: { model.picker.activate($0) },
			identifierPrefix: "add-repo-repo-", height: 180)
		dialogFieldLabel("Name postfix (optional)")
		TextField("e.g. ref", text: $model.postfix)
			.textFieldStyle(.roundedBorder)
			.focused($field, equals: .postfix)
			.accessibilityIdentifier("add-repo-postfix")
		HStack(spacing: 10) {
			Spacer()
			DialogButton(title: "Cancel", isFocused: model.focus == .cancel, action: model.cancel)
			DialogButton(title: "Add Repo", isFocused: model.focus == .add, tint: .accentColor, action: model.submit)
		}
		.padding(.top, 4)
	}
}
