import CoreBindings
import Foundation
import Observation
import Store

/// One scope's Models card: the models its config describes (`claude.models`), each with where it is written, and
/// the sheet that adds or edits one.
///
/// The core owns the rules: a draft is checked by `check` as it changes, and saved only when nothing is wrong with it,
/// so the card can't write an entry the config's read would refuse. Its writes share the scope's queue, and the scope
/// is read again after each, since the names in every model list changed.
@MainActor
@Observable
final class ModelEntriesModel {
	enum Listing: Equatable {
		case loading
		case entries([ModelEntry])
		/// The list can't be read (a hand edit), with the core's message: nothing is edited until the file is fixed.
		case unreadable(String)
	}

	/// The entry being added or edited.
	struct Editor: Equatable, Identifiable {
		/// The entry of this scope's own file being edited; nil for a new one, and for a User Defaults entry edited on a
		/// profile's page, which becomes the profile's own.
		let previousID: String?
		let title: String
		var draft: ModelEntryDraft
		/// The fields typed into, whose refusals show: a new entry's empty fields aren't marked before they're reached.
		var touched: Set<ModelEntryField> = []
		var problem: ModelEntryProblem?
		/// Why the write was refused, when the file changed under the sheet.
		var failure: String?
		var saving = false
		var id: String { previousID ?? "$new" }
	}

	let profilePath: String?
	private(set) var listing: Listing = .loading
	var selectedID: String?
	private(set) var editor: Editor?

	@ObservationIgnored private let read: () async -> Result<[ModelEntry], ModelEntriesFailure>
	@ObservationIgnored private let check: (_ previousID: String?, ModelEntryDraft) -> ModelEntryProblem?
	@ObservationIgnored private let write: (_ previousID: String?, ModelEntryDraft) async -> String?
	@ObservationIgnored private let remove: (String) async -> Bool
	@ObservationIgnored private let offered: () -> ModelSuggestions?
	@ObservationIgnored private let reloadScope: () async -> Void
	@ObservationIgnored private let writes: SettingsWriteQueue

	/// `write` answers why it was refused, nil when it wrote; `offered` is the models Claude Code lists, when known.
	init(
		profilePath: String?, writes: SettingsWriteQueue,
		read: @escaping () async -> Result<[ModelEntry], ModelEntriesFailure>,
		check: @escaping (_ previousID: String?, ModelEntryDraft) -> ModelEntryProblem?,
		write: @escaping (_ previousID: String?, ModelEntryDraft) async -> String?,
		remove: @escaping (String) async -> Bool,
		offered: @escaping () -> ModelSuggestions?,
		reloadScope: @escaping () async -> Void
	) {
		self.profilePath = profilePath
		self.writes = writes
		self.read = read
		self.check = check
		self.write = write
		self.remove = remove
		self.offered = offered
		self.reloadScope = reloadScope
	}

	func reload() async {
		switch await read() {
		case .success(let entries):
			listing = .entries(entries)
			if !entries.contains(where: { $0.entry.id == selectedID }) { selectedID = nil }
		case .failure(let failure):
			listing = .unreadable(failure.message)
			selectedID = nil
		}
	}

	var entries: [ModelEntry] {
		if case .entries(let entries) = listing { entries } else { [] }
	}

	var selected: ModelEntry? { entries.first { $0.entry.id == selectedID } }

	/// A User Defaults entry on a profile's page isn't the profile's to remove.
	var canRemove: Bool { selected.map { $0.source != .userDefaults } ?? false }

	/// Where a row says its entry is written.
	func sourceLabel(_ source: ModelEntrySource) -> String {
		switch source {
		case .here: profilePath == nil ? "User Defaults" : "This profile"
		case .hereReplacingUserDefaults: "This profile, replacing User Defaults"
		case .userDefaults: "User Defaults"
		}
	}

	/// Where the sheet says Save writes.
	var savesTo: String { profilePath == nil ? "Saved to User Defaults" : "Saved to this profile" }

	// MARK: The sheet

	func add() {
		editor = Editor(
			previousID: nil, title: "Add Model", draft: ModelEntryDraft(id: "", name: "", family: "", version: "", answersAs: []))
		recheck()
	}

	func edit(_ id: String) {
		guard let entry = entries.first(where: { $0.entry.id == id }) else { return }
		selectedID = id
		editor = Editor(previousID: entry.source == .userDefaults ? nil : id, title: "Edit Model", draft: entry.entry)
		recheck()
	}

	func editSelected() {
		if let selectedID { edit(selectedID) }
	}

	func cancel() { editor = nil }

	func text(_ field: ModelEntryField) -> String {
		guard let draft = editor?.draft else { return "" }
		return switch field {
		case .id: draft.id
		case .name: draft.name
		case .family: draft.family
		case .version: draft.version
		}
	}

	func type(_ text: String, into field: ModelEntryField) {
		guard text != self.text(field) else { return }
		switch field {
		case .id: editor?.draft.id = text
		case .name: editor?.draft.name = text
		case .family: editor?.draft.family = text
		case .version: editor?.draft.version = text
		}
		editor?.touched.insert(field)
		recheck()
	}

	func addAnswersAs() { editor?.draft.answersAs.append("") }

	func typeAnswersAs(_ text: String, at index: Int) {
		guard let names = editor?.draft.answersAs, names.indices.contains(index) else { return }
		editor?.draft.answersAs[index] = text
	}

	func removeAnswersAs(at index: Int) {
		guard let names = editor?.draft.answersAs, names.indices.contains(index) else { return }
		editor?.draft.answersAs.remove(at: index)
	}

	/// What `field` says is wrong with it, once it has been typed into or a save was refused.
	func refusal(_ field: ModelEntryField) -> String? {
		guard let editor, let problem = editor.problem, problem.field == field, editor.touched.contains(field) else { return nil }
		return problem.message
	}

	var canSave: Bool { editor.map { $0.problem == nil && !$0.saving } ?? false }

	/// The IDs Claude Code lists that this scope describes none of yet, narrowed to what's typed into Model ID.
	var suggestedIDs: [ModelSuggestions.Row] {
		guard let editor else { return [] }
		let described = Set(entries.map(\.entry.id)).subtracting([editor.previousID].compactMap { $0 })
		return (offered()?.rows(for: .tier, typed: editor.draft.id) ?? []).filter { !described.contains($0.completion) }
	}

	func save() {
		guard canSave, let editor else { return }
		self.editor?.saving = true
		let id = editor.draft.id.trimmingCharacters(in: .whitespacesAndNewlines)
		writes.enqueue { [weak self, write, reloadScope] in
			if let refused = await write(editor.previousID, editor.draft) {
				self?.editor?.saving = false
				self?.editor?.failure = refused
				// The file changed under the sheet: the check says what's wrong now, if it's the draft.
				self?.editor?.touched = [.id, .name, .family, .version]
				self?.recheck(keepingFailure: true)
				return
			}
			self?.editor = nil
			await reloadScope()
			self?.selectedID = id
		}
	}

	func removeSelected() {
		guard canRemove, let id = selectedID else { return }
		writes.enqueue { [weak self, remove, reloadScope] in
			guard await remove(id) else { return }
			await reloadScope()
			_ = self
		}
	}

	private func recheck(keepingFailure: Bool = false) {
		guard let editor else { return }
		self.editor?.problem = check(editor.previousID, editor.draft)
		if !keepingFailure { self.editor?.failure = nil }
	}
}

extension ModelEntriesModel {
	convenience init(store: Store, profilePath: String?, writes: SettingsWriteQueue, offered: @escaping () -> ModelSuggestions?, reloadScope: @escaping () async -> Void) {
		self.init(
			profilePath: profilePath, writes: writes,
			read: { await store.modelEntries(profilePath: profilePath) },
			check: { store.checkModelEntry(profilePath: profilePath, previousID: $0, draft: $1) },
			write: { await store.setModelEntry(profilePath: profilePath, previousID: $0, draft: $1) },
			remove: { await store.removeModelEntry(profilePath: profilePath, id: $0) },
			offered: offered, reloadScope: reloadScope)
	}
}
