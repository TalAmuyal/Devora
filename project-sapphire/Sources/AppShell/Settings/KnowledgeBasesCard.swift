import AppKit
import CoreBindings
import SwiftUI

/// A profile's Knowledge Bases card: the bases as a table, with the sheet that adds or edits one.
struct KnowledgeBasesCard: View {
	@Bindable var model: KnowledgeBasesModel

	var body: some View {
		SettingsCard(title: "Knowledge Bases") {
			Text("A knowledge base is a repo or folder where your team keeps what every agent should know. New agents start with a worktree of each repo base, and their instructions list each base they have.")
				.font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
			if let bases = model.bases {
				table(bases)
				HStack(spacing: 8) {
					Button { model.add() } label: { Label("Add", systemImage: "plus") }
						.accessibilityIdentifier("knowledge-base-add")
					Button("Edit…") { model.editSelected() }.disabled(model.selected == nil)
						.accessibilityIdentifier("knowledge-base-edit")
					Button("Remove") { model.removeSelected() }.disabled(model.selected == nil)
						.accessibilityIdentifier("knowledge-base-remove")
				}
			} else {
				Text("Loading…").foregroundStyle(.secondary)
			}
		}
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier("knowledge-bases-card")
		.sheet(item: Binding(get: { model.editor }, set: { if $0 == nil { model.cancel() } })) { _ in
			KnowledgeBaseSheet(model: model)
		}
	}

	private func table(_ bases: [ListedKnowledgeBase]) -> some View {
		VStack(spacing: 0) {
			row("Base", "Purpose", "How to contribute", header: true)
			Divider()
			if bases.isEmpty {
				Text("No knowledge bases").foregroundStyle(.secondary).padding(.vertical, 10)
			}
			ForEach(bases, id: \.base.location) { listed in
				let id = KnowledgeBasesModel.id(listed.base.location)
				VStack(alignment: .leading, spacing: 2) {
					row(KnowledgeBasesModel.name(listed.base.location), listed.base.purpose, listed.base.contribute, header: false)
					if let missing = listed.missing {
						Text("\(missing) It isn't listed in new agents' instructions.")
							.font(.caption).foregroundStyle(.red)
							.padding(.horizontal, 10).padding(.bottom, 6)
							.accessibilityIdentifier("knowledge-base-missing")
					}
				}
				.background(model.selectedID == id ? Color.accentColor.opacity(0.22) : .clear)
				.contentShape(.rect)
				.onTapGesture(count: 2) {
					model.selectedID = id
					model.editSelected()
				}
				.onTapGesture { model.selectedID = id }
				.accessibilityElement(children: .combine)
				.accessibilityAddTraits(model.selectedID == id ? [.isButton, .isSelected] : .isButton)
				.accessibilityIdentifier("knowledge-base-row")
				if id != bases.last.map({ KnowledgeBasesModel.id($0.base.location) }) { Divider() }
			}
		}
		.background(.background, in: .rect(cornerRadius: 6))
		.clipShape(.rect(cornerRadius: 6))
		.overlay(RoundedRectangle(cornerRadius: 6).stroke(.separator))
	}

	private func row(_ base: String, _ purpose: String, _ contribute: String, header: Bool) -> some View {
		HStack(alignment: .firstTextBaseline, spacing: 12) {
			Text(base).lineLimit(2).truncationMode(.middle).frame(width: 170, alignment: .leading).help(header ? "" : base)
			Text(purpose).fixedSize(horizontal: false, vertical: true).frame(maxWidth: .infinity, alignment: .leading)
			Text(contribute).fixedSize(horizontal: false, vertical: true).frame(width: 190, alignment: .leading)
		}
		.font(header ? .caption : .body)
		.foregroundStyle(header ? .secondary : .primary)
		.padding(.horizontal, 10).padding(.vertical, 7)
	}
}

/// The sheet that adds or edits one knowledge base: where it is, its purpose and how to contribute.
struct KnowledgeBaseSheet: View {
	@Bindable var model: KnowledgeBasesModel
	@FocusState private var focus: KnowledgeBaseField?

	private static let labelWidth: CGFloat = 120

	var body: some View {
		VStack(alignment: .leading, spacing: 14) {
			Text(model.editor?.title ?? "").font(.headline)
			VStack(alignment: .leading, spacing: 10) {
				labelled("Base") {
					Picker("", selection: Binding(get: { model.editor?.kind ?? .repo }, set: { model.choose(kind: $0) })) {
						Text("A repo of this profile").tag(KnowledgeBasesModel.Kind.repo)
						Text("A folder").tag(KnowledgeBasesModel.Kind.folder)
					}
					.labelsHidden().pickerStyle(.radioGroup)
					.accessibilityIdentifier("knowledge-base-kind")
				}
				if model.editor?.kind == .folder {
					labelled("Folder") {
						HStack {
							Text(model.editor?.folder.isEmpty == false ? model.editor!.folder : "No folder chosen")
								.font(.callout.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
								.accessibilityIdentifier("knowledge-base-folder")
							Button("Choose…") {
								Task { if let path = await FolderPicker.choose() { model.choose(folder: path) } }
							}
							.accessibilityIdentifier("knowledge-base-choose-folder")
						}
						under(.location)
					}
				} else {
					labelled("Repo") {
						Picker("", selection: Binding(get: { model.editor?.repo ?? "" }, set: { model.choose(repo: $0) })) {
							ForEach(model.repos, id: \.self) { Text($0).tag($0) }
						}
						.labelsHidden().frame(maxWidth: 260)
						.accessibilityIdentifier("knowledge-base-repo")
						under(.location)
					}
				}
				labelled("Purpose") {
					field(.purpose, text: Binding(get: { model.editor?.purpose ?? "" }, set: { model.type(purpose: $0) }))
					under(.purpose)
				}
				labelled("How to contribute") {
					field(.contribute, text: Binding(get: { model.editor?.contribute ?? "" }, set: { model.type(contribute: $0) }))
					under(.contribute)
				}
				Text("Purpose and how to contribute are added to the agents' system prompt.")
					.font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
			}
			if let failure = model.editor?.failure {
				Text(failure).font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
					.accessibilityIdentifier("knowledge-base-failure")
			}
			HStack {
				Spacer()
				Button("Cancel") { model.cancel() }.keyboardShortcut(.cancelAction)
					.accessibilityIdentifier("knowledge-base-cancel")
				Button("Save") { model.save() }.keyboardShortcut(.defaultAction).disabled(!model.canSave)
					.accessibilityIdentifier("knowledge-base-save")
			}
		}
		.padding(20)
		.frame(width: 540)
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier("knowledge-base-sheet")
		.onAppear { Task { @MainActor in focus = .purpose } }
	}

	private func labelled(_ label: String, @ViewBuilder _ content: () -> some View) -> some View {
		HStack(alignment: .firstTextBaseline, spacing: 12) {
			Text(label).foregroundStyle(.secondary).frame(width: Self.labelWidth, alignment: .leading)
			VStack(alignment: .leading, spacing: 3) { content() }
		}
	}

	private func field(_ field: KnowledgeBaseField, text: Binding<String>) -> some View {
		TextField("", text: text)
			.textFieldStyle(.roundedBorder)
			.frame(maxWidth: 360)
			.overlay(RoundedRectangle(cornerRadius: 6).stroke(model.refusal(field) == nil ? Color.clear : .red, lineWidth: 1.5))
			.focused($focus, equals: field)
			.onSubmit { model.save() }
			.accessibilityIdentifier("knowledge-base-\(field == .purpose ? "purpose" : "contribute")")
	}

	/// A field's refusal, in red, directly under it.
	@ViewBuilder
	private func under(_ field: KnowledgeBaseField) -> some View {
		if let refusal = model.refusal(field) {
			Text(refusal).font(.caption).foregroundStyle(.red)
				.accessibilityIdentifier("knowledge-base-problem")
		}
	}
}
