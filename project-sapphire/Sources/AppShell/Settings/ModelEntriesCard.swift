import CoreBindings
import Store
import SwiftUI

/// The Custom models card of a scope: the described models as a table, with the sheet that adds or edits one.
struct ModelEntriesCard: View {
	@Bindable var model: ModelEntriesModel

	var body: some View {
		SettingsCard(title: "Custom models") {
			Text("Models Claude Code offers under IDs Devora doesn't know: the name to show, where to list it, and the names its replies carry.")
				.font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
			switch model.listing {
			case .loading:
				Text("Loading…").foregroundStyle(.secondary)
			case .unreadable(let message):
				VStack(alignment: .leading, spacing: 4) {
					Text("These models can't be read, so none is used. Fix the file, then open Settings again.")
					Text(message).font(.callout.monospaced()).foregroundStyle(.red).textSelection(.enabled)
						.fixedSize(horizontal: false, vertical: true)
				}
				.accessibilityElement(children: .combine)
				.accessibilityIdentifier("model-entries-unreadable")
			case .entries(let entries):
				table(entries)
				HStack(spacing: 8) {
					SettingsTableButtons(
						id: "model-entry", canEdit: model.selected != nil, canRemove: model.canRemove, add: model.add, edit: model.editSelected,
						remove: model.removeSelected)
					Spacer()
					if model.profilePath != nil {
						Text("Editing an entry from User Defaults here replaces it for this profile.")
							.font(.caption).foregroundStyle(.secondary)
					}
				}
			}
		}
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier("model-entries-card")
		.sheet(item: Binding(get: { model.editor }, set: { if $0 == nil { model.cancel() } })) { _ in
			ModelEntrySheet(model: model)
		}
	}

	private func table(_ entries: [ModelEntry]) -> some View {
		SettingsTable(empty: entries.isEmpty ? "No models described" : nil) {
			row("Name", "Model ID", "Family", "Version", "From", header: true)
		} rows: {
			ForEach(entries, id: \.entry.id) { listed in
				let entry = listed.entry
				row(entry.name, entry.id, entry.family, entry.version, model.sourceLabel(listed.source), header: false)
					.foregroundStyle(listed.source == .userDefaults && model.profilePath != nil ? .secondary : .primary)
					.settingsTableRow(
						isSelected: model.selectedID == entry.id, select: { model.selectedID = entry.id }, open: { model.edit(entry.id) })
					.accessibilityIdentifier("model-entry-row-\(entry.id)")
				if entry.id != entries.last?.entry.id { Divider() }
			}
		}
	}

	private func row(_ name: String, _ id: String, _ family: String, _ version: String, _ from: String, header: Bool) -> some View {
		HStack(spacing: 12) {
			Text(name).lineLimit(1).frame(width: 130, alignment: .leading)
			// The ID is what must be exact: it gets the room the other columns can spare, wraps before it's cut, and
			// shows whole on hover.
			Text(id).font(header ? .caption : .callout.monospaced()).lineLimit(2).truncationMode(.middle)
				.fixedSize(horizontal: false, vertical: true)
				.frame(maxWidth: .infinity, alignment: .leading)
				.help(header ? "" : id)
			Text(family).lineLimit(1).frame(width: 54, alignment: .leading)
			Text(version).lineLimit(1).frame(width: 46, alignment: .leading)
			Text(from).font(.caption).foregroundStyle(.secondary).frame(width: 104, alignment: .leading)
		}
		.font(header ? .caption : .body)
		.foregroundStyle(header ? .secondary : .primary)
		.padding(.horizontal, 10).padding(.vertical, 7)
	}
}

/// The sheet that adds or edits one described model: its five fields, each with its hint and its refusal under it.
struct ModelEntrySheet: View {
	@Bindable var model: ModelEntriesModel
	@FocusState private var focus: String?

	private static let labelWidth: CGFloat = 90

	var body: some View {
		SettingsEntrySheet(
			id: "model-entry", title: model.editor?.title ?? "", width: 520, failure: model.editor?.failure, note: model.savesTo,
			canSave: model.canSave, cancel: model.cancel, save: model.save
		) {
			SheetRow(label: "Model ID", labelWidth: Self.labelWidth) {
				field(.id, monospaced: true)
					.modelSuggestions(model.suggestedIDs, showsModelIDs: true)
				under(.id, hint: "As Claude Code lists it, a suffix such as [1m] included.")
			}
			SheetRow(label: "Name", labelWidth: Self.labelWidth) {
				field(.name)
				under(.name, hint: nil)
			}
			SheetRow(label: "Family", labelWidth: Self.labelWidth) {
				HStack(alignment: .firstTextBaseline, spacing: 10) {
					VStack(alignment: .leading, spacing: 3) {
						field(.family).frame(width: 140)
					}
					Text("Version").foregroundStyle(.secondary)
					field(.version).frame(width: 80)
				}
				under(.family, hint: nil)
				under(.version, hint: nil)
				Text("One of Claude's tiers (opus, sonnet, …) lists it with that tier; any other family lists it before Claude's models.")
					.font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
			}
			SheetRow(label: "Answers as", labelWidth: Self.labelWidth) {
				ForEach(Array((model.editor?.draft.answersAs ?? []).enumerated()), id: \.offset) { index, name in
					HStack(spacing: 6) {
						TextField("", text: Binding(get: { name }, set: { model.typeAnswersAs($0, at: index) }))
							.textFieldStyle(.roundedBorder).font(.body.monospaced()).frame(maxWidth: 300)
							.focused($focus, equals: "answers-\(index)")
							.onSubmit { model.save() }
							.accessibilityIdentifier("model-entry-answers-\(index)")
						Button { model.removeAnswersAs(at: index) } label: { Image(systemName: "minus.circle") }
							.buttonStyle(.borderless)
							.accessibilityLabel("Remove this name")
							.accessibilityIdentifier("model-entry-answers-remove-\(index)")
					}
				}
				Button {
					model.addAnswersAs()
					let added = (model.editor?.draft.answersAs.count ?? 1) - 1
					Task { @MainActor in focus = "answers-\(added)" }
				} label: {
					Label("Add a name", systemImage: "plus")
				}
				.accessibilityIdentifier("model-entry-answers-add")
				Text("Optional. The model names its replies carry; the Model widget's tooltip shows the one a reply carried.")
					.font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
			}
		}
		.onAppear { Task { @MainActor in focus = model.text(.id).isEmpty ? "id" : "name" } }
	}

	private func field(_ field: ModelEntryField, monospaced: Bool = false) -> some View {
		let key = Self.key(field)
		return TextField("", text: Binding(get: { model.text(field) }, set: { model.type($0, into: field) }))
			.textFieldStyle(.roundedBorder)
			.font(monospaced ? .body.monospaced() : .body)
			.frame(maxWidth: 340)
			.outlined(refused: model.refusal(field) != nil)
			.focused($focus, equals: key)
			.onSubmit { model.save() }
			.accessibilityIdentifier("model-entry-\(key)")
	}

	/// A field's refusal, in red, then its hint, directly under it.
	@ViewBuilder
	private func under(_ field: ModelEntryField, hint: String?) -> some View {
		if let refusal = model.refusal(field) {
			Text(refusal).font(.caption).foregroundStyle(.red)
				.accessibilityIdentifier("model-entry-problem-\(Self.key(field))")
		}
		if let hint { Text(hint).font(.caption).foregroundStyle(.secondary) }
	}

	private static func key(_ field: ModelEntryField) -> String {
		switch field {
		case .id: "id"
		case .name: "name"
		case .family: "family"
		case .version: "version"
		}
	}
}
