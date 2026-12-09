import CoreBindings
import Foundation
import Observation
import Store

/// A profile's Knowledge Bases card (`devora-agent-space`'s `bases`): its repos and folders where the team keeps what
/// every agent should know, each with its purpose and how to contribute, and the sheet that adds or edits one.
///
/// The core owns the rules: a draft is checked as it changes and saved only when nothing is wrong with it. Writes share
/// the scope's queue, and the list is read again after each.
@MainActor
@Observable
final class KnowledgeBasesModel {
	enum Kind: String, CaseIterable {
		case repo
		case folder
	}

	/// The base being added or edited.
	struct Editor: Equatable, Identifiable {
		/// The base being edited; nil for a new one.
		let previous: KnowledgeBaseLocation?
		let title: String
		var kind: Kind
		var repo: String
		var folder: String
		var purpose: String
		var contribute: String
		/// Whether How to contribute was typed into: until it is, it follows the kind's default.
		var contributeTyped: Bool
		/// The fields typed into, whose refusals show.
		var touched: Set<KnowledgeBaseField> = []
		var refusal: KnowledgeBaseRefusal?
		/// Why the write was refused, when the file changed under the sheet.
		var failure: String?
		var saving = false
		var id: String { previous.map(KnowledgeBasesModel.id) ?? "$new" }

		var base: KnowledgeBase {
			KnowledgeBase(
				location: kind == .repo ? .repo(name: repo) : .folder(path: folder), purpose: purpose, contribute: contribute)
		}
	}

	let profilePath: String
	/// Nil until the first read.
	private(set) var bases: [ListedKnowledgeBase]?
	/// The profile's repos, which a repo base is chosen from.
	private(set) var repos: [String] = []
	var selectedID: String?
	private(set) var editor: Editor?

	@ObservationIgnored private let read: () async -> [ListedKnowledgeBase]?
	@ObservationIgnored private let readRepos: () async -> [String]
	@ObservationIgnored private let check: (_ previous: KnowledgeBaseLocation?, KnowledgeBase) -> KnowledgeBaseRefusal?
	@ObservationIgnored private let write: (_ previous: KnowledgeBaseLocation?, KnowledgeBase?) async -> String?
	@ObservationIgnored private let defaults: KnowledgeBaseDefaults
	@ObservationIgnored private let writes: SettingsWriteQueue

	/// `write` answers why it was refused, nil when it wrote.
	init(
		profilePath: String, writes: SettingsWriteQueue, defaults: KnowledgeBaseDefaults,
		read: @escaping () async -> [ListedKnowledgeBase]?,
		readRepos: @escaping () async -> [String],
		check: @escaping (_ previous: KnowledgeBaseLocation?, KnowledgeBase) -> KnowledgeBaseRefusal?,
		write: @escaping (_ previous: KnowledgeBaseLocation?, KnowledgeBase?) async -> String?
	) {
		self.profilePath = profilePath
		self.writes = writes
		self.defaults = defaults
		self.read = read
		self.readRepos = readRepos
		self.check = check
		self.write = write
	}

	nonisolated static func id(_ location: KnowledgeBaseLocation) -> String {
		switch location {
		case .repo(let name): "repo:\(name)"
		case .folder(let path): "folder:\(path)"
		}
	}

	/// What a row names its base by: the repo's name, or the folder's path.
	static func name(_ location: KnowledgeBaseLocation) -> String {
		switch location {
		case .repo(let name): "\(name) (repo)"
		case .folder(let path): "\(path) (folder)"
		}
	}

	func reload() async {
		if let bases = await read() {
			self.bases = bases
			if !bases.contains(where: { Self.id($0.base.location) == selectedID }) { selectedID = nil }
		}
		repos = await readRepos()
	}

	var selected: ListedKnowledgeBase? { bases?.first { Self.id($0.base.location) == selectedID } }

	// MARK: The sheet

	/// Opens the sheet on the first repo that isn't a base yet, or on a folder when every repo is one (or there is
	/// none), so it never opens on a draft the core already refuses.
	func add() {
		let taken = Set((bases ?? []).compactMap { listed -> String? in
			if case .repo(let name) = listed.base.location { name } else { nil }
		})
		let repo = repos.first { !taken.contains($0) }
		editor = Editor(
			previous: nil, title: "Add Knowledge Base", kind: repo == nil ? .folder : .repo, repo: repo ?? "", folder: "",
			purpose: "", contribute: repo == nil ? defaults.folderContribute : defaults.repoContribute, contributeTyped: false)
		recheck()
	}

	func editSelected() {
		guard let base = selected?.base else { return }
		var editor = Editor(
			previous: base.location, title: "Edit Knowledge Base", kind: .repo, repo: "", folder: "", purpose: base.purpose,
			contribute: base.contribute, contributeTyped: true)
		switch base.location {
		case .repo(let name): editor.repo = name
		case .folder(let path):
			editor.kind = .folder
			editor.folder = path
		}
		self.editor = editor
		recheck()
	}

	func cancel() { editor = nil }

	func choose(kind: Kind) {
		guard var editor, editor.kind != kind else { return }
		editor.kind = kind
		if !editor.contributeTyped {
			editor.contribute = kind == .repo ? defaults.repoContribute : defaults.folderContribute
		}
		self.editor = editor
		recheck()
	}

	func choose(repo: String) {
		editor?.repo = repo
		editor?.touched.insert(.location)
		recheck()
	}

	func choose(folder: String) {
		editor?.folder = folder
		editor?.touched.insert(.location)
		recheck()
	}

	func type(purpose: String) {
		guard purpose != editor?.purpose else { return }
		editor?.purpose = purpose
		editor?.touched.insert(.purpose)
		recheck()
	}

	func type(contribute: String) {
		guard contribute != editor?.contribute else { return }
		editor?.contribute = contribute
		editor?.contributeTyped = true
		editor?.touched.insert(.contribute)
		recheck()
	}

	/// What `field` says is wrong with it, once it has been typed into or a save was refused.
	func refusal(_ field: KnowledgeBaseField) -> String? {
		guard let editor, let refusal = editor.refusal, refusal.field == field, editor.touched.contains(field) else { return nil }
		return refusal.message
	}

	var canSave: Bool { editor.map { $0.refusal == nil && !$0.saving } ?? false }

	func save() {
		guard canSave, let editor else { return }
		self.editor?.saving = true
		let base = editor.base
		writes.enqueue { [weak self, write] in
			if let refused = await write(editor.previous, base) {
				self?.editor?.saving = false
				self?.editor?.failure = refused
				self?.editor?.touched = [.location, .purpose, .contribute]
				self?.recheck(keepingFailure: true)
				return
			}
			self?.editor = nil
			await self?.reload()
			self?.selectedID = Self.id(base.location)
		}
	}

	func removeSelected() {
		guard let location = selected?.base.location else { return }
		writes.enqueue { [weak self, write] in
			guard await write(location, nil) == nil else { return }
			await self?.reload()
		}
	}

	private func recheck(keepingFailure: Bool = false) {
		guard let editor else { return }
		self.editor?.refusal = check(editor.previous, editor.base)
		if !keepingFailure { self.editor?.failure = nil }
	}
}

extension KnowledgeBasesModel {
	/// The card of `profilePath`, over the store's calls; nil when the core can't say what the defaults are.
	convenience init?(store: Store, profilePath: String, writes: SettingsWriteQueue) {
		guard let defaults = store.knowledgeBaseDefaults() else { return nil }
		self.init(
			profilePath: profilePath, writes: writes, defaults: defaults,
			read: { await store.knowledgeBases(profilePath: profilePath) },
			readRepos: { await store.registeredRepos(inProfile: profilePath)?.map(\.name) ?? [] },
			check: { store.checkKnowledgeBase(profilePath: profilePath, previous: $0, base: $1) },
			write: { await store.writeKnowledgeBase(profilePath: profilePath, previous: $0, base: $1) })
	}
}
