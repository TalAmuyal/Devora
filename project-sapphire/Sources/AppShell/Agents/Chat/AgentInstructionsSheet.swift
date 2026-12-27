import CoreBindings
import Observation
import Store
import SwiftUI

/// An existing agent's role, intro and template, with the instructions they render to (ADR-012). Saving stores them
/// with the agent; a running agent is told its instructions changed, and its next session starts on them. Nothing here
/// changes a template or its sections, which are made in Settings. An agent the template migration left as it was still
/// has its intro and sections here, as before templates.
@MainActor
@Observable
final class AgentInstructionsSheetModel: Identifiable {
	let id = UUID()
	let profilePath: String
	let name: String
	/// The agent's own role; empty follows the profile's.
	var role = ""
	/// The agent's own intro, which the template's "Introduction" (or any section with `{{intro}}`) shows.
	var intro = ""
	/// The template the agent uses; nil for an agent from before templates, which keeps its picker.
	var template: PromptTemplateRef? {
		didSet { if template != oldValue { refreshPreview(); loadTemplateSections() } }
	}
	private(set) var templates: [PromptTemplateRef] = []
	private(set) var templateSections: [PromptTemplateRef] = []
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

	var usesTemplate: Bool { stored?.template != nil }

	func load() async {
		guard let stored = await store.agentSections(profilePath: profilePath, name: name) else { return }
		self.stored = stored
		role = stored.role ?? ""
		intro = stored.intro ?? ""
		if stored.template != nil {
			var all = (store.builtinPromptTemplates() ?? []).map { PromptTemplateRef(scope: .builtIn, name: $0) }
			all += (await store.promptTemplates(profilePath: nil) ?? []).map { PromptTemplateRef(scope: .global, name: $0.name) }
			all += (await store.promptTemplates(profilePath: profilePath) ?? []).map { PromptTemplateRef(scope: .profile, name: $0.name) }
			templates = all
			template = stored.template
		} else {
			let intro: SectionPickerModel.Intro =
				if let entry = stored.introEntry { .entry(entry) } else if let own = stored.intro { .own(own) } else { .none }
			picker.load(intro: intro, sections: stored.sections)
		}
		loaded = true
		refreshPreview()
	}

	var current: AgentSections {
		let role = role.trimmingCharacters(in: .whitespacesAndNewlines)
		if usesTemplate {
			let intro = intro.trimmingCharacters(in: .whitespacesAndNewlines)
			return AgentSections(
				role: role.isEmpty ? nil : role, introEntry: nil, intro: intro.isEmpty ? nil : intro, sections: [],
				template: template)
		}
		return AgentSections(
			role: role.isEmpty ? nil : role, introEntry: picker.introEntry, intro: picker.ownIntro, sections: picker.sections,
			template: nil)
	}

	var isChanged: Bool { loaded && current != stored }

	private func loadTemplateSections() {
		guard let template else { templateSections = []; return }
		Task { [weak self, store, profilePath] in
			self?.templateSections = await store.promptTemplateContent(profilePath: profilePath, template: template)?.resolved ?? []
		}
	}

	func refreshPreview() {
		guard loaded else { return }
		previewTask?.cancel()
		let sections = current
		previewTask = Task { [weak self, store, profilePath, name] in
			guard let preview = await store.agentSectionsPreview(profilePath: profilePath, name: name, sections: sections),
				!Task.isCancelled else { return }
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
							.onChange(of: model.role) { model.refreshPreview() }
						if model.usesTemplate {
							templateFields
						} else {
							SectionPickerView(model: model.picker, rendered: previewText, manage: nil)
						}
					}
					.padding(.horizontal, 6)
				}
				.frame(width: 340)
				VStack(alignment: .leading, spacing: 6) {
					caption("Preview")
					InstructionsPreview(preview: model.preview)
				}
				.frame(width: 440)
				.accessibilityIdentifier("agent-instructions-preview")
			}
			Text(model.usesTemplate
				? "Saving tells \(model.name) of the change at once; its next session starts on the new instructions. Templates and their sections are made in Settings, under Agent system prompt."
				: "Saving tells \(model.name) of the change at once; its next session starts on the new instructions. Sections are added on the Prompt Sections page, from Settings.")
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

	@ViewBuilder private var templateFields: some View {
		caption("Intro")
		TextField("A line or two for this agent alone", text: $model.intro, axis: .vertical)
			.textFieldStyle(.roundedBorder)
			.lineLimit(1...4)
			.accessibilityIdentifier("agent-instructions-intro")
			.onChange(of: model.intro) { model.refreshPreview() }
		caption("Template")
		Picker("Template", selection: $model.template) {
			ForEach(model.templates, id: \.self) { template in
				Text("\(template.name) (\(templateScopeName(template.scope, profile: nil)))").tag(PromptTemplateRef?.some(template))
			}
		}
		.labelsHidden()
		.fixedSize()
		.accessibilityIdentifier("agent-instructions-template")
		if !model.templateSections.isEmpty {
			Text(model.templateSections.map(\.name).joined(separator: " · "))
				.font(.caption).foregroundStyle(.secondary)
				.fixedSize(horizontal: false, vertical: true)
				.accessibilityIdentifier("agent-instructions-template-sections")
		}
	}

	private var previewText: String? {
		if case .text(let text) = model.preview { return text }
		return nil
	}

	private func caption(_ text: String) -> some View {
		Text(text).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
	}
}
