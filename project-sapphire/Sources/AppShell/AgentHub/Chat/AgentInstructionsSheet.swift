import CoreBindings
import Observation
import Store
import SwiftUI

/// An existing agent's role, intro and prompt sections, with the instructions they render to (ADR-012). Saving stores
/// them with the agent; a running agent is told its instructions changed, and its next session starts on them.
@MainActor
@Observable
final class AgentInstructionsSheetModel: Identifiable {
	let id = UUID()
	let profilePath: String
	let name: String
	/// The agent's own role; empty follows the profile's.
	var role = ""
	let picker: SectionPickerModel
	private(set) var loaded = false
	private(set) var preview: AgentPreview?
	private(set) var saving = false
	@ObservationIgnored private var stored: AgentSections?
	@ObservationIgnored private let store: Store
	@ObservationIgnored private var previewTask: Task<Void, Never>?
	@ObservationIgnored var close: () -> Void = {}

	init(store: Store, profilePath: String, name: String) {
		self.store = store
		self.profilePath = profilePath
		self.name = name
		picker = SectionPickerModel(store: store, profilePath: profilePath)
		picker.changed = { [weak self] in self?.refreshPreview() }
	}

	func load() async {
		guard let stored = await store.agentSections(profilePath: profilePath, name: name) else { return }
		self.stored = stored
		role = stored.role ?? ""
		let intro: SectionPickerModel.Intro =
			if let entry = stored.introEntry { .entry(entry) } else if let own = stored.intro { .own(own) } else { .none }
		picker.load(intro: intro, sections: stored.sections)
		loaded = true
		refreshPreview()
	}

	var current: AgentSections {
		let role = role.trimmingCharacters(in: .whitespacesAndNewlines)
		return AgentSections(
			role: role.isEmpty ? nil : role, introEntry: picker.introEntry, intro: picker.ownIntro, sections: picker.sections)
	}

	var isChanged: Bool { loaded && current != stored }

	func refreshPreview() {
		previewTask?.cancel()
		let sections = current
		let form = AgentCreationForm(
			name: name, role: sections.role, repos: [], inputs: sections.intro.map { ["intro": $0] } ?? [:],
			keepCodingInstructions: true, model: nil, githubIdentity: nil, introEntry: sections.introEntry,
			sections: sections.sections)
		previewTask = Task { [weak self, store, profilePath] in
			guard let preview = await store.agentCreationPreview(form, profilePath: profilePath), !Task.isCancelled else { return }
			self?.preview = preview
		}
	}

	func save() {
		guard isChanged, !saving else { return }
		saving = true
		let sections = current
		Task {
			let saved = await store.setAgentSections(profilePath: profilePath, name: name, sections: sections)
			saving = false
			if saved { close() }
		}
	}
}

struct AgentInstructionsSheet: View {
	@Bindable var model: AgentInstructionsSheetModel

	var body: some View {
		VStack(alignment: .leading, spacing: 10) {
			Text("\(model.name)'s Instructions").font(.title3.weight(.semibold))
			HStack(alignment: .top, spacing: 20) {
				ScrollView {
					VStack(alignment: .leading, spacing: 10) {
						caption("Role")
						TextField("The profile's role", text: $model.role)
							.textFieldStyle(.roundedBorder)
							.accessibilityIdentifier("agent-instructions-role")
						SectionPickerView(model: model.picker, rendered: previewText, manage: nil)
					}
					.padding(.horizontal, 6)
				}
				.frame(width: 340)
				VStack(alignment: .leading, spacing: 6) {
					caption("Preview")
					ScrollView {
						switch model.preview {
						case .text(let text):
							Text(text).font(.callout.monospaced()).textSelection(.enabled)
								.frame(maxWidth: .infinity, alignment: .leading)
						case .failure(let error):
							Text(error).font(.callout).foregroundStyle(.red).frame(maxWidth: .infinity, alignment: .leading)
						case nil:
							ProgressView().controlSize(.small)
						}
					}
					.padding(8)
					.background(.background.secondary, in: .rect(cornerRadius: 6))
				}
				.frame(width: 440)
				.accessibilityIdentifier("agent-instructions-preview")
			}
			Text("Saving tells \(model.name) of the change at once; its next session starts on the new instructions. Sections are added on the Prompt Sections page, from Settings.")
				.font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
			HStack {
				Spacer()
				Button("Cancel", action: model.close).keyboardShortcut(.cancelAction)
				Button("Save", action: model.save)
					.buttonStyle(.borderedProminent)
					.disabled(!model.isChanged || model.saving)
					.accessibilityIdentifier("agent-instructions-save")
			}
		}
		.padding(20)
		.frame(height: 640)
		.task { await model.load() }
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier("agent-instructions-sheet")
	}

	private var previewText: String? {
		if case .text(let text) = model.preview { return text }
		return nil
	}

	private func caption(_ text: String) -> some View {
		Text(text).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
	}
}
