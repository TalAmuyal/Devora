import AppKit
import CoreBindings
import Layers
import Observation
import Store
import SwiftUI

/// The Prompt Sections page (ADR-012): the global inventory and, opened for a profile, that profile's, in one list,
/// with the selected entry's editor beside it. Devora edits only what it stores: a linked file shows its content, and
/// opens in its own app.
@MainActor
@Observable
final class PromptSectionsModel {
	static let layerName = "prompt-sections"

	/// An entry, by its scope (nil: global) and name; a built-in section is known by its name alone.
	struct Key: Hashable {
		let profilePath: String?
		let name: String
		var builtin = false
		static func builtin(_ name: String) -> Key { Key(profilePath: nil, name: name, builtin: true) }
	}

	/// What the editor holds: an entry being written or linked, or an existing one being edited.
	struct Draft: Equatable {
		var profilePath: String?
		/// The entry's name as stored; nil for a new one.
		var original: String?
		var name: String
		/// A linked entry's file; nil for one Devora stores.
		var linkedFile: String?
		/// Why the linked file can't be used, as the core reads it.
		var fileProblem: String?
		var content: String
		/// What was read, to tell an edit from none.
		var saved: String
		var savedName: String?
		var savedLinkedFile: String?
		/// A built-in section, shown as it is: nothing of it can be changed here.
		var readOnly = false
	}

	enum Adding {
		case write
		case link
	}

	let profilePath: String?
	let profileName: String?
	private(set) var global: [PromptSection]?
	private(set) var profile: [PromptSection]?
	private(set) var builtin: [BuiltinSection] = []
	private(set) var selected: Key?
	var draft: Draft?
	/// Why the last save, link, rename or removal was refused.
	private(set) var refusal: String?
	/// The agents a rename couldn't reach, which show the entry missing.
	private(set) var unreached: [String] = []
	let budget: UInt64

	@ObservationIgnored let store: Store
	@ObservationIgnored var close: () -> Void = {}
	/// Called after a section is written, renamed or removed (with the rename; its profilePath is nil for a global section), so the
	/// templates card offers the sections as they are now.
	@ObservationIgnored var changed: (_ renamed: (profilePath: String?, from: String, to: String)?) -> Void = { _ in }
	@ObservationIgnored var confirm: (Confirmation, @escaping () -> Void) -> Void = { _, _ in }
	/// Picks a file to link (an open panel); nil when the user cancelled.
	@ObservationIgnored var pickFile: () -> String? = {
		let panel = NSOpenPanel()
		panel.canChooseFiles = true
		panel.canChooseDirectories = false
		panel.allowsMultipleSelection = false
		return panel.runModal() == .OK ? panel.url?.path : nil
	}
	@ObservationIgnored var isEditingText: () -> Bool = { false }

	init(store: Store, profilePath: String?, profileName: String?) {
		self.store = store
		self.profilePath = profilePath
		self.profileName = profileName
		budget = store.promptSectionLimits()?.budget ?? 8 * 1024
	}

	var isDirty: Bool {
		guard let draft, !draft.readOnly else { return false }
		return draft.original == nil || draft.content != draft.saved || draft.name != draft.savedName
			|| draft.linkedFile != draft.savedLinkedFile
	}

	func load(select name: String?, scope: String?, adding: Adding?) async {
		await reload()
		if let adding {
			add(adding, in: scope)
		} else if let name {
			await select(Key(profilePath: scope, name: name))
		}
	}

	func reload() async {
		if let global = await store.promptSections(profilePath: nil) { self.global = global }
		if let profilePath, let profile = await store.promptSections(profilePath: profilePath) { self.profile = profile }
		if let builtin = store.builtinPromptSections() { self.builtin = builtin }
	}

	func entries(_ profilePath: String?) -> [PromptSection]? {
		profilePath == nil ? global : profile
	}

	func entry(_ key: Key) -> PromptSection? {
		if key.builtin {
			return builtin.first { $0.name == key.name }.map {
				PromptSection(name: $0.name, key: $0.key, linkedFile: nil, size: $0.size, problem: nil, usedBy: [], inTemplates: [])
			}
		}
		return entries(key.profilePath)?.first { $0.name == key.name }
	}

	/// Selects an entry, asking first when the editor has changes it would lose.
	func choose(_ key: Key?) {
		guard key != selected else { return }
		discardingChanges { [weak self] in
			guard let self else { return }
			if let key {
				Task { await self.select(key) }
			} else {
				selected = nil
				draft = nil
			}
		}
	}

	private func select(_ key: Key) async {
		guard let entry = entry(key) else { return }
		selected = key
		refusal = nil
		if key.builtin {
			let content = await store.builtinPromptSectionContent(name: key.name) ?? ""
			draft = Draft(
				profilePath: nil, original: key.name, name: key.name, linkedFile: nil,
				content: content, saved: content, savedName: key.name, savedLinkedFile: nil, readOnly: true)
			return
		}
		let content = entry.problem == nil ? await store.promptSectionContent(profilePath: key.profilePath, name: key.name) : nil
		draft = Draft(
			profilePath: key.profilePath, original: key.name, name: key.name, linkedFile: entry.linkedFile,
			content: content ?? "", saved: content ?? "", savedName: key.name, savedLinkedFile: entry.linkedFile)
	}

	/// Starts a new entry in `scope` (nil: global): written here, or linked to a file the user picks.
	func add(_ adding: Adding, in scope: String?) {
		discardingChanges { [weak self] in
			guard let self else { return }
			var linkedFile: String?
			if adding == .link {
				guard let file = pickFile() else { return }
				linkedFile = file
			}
			let name = linkedFile.map { (($0 as NSString).lastPathComponent as NSString).deletingPathExtension } ?? ""
			selected = nil
			refusal = nil
			draft = Draft(
				profilePath: scope, original: nil, name: name, linkedFile: linkedFile, content: "", saved: "", savedName: nil)
			if let linkedFile { readLinked(linkedFile) }
		}
	}

	/// Points a linked entry at another file.
	func chooseFile() {
		guard draft?.linkedFile != nil, let file = pickFile() else { return }
		draft?.linkedFile = file
		draft?.content = ""
		draft?.fileProblem = nil
		readLinked(file)
	}

	/// Shows what linking `file` would, as the core reads it: its rules (a size, text, a regular file) keep a wrong pick
	/// from filling the editor or blocking the app.
	private func readLinked(_ file: String) {
		Task {
			let read = await store.promptSectionFile(path: file)
			guard draft?.linkedFile == file else { return }
			switch read {
			case .success(let content): draft?.content = content
			case .failure(let problem): draft?.fileProblem = problem.message
			}
		}
	}

	func openFile() {
		guard let file = draft?.linkedFile else { return }
		NSWorkspace.shared.open(URL(fileURLWithPath: file))
	}

	var nameRefusal: String? {
		guard let draft else { return nil }
		return store.checkPromptSectionName(profilePath: draft.profilePath, name: draft.name, previous: draft.original)
	}

	/// Saves the draft. A built-in section is never saved: its draft names no scope, so saving it would write a
	/// global section over the user's own of that name.
	func save() {
		guard let draft, !draft.readOnly, nameRefusal == nil else { return }
		Task {
			refusal = nil
			unreached = []
			var renamed: (profilePath: String?, from: String, to: String)?
			if let original = draft.original, original != draft.name {
				switch await store.renamePromptSection(profilePath: draft.profilePath, from: original, to: draft.name) {
				case .success(let unreached):
					self.unreached = unreached
					renamed = (draft.profilePath, original, draft.name)
				case .failure(let refusal):
					self.refusal = refusal.message
					return
				}
			}
			if let file = draft.linkedFile {
				if draft.original == nil || entry(Key(profilePath: draft.profilePath, name: draft.original!))?.linkedFile != file {
					refusal = await store.linkPromptSection(profilePath: draft.profilePath, name: draft.name, target: file)
				}
			} else if draft.content != draft.saved || draft.original == nil {
				refusal = await store.savePromptSection(profilePath: draft.profilePath, name: draft.name, content: draft.content)
			}
			if refusal == nil || renamed != nil { changed(renamed) }
			guard refusal == nil else { return }
			await reload()
			await select(Key(profilePath: draft.profilePath, name: draft.name))
		}
	}

	/// Removes the selected section. A built-in one is never removed, whatever the user has of the same name.
	func removeSelected() {
		guard let selected, !selected.builtin, let entry = entry(selected) else { return }
		let used = entry.usedBy.count
		let confirmation = Confirmation(
			title: "Remove \"\(entry.name)\"?",
			intro: used == 0
				? (entry.linkedFile == nil ? "Its text is deleted." : "The link goes; the file stays as it is.")
				: "\(used == 1 ? "1 agent uses" : "\(used) agents use") it: they keep its last text, and their chats say it's missing.",
			confirmLabel: "Remove")
		confirm(confirmation) { [weak self] in
			guard let self else { return }
			Task {
				self.refusal = await self.store.removePromptSection(profilePath: selected.profilePath, name: selected.name)
				guard self.refusal == nil else { return }
				self.selected = nil
				self.draft = nil
				self.changed(nil)
				await self.reload()
			}
		}
	}

	/// Runs `then` at once, or, with an unsaved draft, once the user agrees to discard it: the draft is dropped first, so
	/// that an editor kept open (Settings' section, left and shown again) doesn't bring back what was discarded.
	func discardingChanges(_ then: @escaping () -> Void) {
		guard isDirty, let draft else { return then() }
		confirm(
			Confirmation(
				title: "Discard the changes to \"\(draft.name.isEmpty ? "the new section" : draft.name)\"?",
				intro: "They aren't saved.", confirmLabel: "Discard")
		) { [weak self] in
			self?.discardDraft()
			then()
		}
	}

	/// Back to the entry as it is stored, or, for a new one, to no entry.
	private func discardDraft() {
		guard var draft, draft.original != nil else {
			draft = nil
			selected = nil
			return
		}
		let relink = draft.linkedFile != draft.savedLinkedFile
		draft.name = draft.savedName ?? draft.name
		draft.content = draft.saved
		draft.linkedFile = draft.savedLinkedFile
		if relink { draft.fileProblem = nil }
		self.draft = draft
		refusal = nil
		if relink, let file = draft.linkedFile { readLinked(file) }
	}

	func requestClose() {
		discardingChanges { [weak self] in self?.close() }
	}

	func handleKey(_ key: Layers.KeyPress) -> Bool {
		if key.keyCode == KeyCode.escape, key.modifiers.isDisjoint(with: [.control, .option, .command, .shift]) {
			requestClose()
			return true
		}
		return isEditingText() ? false : key.isUnusedOnAPage
	}
}

struct PromptSectionsView: View {
	@Bindable var model: PromptSectionsModel
	/// Shown inside another page, which has its own title and way out: without the header.
	var embedded = false

	var body: some View {
		VStack(spacing: 0) {
			if !embedded {
				HStack {
					Text("Prompt Sections").font(.title2.weight(.semibold))
					Spacer()
					if let name = model.profileName { Text("Profile: \(name)").foregroundStyle(.secondary) }
					Button("Done") { model.requestClose() }
						.accessibilityIdentifier("prompt-sections-done")
				}
				.padding(16)
				Divider()
			}
			HStack(spacing: 0) {
				sidebar.frame(width: 300)
				Divider()
				detail.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
			}
		}
		.background(.windowBackground)
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier(PromptSectionsModel.layerName)
	}

	private var sidebar: some View {
		VStack(spacing: 0) {
			List(selection: Binding(get: { model.selected }, set: { model.choose($0) })) {
				scopeSection(nil, "Global")
				if model.profilePath != nil { scopeSection(model.profilePath, model.profileName ?? "This profile") }
				Section("Built-in") {
					ForEach(model.builtin, id: \.name) { section in
						row(section.name, detail: "Built into Devora", size: section.size)
							.accessibilityIdentifier("prompt-section-builtin-\(section.name)")
							.tag(PromptSectionsModel.Key.builtin(section.name))
					}
				}
			}
			.listStyle(.sidebar)
			// Inside Settings' card the sidebar's material would show the desktop through it, which no other card does.
			.scrollContentBackground(embedded ? .hidden : .automatic)
			.background(embedded ? AnyShapeStyle(.background.secondary) : AnyShapeStyle(.clear))
			.accessibilityIdentifier("prompt-sections-list")
			Divider()
			HStack(spacing: 8) {
				addMenu(model.profilePath ?? nil, label: Image(systemName: "plus"))
				Button { model.removeSelected() } label: { Image(systemName: "minus") }
					.buttonStyle(.borderless).disabled(model.selected == nil || model.selected?.builtin == true)
					.help("Remove the selected section")
					.accessibilityIdentifier("prompt-sections-remove")
				Spacer()
			}
			.padding(8)
		}
	}

	/// An inventory's group, which isn't shown while it has no entries: the Add menu is how one is started.
	@ViewBuilder
	private func scopeSection(_ profilePath: String?, _ title: String) -> some View {
		if let entries = model.entries(profilePath), !entries.isEmpty {
			Section(title) {
				ForEach(entries, id: \.name) { entry in
					row(entry).tag(PromptSectionsModel.Key(profilePath: profilePath, name: entry.name))
				}
			}
		}
	}

	private func row(_ entry: PromptSection) -> some View {
		row(
			entry.name,
			detail: entry.problem != nil ? "Can't be read" : (entry.linkedFile == nil ? "Stored in Devora" : "File"),
			size: entry.size, problem: entry.problem != nil
		)
		.accessibilityIdentifier("prompt-section-\(entry.name)")
	}

	/// A section's row; a built-in one says where it comes from, and can only be read.
	private func row(_ name: String, detail: String, size: UInt64?, problem: Bool = false) -> some View {
		HStack {
			VStack(alignment: .leading, spacing: 1) {
				Text(name)
				Text(detail).font(.caption).foregroundStyle(problem ? .red : .secondary)
			}
			Spacer()
			SectionSizeLabel(size: size, budget: model.budget)
		}
		.accessibilityElement(children: .combine)
	}

	private func addMenu(_ scope: String?, label: some View) -> some View {
		Menu {
			Section("Global") {
				Button("Write a Section…") { model.add(.write, in: nil) }
				Button("Link a File…") { model.add(.link, in: nil) }
			}
			if let profilePath = model.profilePath {
				Section(model.profileName ?? "This profile") {
					Button("Write a Section…") { model.add(.write, in: profilePath) }
					Button("Link a File…") { model.add(.link, in: profilePath) }
				}
			}
		} label: { label }
			.menuStyle(.borderlessButton).fixedSize()
			.accessibilityIdentifier("prompt-sections-add")
	}

	@ViewBuilder private var detail: some View {
		if let draft = model.draft, draft.readOnly {
			// A built-in section: its text as it is, with nothing to change.
			ScrollView {
				VStack(alignment: .leading, spacing: 10) {
					Text("Built into Devora. Read-only: it can't be changed, linked or removed here.")
						.font(.caption).foregroundStyle(.secondary)
					Text(draft.content)
						.font(.body.monospaced())
						.textSelection(.enabled)
						.frame(maxWidth: .infinity, alignment: .topLeading)
						.padding(8)
						.background(.background.secondary, in: .rect(cornerRadius: 6))
						.accessibilityIdentifier("prompt-section-builtin-content")
				}
				.padding(20)
			}
		} else if let draft = Binding($model.draft) {
			VStack(spacing: 0) {
				ScrollView {
					PromptSectionEditor(model: model, draft: draft).padding(20)
				}
				Divider()
				// Under the editor, not in it, so it's in view however long the content is.
				HStack {
					Spacer()
					Button(draft.wrappedValue.original == nil ? "Add" : "Save") { model.save() }
						.buttonStyle(.borderedProminent)
						.disabled(!model.isDirty || model.nameRefusal != nil)
						.accessibilityIdentifier("prompt-section-save")
				}
				.padding(.horizontal, 20).padding(.vertical, 12)
			}
		} else {
			Text(model.global == nil ? "Loading…" : "Select a section, or add one with +.")
				.foregroundStyle(.secondary)
				.frame(maxWidth: .infinity, maxHeight: .infinity)
		}
	}
}

/// One entry's name and content: written here for one Devora stores, shown read-only for a linked file.
private struct PromptSectionEditor: View {
	let model: PromptSectionsModel
	@Binding var draft: PromptSectionsModel.Draft

	var body: some View {
		VStack(alignment: .leading, spacing: 10) {
			Text(draft.profilePath == nil ? "Global" : "This profile").font(.caption).foregroundStyle(.secondary)
			caption("Name")
			TextField("e.g. How I review code", text: $draft.name)
				.textFieldStyle(.roundedBorder)
				.accessibilityIdentifier("prompt-section-name")
			if let refusal = model.nameRefusal, !draft.name.isEmpty {
				Text(refusal).font(.caption).foregroundStyle(.red)
			}
			caption("Content")
			if let file = draft.linkedFile {
				HStack {
					Text(file).font(.callout.monospaced()).lineLimit(1).truncationMode(.middle).textSelection(.enabled)
					Spacer()
					Button("Choose…") { model.chooseFile() }
					Button("Open") { model.openFile() }
				}
				Text("A file you keep: Devora reads it, and never writes to it.")
					.font(.caption).foregroundStyle(.secondary)
				if let problem = draft.fileProblem {
					Text(problem).font(.callout).foregroundStyle(.red).accessibilityIdentifier("prompt-section-file-problem")
				}
				Text(draft.content)
					.font(.body.monospaced())
					.textSelection(.enabled)
					.frame(maxWidth: .infinity, alignment: .topLeading)
					.padding(8)
					.background(.background.secondary, in: .rect(cornerRadius: 6))
					.accessibilityIdentifier("prompt-section-file-content")
			} else {
				Text("Written as it goes into the instructions, its own `##` heading included.")
					.font(.caption).foregroundStyle(.secondary)
				TextEditor(text: $draft.content)
					.font(.body.monospaced())
					.frame(minHeight: 320)
					.padding(4)
					.background(.background, in: .rect(cornerRadius: 6))
					.overlay(RoundedRectangle(cornerRadius: 6).stroke(.separator))
					.accessibilityIdentifier("prompt-section-content")
			}
			HStack {
				SectionSizeLabel(size: UInt64(draft.content.utf8.count), budget: model.budget)
				Text("of the \(SectionSize.text(model.budget)) budget").font(.callout).foregroundStyle(.secondary)
				Spacer()
				if let original = draft.original, let entry = model.entry(.init(profilePath: draft.profilePath, name: original)) {
					Text(entry.usedBy.isEmpty ? "Used by no agent" : "Used by \(entry.usedBy.joined(separator: ", "))")
						.font(.callout).foregroundStyle(.secondary)
						.accessibilityIdentifier("prompt-section-used-by")
				}
			}
			if let original = draft.original, let entry = model.entry(.init(profilePath: draft.profilePath, name: original)),
				!entry.inTemplates.isEmpty
			{
				Text("Listed by the templates \(entry.inTemplates.joined(separator: ", "))")
					.font(.callout).foregroundStyle(.secondary)
					.accessibilityIdentifier("prompt-section-in-templates")
			}
			if let problem = draft.original.flatMap({ model.entry(.init(profilePath: draft.profilePath, name: $0))?.problem }) {
				Text("\(problem) The agents that use it keep its last text.").font(.caption).foregroundStyle(.red)
			}
			Text("A change reaches the agents that use it: they're told of it at once, and start their next session on it.")
				.font(.caption).foregroundStyle(.secondary)
			if let refusal = model.refusal {
				Text(refusal).font(.callout).foregroundStyle(.red).accessibilityIdentifier("prompt-section-refusal")
			}
			if !model.unreached.isEmpty {
				Text("These agents couldn't follow the rename, so they show it missing: \(model.unreached.joined(separator: ", ")).")
					.font(.callout).foregroundStyle(.orange)
			}
		}
	}

	private func caption(_ text: String) -> some View {
		Text(text).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
	}
}
