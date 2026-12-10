import CoreBindings
import Observation
import Store
import SwiftUI

/// An agent's intro and ordered prompt sections, as the New Agent dialog and the agent's instructions sheet pick them
/// (ADR-012): the intro is an entry of the inventories, text written for this agent alone, or none; the sections are
/// entries, in order. Entries are added on the Prompt Sections page (`manage`), and picked here.
@MainActor
@Observable
final class SectionPickerModel {
	enum Intro: Equatable {
		case none
		case entry(PromptSectionLink)
		case own(String)
	}

	let profilePath: String
	/// Which picker a dragged section came from, so a drop counts only in the picker it was dragged in.
	let id = UUID()
	var intro: Intro = .none {
		didSet { if intro != oldValue { changed() } }
	}
	private(set) var sections: [PromptSectionLink] = [] {
		didSet { if sections != oldValue { changed() } }
	}
	/// The inventories, nil until read.
	private(set) var global: [PromptSection]?
	private(set) var profile: [PromptSection]?
	let budget: UInt64

	@ObservationIgnored let store: Store
	/// Called on every change of the choice, for the preview to follow.
	@ObservationIgnored var changed: () -> Void = {}

	init(store: Store, profilePath: String) {
		self.store = store
		self.profilePath = profilePath
		budget = store.promptSectionLimits()?.budget ?? 8 * 1024
	}

	/// Reads both inventories again, after the page changed them.
	func reload() async {
		async let global = store.promptSections(profilePath: nil)
		async let profile = store.promptSections(profilePath: profilePath)
		let (readGlobal, readProfile) = await (global, profile)
		if let readGlobal { self.global = readGlobal }
		if let readProfile { self.profile = readProfile }
	}

	/// Sets the choice as stored, without announcing it as a change.
	func load(intro: Intro, sections: [PromptSectionLink]) {
		let changed = self.changed
		self.changed = {}
		self.intro = intro
		self.sections = sections
		self.changed = changed
	}

	func entry(_ link: PromptSectionLink) -> PromptSection? {
		let entries = link.scope == .global ? global : profile
		let key = store.promptSectionKey(link.name)
		return entries?.first { $0.key == key }
	}

	/// Whether `link` is among the sections, by the core's comparison of names (`PromptSection.key`).
	func isPicked(_ scope: PromptSectionScope, key: String) -> Bool {
		sections.contains { $0.scope == scope && store.promptSectionKey($0.name) == key }
	}

	func add(_ link: PromptSectionLink) {
		guard !isPicked(link.scope, key: store.promptSectionKey(link.name)) else { return }
		sections.append(link)
	}

	func remove(at index: Int) {
		sections.remove(at: index)
	}

	/// Moves the section at `index` one place up (-1) or down (1).
	func move(at index: Int, by offset: Int) {
		let target = index + offset
		guard sections.indices.contains(index), sections.indices.contains(target) else { return }
		sections.swapAt(index, target)
	}

	/// Moves the section at `from` to `to`, where the user dropped it: before the section there, or last past the end.
	func move(from: Int, to: Int) {
		guard sections.indices.contains(from), (0...sections.count).contains(to), to != from, to != from + 1 else { return }
		var moved = sections
		moved.insert(moved.remove(at: from), at: to > from ? to - 1 : to)
		sections = moved
	}

	/// What the intro and the sections add up to, as they read now.
	var pickedSize: UInt64 {
		let introSize: UInt64 = switch intro {
		case .none: 0
		case .entry(let link): entry(link)?.size ?? 0
		case .own(let text): UInt64(text.utf8.count)
		}
		return sections.reduce(introSize) { $0 + (entry($1)?.size ?? 0) }
	}

	/// The entries not picked yet, for the Add menu.
	func addable(_ scope: PromptSectionScope) -> [PromptSection] {
		(scope == .global ? global : profile)?.filter { !isPicked(scope, key: $0.key) } ?? []
	}

	/// The choice in the form the core stores.
	var introEntry: PromptSectionLink? {
		if case .entry(let link) = intro { return link }
		return nil
	}

	var ownIntro: String? {
		if case .own(let text) = intro { return text }
		return nil
	}
}

/// A size as the picker and the page show it, in KB with one decimal.
enum SectionSize {
	static func text(_ bytes: UInt64) -> String {
		String(format: "%.1f KB", Double(bytes) / 1024)
	}
}

/// A size, in orange with a warning sign over the budget (a warning, never a refusal).
struct SectionSizeLabel: View {
	let size: UInt64?
	let budget: UInt64

	var body: some View {
		let over = (size ?? 0) > budget
		HStack(spacing: 3) {
			if over { Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange) }
			Text(size.map(SectionSize.text) ?? "—").monospacedDigit().foregroundStyle(over ? .orange : .secondary)
		}
		.font(.callout)
		.help(over ? "Over the \(SectionSize.text(budget)) budget for one section" : "")
		.accessibilityElement(children: .combine)
		.accessibilityLabel(size.map { over ? "\(SectionSize.text($0)), over the budget" : SectionSize.text($0) } ?? "size unknown")
	}
}

struct SectionPickerView: View {
	@Bindable var model: SectionPickerModel
	/// The instructions as they would render, for their total size.
	let rendered: String?
	/// Opens the Prompt Sections page; nil where it can't open (over a sheet).
	let manage: (() -> Void)?
	/// Where a dragged section would land: before the section at this index, or last at `sections.count`.
	@State private var dropTarget: Int?

	/// A dragged section's payload: its index, under a prefix naming this picker, which no other drag carries.
	private var dragPrefix: String { "devora-prompt-section:\(model.id.uuidString):" }

	var body: some View {
		VStack(alignment: .leading, spacing: 10) {
			introRow
			HStack {
				label("Sections, in order")
				Spacer()
				if let manage {
					Button("Manage…", action: manage).buttonStyle(.borderless).font(.caption)
						.accessibilityIdentifier("section-picker-manage")
				}
			}
			sectionList
			if let rendered {
				let total = UInt64(rendered.utf8.count)
				HStack {
					Text("Instructions in all")
					Spacer()
					Text(SectionSize.text(total)).monospacedDigit()
				}
				.font(.callout.weight(.medium))
				.accessibilityElement(children: .combine)
				.accessibilityIdentifier("section-picker-total")
				Text("Devora's own part is \(SectionSize.text(total > model.pickedSize ? total - model.pickedSize : 0)) of that.")
					.font(.caption).foregroundStyle(.secondary)
			}
		}
		.task { await model.reload() }
	}

	@ViewBuilder private var introRow: some View {
		HStack {
			label("Intro")
			Spacer()
			Menu(introTitle) {
				Button("None") { model.intro = .none }
				entryButtons(.global, "Global") { model.intro = .entry($0) }
				entryButtons(.profile, "This profile") { model.intro = .entry($0) }
				Divider()
				Button("Write for this agent") {
					if model.ownIntro == nil { model.intro = .own("") }
				}
			}
			.fixedSize()
			.accessibilityIdentifier("section-picker-intro")
		}
		switch model.intro {
		case .none:
			Text("No intro.").font(.caption).foregroundStyle(.secondary)
		case .entry(let link):
			HStack {
				Text(scopeLabel(link, model.entry(link))).font(.caption).foregroundStyle(.secondary)
				Spacer()
				SectionSizeLabel(size: model.entry(link)?.size, budget: model.budget)
			}
			problem(link)
		case .own:
			Text(AgentFieldLabel.introHint)
				.font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
			TextField("intro", text: Binding(get: { model.ownIntro ?? "" }, set: { model.intro = .own($0) }), axis: .vertical)
				.textFieldStyle(.roundedBorder)
				.lineLimit(6...14)
				.accessibilityIdentifier("section-picker-own-intro")
			HStack {
				SectionSizeLabel(size: UInt64((model.ownIntro ?? "").utf8.count), budget: model.budget)
				Spacer()
			}
		}
	}

	private var introTitle: String {
		switch model.intro {
		case .none: "None"
		case .entry(let link): link.name
		case .own: "Written for this agent"
		}
	}

	private var sectionList: some View {
		VStack(spacing: 0) {
			ForEach(Array(model.sections.enumerated()), id: \.element) { index, link in
				sectionRow(index, link)
				Divider()
			}
			HStack {
				Menu {
					entryButtons(.global, "Global", picked: model.addable(.global)) { model.add($0) }
					entryButtons(.profile, "This profile", picked: model.addable(.profile)) { model.add($0) }
					if let manage {
						Divider()
						Button("Manage…", action: manage)
					}
				} label: {
					Label("Add Section", systemImage: "plus")
				}
				.menuStyle(.borderlessButton).fixedSize()
				.accessibilityIdentifier("section-picker-add")
				Spacer()
			}
			.padding(.horizontal, 8).padding(.vertical, 6)
			.overlay(alignment: .top) { dropLine(model.sections.count) }
			.dropDestination(for: String.self) { items, _ in drop(items, at: model.sections.count) } isTargeted: {
				target(model.sections.count, $0)
			}
		}
		.background(.background, in: .rect(cornerRadius: 6))
		.overlay(RoundedRectangle(cornerRadius: 6).stroke(.separator))
	}

	private func sectionRow(_ index: Int, _ link: PromptSectionLink) -> some View {
		let entry = model.entry(link)
		let last = model.sections.count - 1
		return VStack(alignment: .leading, spacing: 2) {
			HStack(spacing: 6) {
				Image(systemName: "line.3.horizontal").foregroundStyle(.tertiary).help("Drag to reorder")
					.accessibilityHidden(true)
				VStack(alignment: .leading, spacing: 0) {
					Text(link.name)
					Text(scopeLabel(link, entry)).font(.caption2).foregroundStyle(.secondary)
				}
				Spacer()
				SectionSizeLabel(size: entry?.size, budget: model.budget)
				Button { model.move(at: index, by: -1) } label: { Image(systemName: "chevron.up") }
					.buttonStyle(.borderless).disabled(index == 0).help("Move Up")
				Button { model.move(at: index, by: 1) } label: { Image(systemName: "chevron.down") }
					.buttonStyle(.borderless).disabled(index == last).help("Move Down")
				Button { model.remove(at: index) } label: { Image(systemName: "xmark.circle.fill").foregroundStyle(.tertiary) }
					.buttonStyle(.borderless).help("Remove from this agent")
			}
			problem(link)
		}
		.padding(.horizontal, 8).padding(.vertical, 5)
		.contentShape(.rect)
		.overlay(alignment: .top) { dropLine(index) }
		.draggable(dragPrefix + String(index)) {
			Text(link.name).padding(6).background(.background, in: .rect(cornerRadius: 4))
		}
		.dropDestination(for: String.self) { items, _ in drop(items, at: index) } isTargeted: { target(index, $0) }
		.contextMenu {
			Button("Move Up") { model.move(at: index, by: -1) }.disabled(index == 0)
			Button("Move Down") { model.move(at: index, by: 1) }.disabled(index == last)
			Button("Remove") { model.remove(at: index) }
		}
		.accessibilityElement(children: .combine)
		.accessibilityIdentifier("section-picker-row-\(index)")
		.accessibilityAction(named: "Move Up") { model.move(at: index, by: -1) }
		.accessibilityAction(named: "Move Down") { model.move(at: index, by: 1) }
		.accessibilityAction(named: "Remove") { model.remove(at: index) }
	}

	private func drop(_ items: [String], at target: Int) -> Bool {
		dropTarget = nil
		guard let payload = items.first, payload.hasPrefix(dragPrefix),
			let from = Int(payload.dropFirst(dragPrefix.count)) else { return false }
		model.move(from: from, to: target)
		return true
	}

	private func target(_ index: Int, _ targeted: Bool) {
		if targeted {
			dropTarget = index
		} else if dropTarget == index {
			dropTarget = nil
		}
	}

	@ViewBuilder private func dropLine(_ index: Int) -> some View {
		if dropTarget == index {
			Rectangle().fill(Color.accentColor).frame(height: 2)
		}
	}

	@ViewBuilder private func problem(_ link: PromptSectionLink) -> some View {
		if let entry = model.entry(link), let problem = entry.problem {
			Text(problem).font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
		} else if model.global != nil, model.profile != nil, model.entry(link) == nil {
			Text("There's no section named \"\(link.name)\": the agent keeps the text it last had.")
				.font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
		}
	}

	private func scopeLabel(_ link: PromptSectionLink, _ entry: PromptSection?) -> String {
		let scope = link.scope == .global ? "Global" : "This profile"
		guard let entry else { return scope }
		return scope + (entry.linkedFile == nil ? " · stored" : " · file")
	}

	@ViewBuilder private func entryButtons(
		_ scope: PromptSectionScope, _ title: String, picked: [PromptSection]? = nil,
		_ choose: @escaping (PromptSectionLink) -> Void
	) -> some View {
		let entries = picked ?? (scope == .global ? model.global : model.profile) ?? []
		if !entries.isEmpty {
			Section(title) {
				ForEach(entries, id: \.name) { entry in
					Button(entry.name) { choose(PromptSectionLink(scope: scope, name: entry.name)) }
				}
			}
		}
	}

	private func label(_ text: String) -> some View {
		Text(text).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
	}
}
