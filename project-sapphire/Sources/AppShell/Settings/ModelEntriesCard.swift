import CoreBindings
import Store
import SwiftUI

/// The Models card of a scope: the described models as a table, with the sheet that adds or edits one.
struct ModelEntriesCard: View {
	@Bindable var model: ModelEntriesModel

	var body: some View {
		SettingsCard(title: "Models") {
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
					Button { model.add() } label: { Label("Add", systemImage: "plus") }
						.accessibilityIdentifier("model-entry-add")
					Button("Edit…") { model.editSelected() }.disabled(model.selected == nil)
						.accessibilityIdentifier("model-entry-edit")
					Button("Remove") { model.removeSelected() }.disabled(!model.canRemove)
						.accessibilityIdentifier("model-entry-remove")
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
		VStack(spacing: 0) {
			row("Name", "Model ID", "Family", "Version", "From", header: true)
			Divider()
			if entries.isEmpty {
				Text("No models described").foregroundStyle(.secondary).padding(.vertical, 10)
			}
			ForEach(entries, id: \.entry.id) { listed in
				let entry = listed.entry
				row(entry.name, entry.id, entry.family, entry.version, model.sourceLabel(listed.source), header: false)
					.foregroundStyle(listed.source == .userDefaults && model.profilePath != nil ? .secondary : .primary)
					.background(model.selectedID == entry.id ? Color.accentColor.opacity(0.22) : .clear)
					.contentShape(.rect)
					.onTapGesture(count: 2) { model.edit(entry.id) }
					.onTapGesture { model.selectedID = entry.id }
					.accessibilityElement(children: .combine)
					.accessibilityAddTraits(model.selectedID == entry.id ? [.isButton, .isSelected] : .isButton)
					.accessibilityIdentifier("model-entry-row-\(entry.id)")
				if entry.id != entries.last?.entry.id { Divider() }
			}
		}
		.background(.background, in: .rect(cornerRadius: 6))
		.clipShape(.rect(cornerRadius: 6))
		.overlay(RoundedRectangle(cornerRadius: 6).stroke(.separator))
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
		VStack(alignment: .leading, spacing: 14) {
			Text(model.editor?.title ?? "").font(.headline)
			VStack(alignment: .leading, spacing: 10) {
				labelled("Model ID") {
					field(.id, monospaced: true)
						.modelSuggestions(model.suggestedIDs, showsModelIDs: true)
					under(.id, hint: "As Claude Code lists it, a suffix such as [1m] included.")
				}
				labelled("Name") {
					field(.name)
					under(.name, hint: nil)
				}
				labelled("Family") {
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
				labelled("Answers as") {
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
			if let failure = model.editor?.failure {
				Text(failure).font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
					.accessibilityIdentifier("model-entry-failure")
			}
			HStack {
				Text(model.savesTo).font(.caption).foregroundStyle(.secondary)
				Spacer()
				Button("Cancel") { model.cancel() }.keyboardShortcut(.cancelAction)
					.accessibilityIdentifier("model-entry-cancel")
				Button("Save") { model.save() }.keyboardShortcut(.defaultAction).disabled(!model.canSave)
					.accessibilityIdentifier("model-entry-save")
			}
		}
		.padding(20)
		.frame(width: 520)
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier("model-entry-sheet")
		.onAppear { Task { @MainActor in focus = model.text(.id).isEmpty ? "id" : "name" } }
	}

	private func labelled(_ label: String, @ViewBuilder _ content: () -> some View) -> some View {
		HStack(alignment: .firstTextBaseline, spacing: 12) {
			Text(label).foregroundStyle(.secondary).frame(width: Self.labelWidth, alignment: .leading)
			VStack(alignment: .leading, spacing: 3) { content() }
		}
	}

	private func field(_ field: ModelEntryField, monospaced: Bool = false) -> some View {
		let key = Self.key(field)
		return TextField("", text: Binding(get: { model.text(field) }, set: { model.type($0, into: field) }))
			.textFieldStyle(.roundedBorder)
			.font(monospaced ? .body.monospaced() : .body)
			.frame(maxWidth: 340)
			.overlay(RoundedRectangle(cornerRadius: 6).stroke(model.refusal(field) == nil ? Color.clear : .red, lineWidth: 1.5))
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
