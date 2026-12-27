import AppKit
import CoreBindings
import Observation
import Store
import SwiftUI

/// Settings' Prompt Templates (Template v2): the global templates and the profile's, in one list with the built-in
/// ones, and the selected template's editor beside it. A template is a list of prompt sections; one that extends another
/// is that template's sections, which it shows greyed, followed by its own.
@MainActor
@Observable
final class PromptTemplatesModel {
	/// A template, by its scope and name.
	struct Key: Hashable {
		let scope: PromptTemplateScope
		let name: String
		var ref: PromptTemplateRef { PromptTemplateRef(scope: scope, name: name) }
	}

	/// What the editor holds: a template being made, or an existing one being edited.
	struct Draft: Equatable {
		var scope: PromptTemplateScope
		/// The template's name as stored; nil for a new one.
		var original: String?
		var name: String
		var base: PromptTemplateRef?
		var sections: [PromptTemplateRef]
		var saved: Saved?
		/// A built-in template, or one that can't be read, shown as it is.
		var readOnly = false
		/// Why the template can't be read; saving over it would lose what it had.
		var problem: String?

		struct Saved: Equatable {
			var name: String
			var base: PromptTemplateRef?
			var sections: [PromptTemplateRef]
		}
	}

	/// How a new template starts.
	enum Adding: Equatable {
		case empty
		/// The selected template's sections, as a list of its own.
		case copy(PromptTemplateRef)
		/// Extending the selected template, with no sections of its own yet.
		case extend(PromptTemplateRef)
	}

	let profilePath: String?
	let profileName: String?
	private(set) var global: [PromptTemplate]?
	private(set) var profile: [PromptTemplate]?
	private(set) var builtin: [String] = []
	/// The sections a template can list, by scope, for the Add Section menu.
	private(set) var sections: [PromptTemplateScope: [String]] = [:]
	private(set) var selected: Key?
	var draft: Draft?
	/// The sections the draft's base brings, through its bases, shown greyed before its own.
	private(set) var baseSections: [PromptTemplateRef] = []
	private(set) var refusal: String?
	/// The agents a rename couldn't reach, which show the template missing.
	private(set) var unreached: [String] = []

	@ObservationIgnored let store: Store
	@ObservationIgnored var confirm: (Confirmation, @escaping () -> Void) -> Void = { _, _ in }
	/// Called after a template is saved, renamed or removed, so the sections card shows which templates list each.
	@ObservationIgnored var changed: () -> Void = {}

	init(store: Store, profilePath: String?, profileName: String?) {
		self.store = store
		self.profilePath = profilePath
		self.profileName = profileName
	}

	var isDirty: Bool {
		guard let draft, !draft.readOnly else { return false }
		return draft.saved != Draft.Saved(name: draft.name, base: draft.base, sections: draft.sections)
	}

	func reload() async {
		if let global = await store.promptTemplates(profilePath: nil) { self.global = global }
		if let profilePath, let profile = await store.promptTemplates(profilePath: profilePath) { self.profile = profile }
		builtin = store.builtinPromptTemplates() ?? []
		var sections: [PromptTemplateScope: [String]] = [.builtIn: (store.builtinPromptSections() ?? []).map(\.name)]
		sections[.global] = (await store.promptSections(profilePath: nil) ?? []).map(\.name)
		if let profilePath { sections[.profile] = (await store.promptSections(profilePath: profilePath) ?? []).map(\.name) }
		self.sections = sections
	}

	/// After the sections card wrote, renamed or removed a section: the Add Section menu lists the sections as they are now,
	/// and a section's rename (which the core made in every template) is made in the draft too, saved or not.
	func sectionsChanged(renamed: (scope: PromptTemplateScope, from: String, to: String)? = nil) async {
		await reload()
		if let renamed {
			let rename = { (refs: [PromptTemplateRef]) in
				refs.map {
					$0.scope == renamed.scope && $0.name.lowercased() == renamed.from.lowercased()
						? PromptTemplateRef(scope: $0.scope, name: renamed.to) : $0
				}
			}
			if var renaming = draft {
				renaming.sections = rename(renaming.sections)
				if let saved = renaming.saved { renaming.saved?.sections = rename(saved.sections) }
				draft = renaming
			}
		}
		await loadBase()
	}

	var nameRefusal: String? {
		guard let draft, !draft.readOnly, !draft.name.isEmpty else { return nil }
		return store.checkPromptTemplateName(draft.name)
	}

	func templates(_ scope: PromptTemplateScope) -> [PromptTemplate]? {
		switch scope {
		case .global: global
		case .profile: profile
		case .builtIn: nil
		}
	}

	func template(_ key: Key) -> PromptTemplate? {
		templates(key.scope)?.first { $0.name == key.name }
	}

	/// Every template a draft of `scope` may extend, other than itself: a global one can't extend a profile's.
	func bases(for draft: Draft) -> [PromptTemplateRef] {
		var refs = builtin.map { PromptTemplateRef(scope: .builtIn, name: $0) }
		refs += (global ?? []).map { PromptTemplateRef(scope: .global, name: $0.name) }
		if draft.scope == .profile { refs += (profile ?? []).map { PromptTemplateRef(scope: .profile, name: $0.name) } }
		return refs.filter { !($0.scope == draft.scope && $0.name == draft.original) }
	}

	/// The sections a draft of `scope` may add, by scope, less what it already has.
	func addable(for draft: Draft) -> [(PromptTemplateScope, [String])] {
		let scopes: [PromptTemplateScope] = draft.scope == .profile ? [.profile, .global, .builtIn] : [.global, .builtIn]
		let had = Set((baseSections + draft.sections).map { "\($0.scope)/\($0.name.lowercased())" })
		return scopes.compactMap { scope in
			let names = (sections[scope] ?? []).filter { !had.contains("\(scope)/\($0.lowercased())") }
			return names.isEmpty ? nil : (scope, names)
		}
	}

	/// Selects a template, asking first when the editor has changes it would lose.
	func choose(_ key: Key?) {
		guard key != selected else { return }
		discardingChanges { [weak self] in
			guard let self else { return }
			if let key { Task { await self.select(key) } } else { selected = nil; draft = nil }
		}
	}

	func select(_ key: Key) async {
		selected = key
		refusal = nil
		let problem = template(key)?.problem
		let content = problem == nil ? await store.promptTemplateContent(profilePath: profilePath, template: key.ref) : nil
		let base = content?.base
		let own = content?.sections ?? []
		draft = Draft(
			scope: key.scope, original: key.name, name: key.name, base: base, sections: own,
			saved: .init(name: key.name, base: base, sections: own), readOnly: key.scope == .builtIn || problem != nil,
			problem: problem)
		await loadBase()
	}

	/// Starts a new template in `scope`, as `adding` says.
	func add(_ adding: Adding, in scope: PromptTemplateScope) {
		discardingChanges { [weak self] in
			guard let self else { return }
			Task {
				var draft = Draft(scope: scope, original: nil, name: "", base: nil, sections: [], saved: nil)
				switch adding {
				case .empty: break
				case .copy(let template):
					draft.name = "Copy of \(template.name)"
					draft.sections = await self.store.promptTemplateContent(profilePath: self.profilePath, template: template)?.resolved ?? []
				case .extend(let template):
					draft.name = "\(template.name) + "
					draft.base = template
				}
				self.selected = nil
				self.refusal = nil
				self.draft = draft
				await self.loadBase()
			}
		}
	}

	func setBase(_ base: PromptTemplateRef?) {
		draft?.base = base
		Task { await loadBase() }
	}

	func addSection(_ section: PromptTemplateRef) { draft?.sections.append(section) }

	func removeSection(at index: Int) { draft?.sections.remove(at: index) }

	func moveSection(at index: Int, by offset: Int) {
		guard var sections = draft?.sections, sections.indices.contains(index + offset) else { return }
		sections.swapAt(index, index + offset)
		draft?.sections = sections
	}

	private func loadBase() async {
		guard let base = draft?.base else { baseSections = []; return }
		let sections = await store.promptTemplateContent(profilePath: profilePath, template: base)?.resolved ?? []
		if draft?.base == base { baseSections = sections }
	}

	func save() {
		guard let draft, isDirty, nameRefusal == nil else { return }
		Task {
			refusal = nil
			unreached = []
			let path = draft.scope == .profile ? profilePath : nil
			if let original = draft.original, original != draft.name {
				switch await store.renamePromptTemplate(profilePath: path, from: original, to: draft.name) {
				case .failure(let refusal): self.refusal = refusal.message; return
				case .success(let unreached): self.unreached = unreached
				}
			}
			if let refusal = await store.savePromptTemplate(
				profilePath: path, name: draft.name, base: draft.base, sections: draft.sections)
			{
				self.refusal = refusal
				if draft.original != draft.name {
					// The rename was made: the draft goes on under its new name, its other changes still to save.
					self.draft?.original = draft.name
					self.draft?.saved?.name = draft.name
					changed()
					await reload()
					selected = Key(scope: draft.scope, name: draft.name)
				}
				return
			}
			changed()
			await reload()
			await select(Key(scope: draft.scope, name: draft.name))
		}
	}

	func removeSelected() {
		guard let selected, selected.scope != .builtIn else { return }
		confirm(Confirmation(title: "Remove \"\(selected.name)\"?", intro: "The template is deleted.", confirmLabel: "Remove")) {
			[weak self] in
			guard let self else { return }
			Task {
				let path = selected.scope == .profile ? self.profilePath : nil
				if let refusal = await self.store.removePromptTemplate(profilePath: path, name: selected.name) {
					self.refusal = refusal
					return
				}
				self.selected = nil
				self.draft = nil
				self.changed()
				await self.reload()
			}
		}
	}

	func discardingChanges(_ then: @escaping () -> Void) {
		guard isDirty else { return then() }
		confirm(Confirmation(title: "Discard the changes to this template?", intro: "They aren't saved.", confirmLabel: "Discard")) {
			[weak self] in
			self?.discardDraft()
			then()
		}
	}

	/// Back to the template as it is stored, or, for a new one, to none.
	private func discardDraft() {
		refusal = nil
		if let saved = draft?.saved {
			draft?.name = saved.name
			draft?.base = saved.base
			draft?.sections = saved.sections
		} else {
			draft = nil
			selected = nil
		}
		Task { await loadBase() }
	}
}

/// Makes each of the Agent system prompt page's two cards show what the other writes: the sections a template can add, and the
/// templates that list a section. `agent` holds the default template, whose name a template's rename changes too.
@MainActor func linkPromptCards(sections: PromptSectionsModel, templates: PromptTemplatesModel, agent: AgentSettingsModel? = nil) {
	sections.changed = { [weak templates] renamed in
		Task {
			await templates?.sectionsChanged(
				renamed: renamed.map { (scope: $0.profilePath == nil ? .global : .profile, from: $0.from, to: $0.to) })
		}
	}
	templates.changed = { [weak sections, weak agent] in
		Task { await sections?.reload() }
		Task { await agent?.reload() }
	}
}

/// How a template names its scope in the editor.
func templateScopeName(_ scope: PromptTemplateScope, profile: String?) -> String {
	switch scope {
	case .builtIn: "Built-in"
	case .global: "Global"
	case .profile: profile ?? "This profile"
	}
}

struct PromptTemplatesView: View {
	@Bindable var model: PromptTemplatesModel
	/// The scope's agent settings, which hold its default template; the list marks it, and sets it.
	let agent: AgentSettingsModel?

	var body: some View {
		HStack(spacing: 0) {
			sidebar.frame(width: 300)
			Divider()
			detail.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
		}
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier("prompt-templates")
	}

	private var sidebar: some View {
		VStack(spacing: 0) {
			List(selection: Binding(get: { model.selected }, set: { model.choose($0) })) {
				group(.global)
				if model.profilePath != nil { group(.profile) }
				Section("Built-in") {
					ForEach(model.builtin, id: \.self) { name in
						row(PromptTemplateRef(scope: .builtIn, name: name), detail: "Built into Devora")
							.accessibilityIdentifier("prompt-template-builtin-\(name)")
							.tag(PromptTemplatesModel.Key(scope: .builtIn, name: name))
					}
				}
			}
			.listStyle(.sidebar)
			.scrollContentBackground(.hidden)
			.background(.background.secondary)
			.accessibilityIdentifier("prompt-templates-list")
			Divider()
			HStack(spacing: 8) {
				addMenu
				Button { model.removeSelected() } label: { Image(systemName: "minus") }
					.buttonStyle(.borderless).disabled(model.selected == nil || model.selected?.scope == .builtIn)
					.help("Remove the selected template")
					.accessibilityIdentifier("prompt-templates-remove")
				Spacer()
				defaultButtons.controlSize(.small)
			}
			.padding(8)
		}
	}

	@ViewBuilder
	private func group(_ scope: PromptTemplateScope) -> some View {
		if let templates = model.templates(scope), !templates.isEmpty {
			Section(templateScopeName(scope, profile: model.profileName)) {
				ForEach(templates, id: \.name) { template in
					row(PromptTemplateRef(scope: scope, name: template.name), detail: usage(template), problem: template.problem != nil)
						.accessibilityIdentifier("prompt-template-\(template.name)")
						.tag(PromptTemplatesModel.Key(scope: scope, name: template.name))
				}
			}
		}
	}

	private func usage(_ template: PromptTemplate) -> String {
		if template.problem != nil { return "Can't be read" }
		let count = template.usedBy.count
		return count == 0 ? "Used by no agent" : count == 1 ? "Used by \(template.usedBy[0])" : "Used by \(count) agents"
	}

	private func row(_ template: PromptTemplateRef, detail: String, problem: Bool = false) -> some View {
		HStack {
			VStack(alignment: .leading, spacing: 1) {
				Text(template.name)
				Text(detail).font(.caption).foregroundStyle(problem ? .red : .secondary)
			}
			Spacer()
			if agent?.isDefault(template) == true {
				Text("Default")
					.font(.caption.weight(.medium))
					.padding(.horizontal, 6).padding(.vertical, 2)
					.background(.quaternary, in: .capsule)
			}
		}
		.accessibilityElement(children: .combine)
	}

	@ViewBuilder private var defaultButtons: some View {
		if let agent, agent.settings != nil {
			let selected = model.selected?.ref
			if model.profilePath != nil, agent.setsDefaultTemplate {
				Button("Reset") { agent.resetDefaultTemplate() }
					.help("Drop this profile's own default, and follow User Defaults")
					.accessibilityIdentifier("prompt-templates-reset-default")
			}
			Button("Make default") { if let selected { agent.setDefaultTemplate(selected) } }
				.disabled(selected.map { agent.isDefault($0) } ?? true)
				.help("New agents start with the default template, unless you pick another")
				.accessibilityIdentifier("prompt-templates-make-default")
		}
	}

	private var addMenu: some View {
		Menu {
			ForEach(scopes, id: \.self) { scope in
				Section(templateScopeName(scope, profile: model.profileName)) {
					Button("New Template") { model.add(.empty, in: scope) }
					if let selected = model.selected {
						Button("Copy \u{201C}\(selected.name)\u{201D}") { model.add(.copy(selected.ref), in: scope) }
						if scope != .global || selected.scope != .profile {
							Button("Extend \u{201C}\(selected.name)\u{201D}") { model.add(.extend(selected.ref), in: scope) }
						}
					}
				}
			}
		} label: { Image(systemName: "plus") }
			.menuStyle(.borderlessButton).fixedSize()
			.accessibilityIdentifier("prompt-templates-add")
	}

	private var scopes: [PromptTemplateScope] { model.profilePath == nil ? [.global] : [.profile, .global] }

	@ViewBuilder private var detail: some View {
		if let draft = Binding($model.draft) {
			VStack(spacing: 0) {
				ScrollView {
					PromptTemplateEditor(model: model, draft: draft).padding(20)
						.frame(maxWidth: .infinity, alignment: .topLeading)
				}
				if !draft.wrappedValue.readOnly {
					Divider()
					HStack {
						if let refusal = model.refusal {
							Text(refusal).font(.callout).foregroundStyle(.red).accessibilityIdentifier("prompt-template-refusal")
						}
						Spacer()
						Button(draft.wrappedValue.original == nil ? "Add" : "Save") { model.save() }
							.buttonStyle(.borderedProminent)
							.disabled(
							!model.isDirty || model.nameRefusal != nil
								|| draft.wrappedValue.name.trimmingCharacters(in: .whitespaces).isEmpty)
							.accessibilityIdentifier("prompt-template-save")
					}
					.padding(.horizontal, 20).padding(.vertical, 12)
				}
			}
		} else {
			Text(model.global == nil ? "Loading…" : "Select a template, or add one with +.")
				.foregroundStyle(.secondary)
				.frame(maxWidth: .infinity, maxHeight: .infinity)
		}
	}
}

/// A template's name, what it extends, and its sections: the base's greyed, then its own, which can be added, moved and
/// removed.
private struct PromptTemplateEditor: View {
	let model: PromptTemplatesModel
	@Binding var draft: PromptTemplatesModel.Draft

	var body: some View {
		VStack(alignment: .leading, spacing: 10) {
			Text(templateScopeName(draft.scope, profile: model.profileName)).font(.caption).foregroundStyle(.secondary)
			caption("Name")
			if draft.readOnly {
				Text(draft.name)
				if let problem = draft.problem {
					Text("\(problem) Fix its file, or remove the template.")
						.font(.callout).foregroundStyle(.red).accessibilityIdentifier("prompt-template-problem")
				} else {
					Text("Built into Devora. Read-only: copy or extend it with + to make your own.")
						.font(.caption).foregroundStyle(.secondary)
				}
			} else {
				TextField("e.g. Reviewer", text: $draft.name)
					.textFieldStyle(.roundedBorder)
					.accessibilityIdentifier("prompt-template-name")
				if let refusal = model.nameRefusal {
					Text(refusal).font(.caption).foregroundStyle(.red)
				}
			}
			if !draft.readOnly || draft.base != nil {
				caption("Extends")
				if draft.readOnly {
					Text(draft.base.map(\.name) ?? "Nothing")
				} else {
					Picker("Extends", selection: Binding(get: { draft.base }, set: { model.setBase($0) })) {
						Text("Nothing: a list of its own").tag(PromptTemplateRef?.none)
						ForEach(model.bases(for: draft), id: \.self) { base in
							Text("\(base.name) (\(templateScopeName(base.scope, profile: model.profileName)))")
								.tag(PromptTemplateRef?.some(base))
						}
					}
					.labelsHidden()
					.fixedSize()
					.accessibilityIdentifier("prompt-template-base")
					Text(draft.base == nil
						? "A copy keeps its own list: a later change to another template doesn't reach it."
						: "It follows \(draft.base!.name): a change to that template's list reaches this one.")
						.font(.caption).foregroundStyle(.secondary)
				}
			}
			caption("Sections, in order")
			VStack(alignment: .leading, spacing: 0) {
				ForEach(Array(model.baseSections.enumerated()), id: \.offset) { _, section in
					sectionRow(section, inherited: true)
				}
				ForEach(Array(draft.sections.enumerated()), id: \.offset) { index, section in
					sectionRow(section, inherited: false, index: index)
				}
				if model.baseSections.isEmpty && draft.sections.isEmpty {
					Text("No sections yet.").foregroundStyle(.secondary).padding(8)
				}
			}
			.background(.background, in: .rect(cornerRadius: 6))
			.overlay(RoundedRectangle(cornerRadius: 6).stroke(.separator))
			.accessibilityIdentifier("prompt-template-sections")
			if !draft.readOnly { addSectionMenu }
			if let original = draft.original, let template = model.template(.init(scope: draft.scope, name: original)) {
				Text(template.usedBy.isEmpty ? "Used by no agent" : "Used by \(template.usedBy.joined(separator: ", "))")
					.font(.callout).foregroundStyle(.secondary)
					.accessibilityIdentifier("prompt-template-used-by")
				if !template.extendedBy.isEmpty {
					Text("Extended by \(template.extendedBy.joined(separator: ", "))").font(.callout).foregroundStyle(.secondary)
				}
			}
			Text("A change reaches the agents that use it, and those using a template that extends it.")
				.font(.caption).foregroundStyle(.secondary)
			if !model.unreached.isEmpty {
				Text("These agents couldn't follow the rename, so they show it missing: \(model.unreached.joined(separator: ", ")).")
					.font(.callout).foregroundStyle(.orange)
			}
		}
	}

	private func sectionRow(_ section: PromptTemplateRef, inherited: Bool, index: Int? = nil) -> some View {
		HStack(spacing: 8) {
			Text(section.name).foregroundStyle(inherited ? .secondary : .primary)
			Text(templateScopeName(section.scope, profile: model.profileName))
				.font(.caption).foregroundStyle(.tertiary)
			Spacer()
			if !inherited, let index, !draft.readOnly {
				Button { model.moveSection(at: index, by: -1) } label: { Image(systemName: "chevron.up") }
					.disabled(index == 0).help("Move up")
				Button { model.moveSection(at: index, by: 1) } label: { Image(systemName: "chevron.down") }
					.disabled(index == draft.sections.count - 1).help("Move down")
				Button { model.removeSection(at: index) } label: { Image(systemName: "xmark") }
					.help("Take it out of the template")
			}
		}
		.buttonStyle(.borderless)
		.padding(.horizontal, 10).padding(.vertical, 6)
		.accessibilityElement(children: .combine)
		.accessibilityIdentifier("prompt-template-section-\(section.name)")
	}

	private var addSectionMenu: some View {
		Menu("Add Section") {
			ForEach(model.addable(for: draft), id: \.0) { scope, names in
				Section(templateScopeName(scope, profile: model.profileName)) {
					ForEach(names, id: \.self) { name in
						Button(name) { model.addSection(PromptTemplateRef(scope: scope, name: name)) }
					}
				}
			}
		}
		.fixedSize()
		.accessibilityIdentifier("prompt-template-add-section")
	}

	private func caption(_ text: String) -> some View {
		Text(text).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
	}
}
