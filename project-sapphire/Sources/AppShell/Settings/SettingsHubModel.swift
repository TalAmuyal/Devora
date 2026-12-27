import CoreBindings
import Layers
import Store
import SwiftUI

/// A row of the Settings Hub's master list: the User Defaults (pinned first), a profile, or the New Profile form (pinned last).
enum SettingsRow: Equatable {
	case userDefaults
	case profile(Profile)
	case newProfile

	/// What the detail panel shows for the row: the same id keeps its scope, its form and its drafts.
	var id: String {
		switch self {
		case .userDefaults: "user-defaults"
		case .profile(let profile): "profile:\(profile.path)"
		case .newProfile: "new-profile"
		}
	}
}

/// A section of the settings a scope has, listed under the profiles in the master list: the cards the detail shows.
enum SettingsSection: String, CaseIterable, Identifiable {
	/// What no other section holds.
	case general = "General"
	/// The profile's repos and knowledge bases, and how the repos are kept up to date.
	case repos = "Repos"
	/// Which Claude Code runs, with which models and effort.
	case models = "Models"
	/// What an agent's instructions are made of: its sections, and its templates.
	case agentPrompt = "Agent system prompt"
	/// Which of Claude Code's tools agents have, and what they hear of artifacts.
	case agentTools = "Agent tools"
	/// The app's colors, one setting for every profile, which each shows and edits.
	case lookAndFeel = "Look & feel"
	/// A profile's alone (`SettingsHubModel.sections`).
	case deleteProfile = "Delete profile"

	var id: String { rawValue }

	var symbol: String {
		switch self {
		case .general: "gearshape"
		case .repos: "folder"
		case .models: "cpu"
		case .agentPrompt: "text.bubble"
		case .agentTools: "wrench.and.screwdriver"
		case .lookAndFeel: "paintpalette"
		case .deleteProfile: "trash"
		}
	}
}

/// One opening of the Settings Hub, Ember's `SettingsHub`: the profiles beside the focused row's detail, on a page layer over the Workspace Hub (`Surfaces.openSettingsHub`).
///
/// The profiles are the store's; it lists them again on opening and after a change it makes (a clone, a deletion).
/// The detail of the User Defaults and of a profile has the settings cards at that scope (`ConfigSettingsModel`); the New Profile row's is the profile form.
@MainActor
@Observable
final class SettingsHubModel {
	static let layerName = "settings-hub"

	/// Which row a new opening focuses: the active profile's, or the New Profile row (the profile dropdown's "New Profile…").
	enum Opening {
		case list
		case newProfile
		/// The active profile's row, on the Agent system prompt section (the Command Palette's "Prompt Sections").
		case agentPrompt
	}

	let store: Store
	/// False until the profiles are listed, while the list shows its loading placeholder.
	private(set) var loaded = false
	private(set) var cursor = ListCursor()
	/// The section of the focused row's settings the detail shows; General when the Hub opens.
	private(set) var section = SettingsSection.general
	/// The last row with settings (the User Defaults or a profile) that was selected: choosing a section while the New
	/// Profile row is selected goes back to it, since the New Profile form has no settings.
	private(set) var lastScopeRow = SettingsRow.userDefaults

	/// The footer's key hints. The list has no keys of its own: it is used with the pointer.
	let keyHints: [(String, String)] = [("q/Esc", "close")]
	/// The profiles' repos, by profile path, loaded when a profile's row is first focused.
	private(set) var repos: [String: [RepoInfo]] = [:]
	/// The focused row's settings, for the User Defaults or a profile.
	private(set) var scope: ConfigSettingsModel?
	/// The app's settings, which every row shows alike (`scope(for:)`).
	private(set) var appScope: ConfigSettingsModel?
	/// The New Profile row's form, while that row is focused.
	private(set) var form: ProfileFormModel?
	/// The sections editor of the selected row's scope, which the Agent system prompt section shows; loaded when first shown.
	private(set) var promptSections: PromptSectionsModel?
	/// The scope's prompt templates, shown under its sections in Agent system prompt.
	private(set) var promptTemplates: PromptTemplatesModel?
	/// The row `scope` and `form` were made for.
	@ObservationIgnored private var detailRow: String?

	/// Closes the Settings Hub, revealing the Workspace Hub beneath, which reloads.
	@ObservationIgnored var close: () -> Void = {}
	/// Asks with a confirmation dialog, then runs the action if the user confirms; a notice (no Cancel) runs nothing.
	@ObservationIgnored var confirm: (Confirmation, @escaping () -> Void) -> Void = { _, _ in }
	/// Opens the Clone Repo dialog for a profile; the closure runs once the repo was cloned.
	@ObservationIgnored var cloneRepo: (_ profilePath: String, _ onCloned: @escaping () -> Void) -> Void = { _, _ in }
	@ObservationIgnored private let opening: Opening
	@ObservationIgnored private let isEditingText: () -> Bool
	@ObservationIgnored private let clearFocus: () -> Void
	@ObservationIgnored private var repoLoads: Set<String> = []
	@ObservationIgnored private var promptSectionsLoaded = false

	init(store: Store, opening: Opening, isEditingText: @escaping () -> Bool, clearFocus: @escaping () -> Void) {
		self.store = store
		self.opening = opening
		self.isEditingText = isEditingText
		self.clearFocus = clearFocus
	}

	var rows: [SettingsRow] {
		[.userDefaults] + store.profiles.map(SettingsRow.profile) + [.newProfile]
	}

	var focusedRow: SettingsRow {
		let rows = rows
		return rows[cursor.position(in: rows.count) ?? 0]
	}

	/// The settings a card shows: the focused row's, or the app's.
	func scope(for card: ConfigCard) -> ConfigSettingsModel? { card.isAppWide ? appScope : scope }

	/// The sections the list offers: only a profile can be deleted.
	var sections: [SettingsSection] {
		var row = focusedRow
		if row == .newProfile { row = lastScopeRow }
		return SettingsSection.allCases.filter { $0 != .deleteProfile || row != .userDefaults }
	}

	func isActive(_ profile: Profile) -> Bool { profile.path == store.selectedProfilePath }

	/// Lists the profiles, then focuses the active profile's row (the User Defaults' without one), or the New Profile row.
	func load() {
		Task {
			await store.listProfiles()
			loaded = true
			switch opening {
			case .newProfile:
				cursor.select(rows.count - 1)
			case .list:
				cursor.select(activeRowIndex)
			case .agentPrompt:
				section = .agentPrompt
				cursor.select(activeRowIndex)
			}
			focusChanged()
		}
	}

	/// Selects a row, once the user agreed to discard an unsaved section's draft; the New Profile row's gives its name
	/// field the focus, since the form is all it has.
	func select(_ row: SettingsRow) {
		guard rows.contains(row), row.id != focusedRow.id else { return }
		leavingPromptSections { [weak self] in
			if row == .newProfile { self?.focusForm() } else { self?.show(row) }
		}
	}

	private func show(_ row: SettingsRow) {
		guard let index = rows.firstIndex(of: row) else { return }
		cursor.select(index)
		focusChanged()
	}

	/// Shows the section for the selected row; from the New Profile row, for the row selected before it.
	func select(_ section: SettingsSection) {
		guard section != self.section || focusedRow == .newProfile else { return }
		leavingPromptSections { [weak self] in
			guard let self else { return }
			self.section = section
			if case .newProfile = focusedRow, let index = rows.firstIndex(of: lastScopeRow) {
				cursor.select(index)
				focusChanged()
			}
			loadPromptSectionsIfShown()
		}
	}

	/// Closes, once the user agreed to discard an unsaved section's draft.
	func requestClose() {
		leavingPromptSections { [weak self] in self?.close() }
	}

	/// Runs `then`, asking first while the Agent system prompt section shows a section's unsaved draft.
	private func leavingPromptSections(_ then: @escaping () -> Void) {
		guard section == .agentPrompt, let promptSections else { return then() }
		promptSections.discardingChanges { [weak self] in
			guard let templates = self?.promptTemplates else { return then() }
			templates.discardingChanges(then)
		}
	}

	private func loadPromptSectionsIfShown() {
		guard section == .agentPrompt, let promptSections, !promptSectionsLoaded else { return }
		promptSectionsLoaded = true
		Task { await promptSections.reload() }
		if let promptTemplates { Task { await promptTemplates.reload() } }
	}

	/// Deletes a profile from the registry after a confirmation, or, while open tabs use it, says so in a notice instead.
	/// Deleting the last one closes the Settings Hub over the first-run welcome.
	func delete(_ profile: Profile) {
		let blockers = store.tabs(usingProfile: profile.path)
		guard blockers.isEmpty else {
			confirm(
				Confirmation(
					title: "Cannot delete profile \"\(profile.name)\"",
					intro: "These open sessions are using it:",
					items: blockers.map { .init(name: $0.title, detail: "") },
					warning: "Close them first, then delete the profile.",
					confirmLabel: "OK", cancelLabel: nil, isDestructive: false),
				{})
			return
		}
		confirm(
			Confirmation(
				title: "Delete profile \"\(profile.name)\"?",
				intro: "This removes the profile from Devora's registry only. The directory \(profile.path) and everything in it remains on disk.",
				confirmLabel: "Delete Profile")
		) { [weak self] in
			Task { await self?.performDelete(profile) }
		}
	}

	func cloneRepo(into profile: Profile) {
		cloneRepo(profile.path) { [weak self] in
			Task { await self?.refreshAfterClone(profile.path) }
		}
	}

	/// The page's keys: only `q` and Escape, which close it; the list is used with the pointer, so it has no keys of its own.
	/// Keys typed into a field are the field's, Escape leaving it; the form's keys are its own while it has the focus; `q` and Escape go on to the stack's dismissal.
	func handleKey(_ key: Layers.KeyPress) -> Bool {
		if let form, form.focus != nil { return handleFormKey(key, form: form) }
		if isEditingText() {
			guard key.keyCode == KeyCode.escape else { return false }
			scope?.focusedKey = nil
			appScope?.focusedKey = nil
			clearFocus()
			return true
		}
		guard loaded, key.modifiers.isDisjoint(with: [.control, .option, .command]) else { return false }
		switch key.characters {
		case "q": requestClose()
		default:
			if key.keyCode == KeyCode.escape { requestClose() } else { return key.isUnusedOnAPage }
		}
		return true
	}

	private func handleFormKey(_ key: Layers.KeyPress, form: ProfileFormModel) -> Bool {
		if key.keyCode == KeyCode.tab, key.modifiers.isSubset(of: .shift) {
			form.cycleFocus(backward: key.modifiers.contains(.shift))
			return true
		}
		if key.keyCode == KeyCode.escape, key.modifiers.isDisjoint(with: [.control, .option, .command]) {
			form.focus = nil
			return true
		}
		return form.handleKey(key)
	}

	/// Focuses the New Profile row and gives its name field the focus, which reaches the field the form's view makes on
	/// the main actor's next turn (`.syncedFocus`).
	private func focusForm() {
		show(.newProfile)
		form?.focus = .name
	}

	/// Makes the focused row's detail when the row changed, and loads a profile's repos the first time its row is focused.
	private func focusChanged() {
		let row = focusedRow
		if case .newProfile = row {} else { lastScopeRow = row }
		if section == .deleteProfile, row == .userDefaults { section = .general }
		guard row.id != detailRow else { return }
		detailRow = row.id
		form = nil
		scope = nil
		appScope = nil
		promptSections = nil
		promptTemplates = nil
		clearFocus()
		switch row {
		case .userDefaults:
			showScope(profilePath: nil)
		case .profile(let profile):
			showScope(profilePath: profile.path)
			loadRepos(of: profile.path)
		case .newProfile:
			form = ProfileFormModel(
				store: store, hasCancel: true,
				onCancel: { [weak self] in self?.cancelForm() },
				clearFocus: clearFocus,
				onRegistered: { [weak self] path in
					self?.store.activateProfile(path)
					self?.close()
				})
		}
	}

	private func showScope(profilePath: String?) {
		let scope = ConfigSettingsModel(store: store, profilePath: profilePath)
		self.scope = scope
		let appScope = ConfigSettingsModel.app(store: store)
		self.appScope = appScope
		Task { await scope.reload() }
		Task { await appScope.reload() }
		let sections = PromptSectionsModel(
			store: store, profilePath: profilePath,
			profileName: profilePath.flatMap { path in store.profiles.first { $0.path == path }?.name })
		sections.isEditingText = isEditingText
		sections.confirm = { [weak self] confirmation, action in self?.confirm(confirmation, action) }
		promptSections = sections
		let templates = PromptTemplatesModel(store: store, profilePath: profilePath, profileName: sections.profileName)
		templates.confirm = { [weak self] confirmation, action in self?.confirm(confirmation, action) }
		linkPromptCards(sections: sections, templates: templates)
		// A rename also renames the default template in the config.
		let relist = templates.changed
		templates.changed = { [weak scope] in
			relist()
			Task { await scope?.agent?.reload() }
		}
		promptTemplates = templates
		promptSectionsLoaded = false
		loadPromptSectionsIfShown()
	}

	/// The form's Cancel goes back to the active profile's row, as Ember's does.
	private func cancelForm() {
		cursor.select(activeRowIndex)
		focusChanged()
	}

	/// The active profile's row, or the User Defaults' without one.
	private var activeRowIndex: Int {
		store.profiles.firstIndex { $0.path == store.selectedProfilePath }.map { $0 + 1 } ?? 0
	}

	private func loadRepos(of path: String) {
		guard repos[path] == nil, !repoLoads.contains(path) else { return }
		repoLoads.insert(path)
		Task {
			defer { repoLoads.remove(path) }
			// A failed call has its banner; the card stays loading, as Ember's does.
			guard let loaded = await store.registeredRepos(inProfile: path) else { return }
			repos[path] = loaded
		}
	}

	private func performDelete(_ profile: Profile) async {
		guard await store.unregisterProfile(path: profile.path) else { return }
		repos[profile.path] = nil
		// Not on the next profile's Delete, where the pointer still is.
		section = .general
		if store.profiles.isEmpty {
			// Back to the Workspace Hub, which shows the first-run welcome.
			close()
			return
		}
		focusChanged()
	}

	/// After a clone: the repo counts and the profile's repos are stale.
	private func refreshAfterClone(_ path: String) async {
		repos[path] = nil
		await store.listProfiles()
		loadRepos(of: path)
	}
}
