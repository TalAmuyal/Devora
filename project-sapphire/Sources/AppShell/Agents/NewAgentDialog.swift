import CoreBindings
import Layers
import Store
import SwiftUI

/// One open New Agent dialog (ADR-012): the name, the initial repos, and the template's fields, as a modal layer over the Workspace Hub, then the creation's progress in its place.
///
/// The fields come from the template (`agent_creation_fields`): the ones only the form fills first, then the pre-filled ones, editable for this agent, each with a button that saves its value to its source; the derived ones are read-only.
/// Its keys follow the New Task dialog's: Escape cancels and Enter creates, except that Enter toggles the active repo while the filter has the focus, where ↑ and ↓ move it; Tab and Shift+Tab cycle the fields and buttons.
@MainActor
@Observable
final class NewAgentDialogModel {
	static let layerName = "new-agent-dialog"

	enum Focus: Hashable {
		case name
		case field(String)
		case model
		case filter
		case cancel
		case create

		var isTextField: Bool {
			switch self {
			case .name, .field, .model, .filter: true
			case .cancel, .create: false
			}
		}
	}

	/// The profile's repos, the ones the space starts with checked; the derived fields follow what's checked.
	var picker: RepoPicker {
		didSet { if picker.selected != oldValue.selected { refreshFields() } }
	}
	var name = "" {
		didSet { if name != oldValue { refreshFields() } }
	}
	var focus = Focus.name {
		didSet { if !focus.isTextField { clearFocus() } }
	}
	/// The template's fields, as the core last listed them.
	private(set) var fields: [AgentField] = []
	/// What the user typed into each editable field, by key; a field not in it shows its listed value.
	var edits: [String: String] = [:] {
		didSet { if edits != oldValue { refreshPreview() } }
	}
	/// Whether the instructions keep Claude Code's own coding instructions, appended to them, or replace them.
	var keepCodingInstructions = true
	/// The model every launch of the agent uses: free text, so an alias or a full model name both work. It starts as the
	/// latest Opus, by its alias, which follows Claude Code to the next Opus, so it's right before the suggestions arrive or
	/// when they can't. A model is required.
	var model = "opus"
	/// The models Claude Code offers, suggested in the model field once they arrive; nil until then, or when it can't be asked.
	private(set) var modelSuggestions: ModelSuggestions?
	/// The effort every launch uses; `nil` leaves it to Claude Code.
	private(set) var effort: String?
	/// The efforts the slider offers after "Claude Code default", low → max.
	private(set) var effortLevels: [String] = []
	/// The instructions as creation would render them now, or why it would fail.
	private(set) var preview: AgentPreview?
	/// The fields whose value was saved to its source, for their button's label.
	private(set) var saved: Set<String> = []
	/// The creation, once started; the dialog shows its progress instead of the form.
	private(set) var run: AgentCreationRun?
	/// Who the agent will act as on GitHub (nil: as the user), set in the GitHub identity sheet.
	private(set) var githubIdentity: AgentGitHubIdentity?
	/// The GitHub identity sheet, while it's open.
	var identitySheet: GitHubIdentitySheetModel?
	/// The keychain items the sheet stored for this agent: the one it is created with stays, and the others go when the
	/// dialog does (`dismissed`), however it goes.
	@ObservationIgnored let pasted: PastedGitHubSecrets
	@ObservationIgnored private var dismissedDuringCreation = false

	@ObservationIgnored let store: Store
	@ObservationIgnored var close: () -> Void = {}
	/// Opens the created agent's tab and closes the hub.
	@ObservationIgnored var opened: (String) -> Void = { _ in }
	@ObservationIgnored private let clearFocus: () -> Void
	@ObservationIgnored private var fieldsTask: Task<Void, Never>?
	@ObservationIgnored private var previewTask: Task<Void, Never>?
	/// Set once the user moves the effort slider, so a late default doesn't override it.
	@ObservationIgnored private var effortChosen = false

	/// The profile's knowledge bases: a repo base starts checked, and the instructions list each that resolves.
	@ObservationIgnored let bases: [ListedKnowledgeBase]
	/// The template the agent's instructions are made of (Template v2): the profile's default until the user picks
	/// another; nil until it's known, or without a selected profile.
	var template: PromptTemplateRef? {
		didSet { if template != oldValue { refreshFields(); loadTemplateSections() } }
	}
	/// The templates it can pick: the built-in ones, the global ones and the profile's.
	private(set) var templates: [PromptTemplateRef] = []
	/// The picked template's sections, in order, shown under the picker.
	private(set) var templateSections: [PromptTemplateRef] = []

	init(store: Store, repos: [RepoInfo], bases: [ListedKnowledgeBase] = [], clearFocus: @escaping () -> Void) {
		self.store = store
		pasted = PastedGitHubSecrets(store: store)
		self.bases = bases
		let baseRepos = Set(bases.compactMap { listed -> String? in
			guard listed.repoPath != nil, case .repo(let name) = listed.base.location else { return nil }
			return name
		})
		picker = RepoPicker(mode: .multi, repos: repos, selected: Set(repos.filter { baseRepos.contains($0.name) }.map(\.path)))
		self.clearFocus = clearFocus
		if let profile = store.selectedProfilePath {
			Task { [weak self, store] in
				var all = (store.builtinPromptTemplates() ?? []).map { PromptTemplateRef(scope: .builtIn, name: $0) }
				all += (await store.promptTemplates(profilePath: nil) ?? []).map { PromptTemplateRef(scope: .global, name: $0.name) }
				all += (await store.promptTemplates(profilePath: profile) ?? []).map { PromptTemplateRef(scope: .profile, name: $0.name) }
				self?.templates = all
				self?.template = await store.defaultPromptTemplate(profilePath: profile)
			}
		}
		Task { [weak self, store] in
			guard let defaults = await store.agentModelDefaults() else { return }
			self?.applyModelDefaults(defaults)
		}
		Task { [weak self, store] in
			let suggestions = await store.modelSuggestions()
			self?.modelSuggestions = suggestions
		}
	}

	private func applyModelDefaults(_ defaults: AgentModelDefaults) {
		effortLevels = defaults.effortLevels
		if !effortChosen { effort = defaults.choice.effort }
	}

	/// The user's effort choice, which a late default no longer overrides.
	func chooseEffort(_ effort: String?) {
		effortChosen = true
		self.effort = effort
	}

	/// The fields typed here: every placeholder of the template's sections that isn't derived.
	var editableFields: [AgentField] {
		fields.filter { $0.source != .derived && !Self.pickedKeys.contains($0.key) }
	}
	/// What a template of the first version filled itself, which no template of sections asks for.
	static let pickedKeys: Set<String> = ["custom.sections"]

	private func loadTemplateSections() {
		guard let template, let profile = store.selectedProfilePath else { templateSections = []; return }
		Task { [weak self, store] in
			let content = await store.promptTemplateContent(profilePath: profile, template: template)
			self?.templateSections = content?.resolved ?? []
		}
	}
	/// The derived fields worth showing: the name is the Name field itself, the space's path shows under it, and the knowledge bases are said under the repos (`basesLine`).
	var derivedFields: [AgentField] {
		fields.filter {
			$0.source == .derived && !["agent.name", "space.path", "knowledge.bases", "knowledge.lesson"].contains($0.key)
		}
	}

	/// Which of the profile's knowledge bases the instructions list, as the repos are checked now; nil when it has none.
	var basesLine: String? {
		guard !bases.isEmpty else { return nil }
		let checked = Set(picker.repos.filter { picker.selected.contains($0.path) }.map(\.name))
		let listed = bases.compactMap { listed -> String? in
			guard listed.missing == nil else { return nil }
			switch listed.base.location {
			case .repo(let name): return checked.contains(name) ? "\(name) (checked above)" : nil
			case .folder(let path): return "\(path) (folder)"
			}
		}
		return listed.isEmpty
			? "The instructions list no knowledge base: check a repo base above to list it."
			: "The instructions list these knowledge bases: \(listed.joined(separator: ", "))."
	}

	/// The dialog's title, naming the profile the agent is created in, as it reads in a sentence ("New work agent").
	var title: String {
		guard let profile = store.profiles.first(where: { $0.path == store.selectedProfilePath }) else { return "New agent" }
		return "New \((try? formatInSentence(name: profile.name)) ?? profile.name) agent"
	}

	/// Where the agent's space will be created, shown under its name.
	var spacePath: String? {
		guard !trimmedName.isEmpty, let profile = store.selectedProfilePath else { return nil }
		return ((profile as NSString).appendingPathComponent("agent-spaces/\(trimmedName)") as NSString).abbreviatingWithTildeInPath
	}

	func value(of field: AgentField) -> String { edits[field.key] ?? field.value ?? "" }

	/// A name, a model, and a value for every field only the form can fill; a pre-filled field may be empty, as an unset optional section is.
	var canCreate: Bool {
		!trimmedName.isEmpty && !trimmedModel.isEmpty && editableFields.allSatisfy { $0.source != nil || !value(of: $0).trimmingCharacters(in: .whitespaces).isEmpty }
	}

	/// Where "Save" writes a field: back to the global config when it came from there, otherwise to the profile.
	func saveScope(of field: AgentField) -> AgentConfigScope {
		field.source == .global ? .global : .profile
	}

	/// Lists the fields again for the current name and repos, which the derived ones show; the edits stay.
	func refreshFields() {
		fieldsTask?.cancel()
		let form = AgentCreationForm(
			name: trimmedName, role: nil, repos: selectedRepoPaths, inputs: [:], keepCodingInstructions: keepCodingInstructions, model: nil,
			githubIdentity: nil, introEntry: nil, sections: [], template: template)
		fieldsTask = Task { [weak self, store] in
			guard let fields = await store.agentCreationFields(form), !Task.isCancelled else { return }
			self?.fields = fields
			self?.refreshPreview()
		}
	}

	/// Renders the instructions again for the current form; a later request wins.
	func refreshPreview() {
		previewTask?.cancel()
		let form = currentForm
		previewTask = Task { [weak self, store] in
			guard let preview = await store.agentCreationPreview(form), !Task.isCancelled else { return }
			self?.preview = preview
		}
	}

	func save(_ field: AgentField) {
		let value = value(of: field)
		let scope = saveScope(of: field)
		Task { [weak self, store] in
			guard await store.saveAgentField(scope: scope, key: field.key, value: value) else { return }
			self?.saved.insert(field.key)
		}
	}

	func create() {
		guard run == nil, canCreate else { return }
		let form = currentForm
		run = store.startAgentCreation(form) { [weak self, pasted] outcome in
			switch outcome {
			case .done, .failed:
				// A creation that failed removes its space, unless that removal failed too: the space left behind,
				// which can then only be deleted, still names the item, so it stays (as removing an identity leaves it).
				pasted.keep(form.githubIdentity)
			case .cancelled: break
			}
			guard let self, !dismissedDuringCreation else {
				pasted.release()
				return
			}
			switch outcome {
			case .done(let name): opened(name)
			case .cancelled: close()
			case .failed: break
			}
		}
		focus = .cancel
	}

	/// Before the creation: closes the dialog; during it: cancels it; after a failure: closes the dialog.
	func cancel() {
		if let run, run.isRunning {
			run.cancel()
		} else {
			close()
		}
	}

	/// The dialog is gone, however it went (its layer's cleanup): the keychain items the sheet stored that no agent uses go,
	/// once a creation still running has ended and so says which one an agent uses.
	func dismissed() {
		if let run, run.isRunning {
			dismissedDuringCreation = true
		} else {
			pasted.release()
		}
	}

	/// Opens the GitHub identity sheet for the agent named so far, whose name a pasted secret's item takes.
	func editGitHubIdentity() {
		guard !trimmedName.isEmpty else { return }
		let sheet = GitHubIdentitySheetModel(
			agent: trimmedName, running: false, current: githubIdentity, store: store, pasted: pasted
		) { [weak self] identity in
			self?.githubIdentity = identity
			return nil
		}
		sheet.close = { [weak self] in self?.identitySheet = nil }
		identitySheet = sheet
	}

	func cycleFocus(backward: Bool) {
		guard run == nil else { return }
		var order: [Focus] = [.name]
		order += editableFields.map { .field($0.key) }
		if !picker.repos.isEmpty { order.append(.filter) }
		order.append(.model)
		order += [.cancel, .create]
		// A disabled Create is skipped, as a browser skips disabled controls.
		focus = FocusRing.next(after: focus, in: order, backward: backward) { $0 != .create || canCreate } ?? focus
	}

	func handleKey(_ key: Layers.KeyPress) -> Bool {
		guard key.modifiers.isDisjoint(with: [.control, .option, .command]) else { return false }
		if run != nil {
			// The progress has one button, which Escape, Space and Enter press.
			guard [KeyCode.escape, KeyCode.space, KeyCode.returnKey, KeyCode.keypadEnter].contains(key.keyCode) else {
				return key.isUnusedOnAPage
			}
			cancel()
			return true
		}
		if focus == .filter, picker.handleListKey(key) { return true }
		switch DialogKeys.route(key, focus: focus, inField: focus.isTextField) {
		case .cancel: cancel()
		case .submit: create()
		case .press(let button): button == .create ? create() : cancel()
		case .swallow: break
		case .pass: return false
		}
		return true
	}

	var trimmedName: String { name.trimmingCharacters(in: .whitespaces) }

	/// The preview's text, when it rendered.
	var previewText: String? {
		if case .text(let text) = preview { return text }
		return nil
	}
	private var trimmedModel: String { model.trimmingCharacters(in: .whitespaces) }

	/// The form as it stands: the editable fields' values over their listed ones.
	private var currentForm: AgentCreationForm {
		let inputs = Dictionary(uniqueKeysWithValues: editableFields.map { ($0.key, value(of: $0)) })
		return AgentCreationForm(
			name: trimmedName, role: nil, repos: selectedRepoPaths, inputs: inputs, keepCodingInstructions: keepCodingInstructions,
			model: AgentModelChoice(model: trimmedModel, effort: effort), githubIdentity: githubIdentity,
			introEntry: nil, sections: [], template: template)
	}

	private var selectedRepoPaths: [String] { picker.selectedPaths }
}

struct NewAgentDialogView: View {
	@Bindable var model: NewAgentDialogModel
	@FocusState private var field: NewAgentDialogModel.Focus?
	/// The form's full height, which its scroll view grows to before it scrolls.
	@State private var formHeight: CGFloat = 0

	var body: some View {
		ZStack {
			Color.black.opacity(0.35)
				.contentShape(.rect)
				.onClick { if model.run == nil { model.cancel() } }
				.accessibilityHidden(true)
			VStack(alignment: .leading, spacing: 10) {
				Text(model.title).font(.title3.weight(.semibold))
				if let run = model.run {
					AgentCreationProgress(run: run, cancel: model.cancel)
						.frame(width: 520)
				} else {
					// The preview overlays the space beside the form, so the form alone sets the height, and the form is what narrows in a small window.
					VStack(alignment: .leading, spacing: 10) {
						ScrollViewReader { scroller in
							ScrollView {
								// The inset keeps the fields' focus rings and hover effects clear of the scroll view's clipping.
								VStack(alignment: .leading, spacing: 10) { form }
									.padding(.horizontal, 6)
									.onGeometryChange(for: CGFloat.self, of: \.size.height) { formHeight = $0 }
							}
							.frame(maxHeight: formHeight)
							.scrollBounceBehavior(.basedOnSize)
							.accessibilityIdentifier("new-agent-form")
							// SwiftUI doesn't bring a focused field into view; with no anchor, it scrolls only as far as the field, its label and its note need.
							.onChange(of: model.focus) { _, focus in
								if focus.isTextField { scroller.scrollTo(focus) }
							}
							// ↑ and ↓ bring the list back too, should the form have been scrolled away from it.
							.onChange(of: model.picker.active) { _, _ in
								if model.focus == .filter { scroller.scrollTo(NewAgentDialogModel.Focus.filter) }
							}
						}
						buttons
					}
					.frame(minWidth: 260, maxWidth: 330)
					.padding(.trailing, 500)
					.overlay(alignment: .trailing) { preview.frame(width: 480) }
				}
			}
			.padding(20)
			.background(.windowBackground, in: .rect(cornerRadius: 12))
			.shadow(radius: 24)
			.accessibilityElement(children: .contain)
			.accessibilityIdentifier(NewAgentDialogModel.layerName)
			.padding(40)
		}
		.syncedFocus($model.focus, $field, toField: { $0.isTextField ? $0 : nil }, toModel: { $0 })
		.sheet(item: $model.identitySheet) { sheet in GitHubIdentitySheet(model: sheet) }
	}

	@ViewBuilder private var form: some View {
		VStack(alignment: .leading, spacing: 10) {
			label("Name")
			TextField("e.g. Bravo", text: $model.name)
				.textFieldStyle(.roundedBorder)
				.focused($field, equals: .name)
				.accessibilityIdentifier("new-agent-name")
			if let spacePath = model.spacePath {
				Text("Creates \(spacePath)")
					.font(.caption)
					.foregroundStyle(.secondary)
					.lineLimit(1)
					.truncationMode(.middle)
					.textSelection(.enabled)
					.accessibilityIdentifier("new-agent-space-path")
			}
		}
		.id(NewAgentDialogModel.Focus.name)
		ForEach(model.editableFields, id: \.key) { agentField in
			fieldRow(agentField)
				.id(NewAgentDialogModel.Focus.field(agentField.key))
		}
		if model.template != nil {
			templateRow
		}
		ForEach(model.derivedFields, id: \.key) { agentField in
			HStack(alignment: .firstTextBaseline) {
				label(AgentFieldLabel.text(for: agentField.key))
				Text(agentField.value ?? "from the name")
					.font(.callout.monospaced())
					.foregroundStyle(.secondary)
					.lineLimit(2)
					.textSelection(.enabled)
			}
		}
		if model.picker.repos.isEmpty {
			label("Initial repositories")
			Text("No repos in this profile yet.").font(.callout).foregroundStyle(.secondary)
		} else {
			// The list goes with the filter, since ↑ and ↓ move its cursor from there.
			VStack(alignment: .leading, spacing: 10) {
				label("Initial repositories")
				TextField("Filter repos…", text: $model.picker.filter)
					.textFieldStyle(.roundedBorder)
					.focused($field, equals: .filter)
					.accessibilityIdentifier("new-agent-filter")
				let picker = model.picker
				RepoListView(
					repos: picker.visible, filter: picker.filter, active: picker.active, mode: picker.mode,
					isSelected: picker.isSelected, click: { model.picker.click($0) }, activate: { model.picker.activate($0) },
					identifierPrefix: "new-agent-repo-", height: 140)
				if let line = model.basesLine {
					Text(line).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
						.accessibilityIdentifier("new-agent-bases")
				}
			}
			.id(NewAgentDialogModel.Focus.filter)
		}
		VStack(alignment: .leading, spacing: 10) {
			label("Model")
			TextField("e.g. opus, sonnet or a full model name", text: $model.model)
				.textFieldStyle(.roundedBorder)
				.focused($field, equals: .model)
				// Names only: the menu is as wide as the field, and the form's column is narrow.
				.modelSuggestions(model.modelSuggestions?.rows(for: .agentModel, typed: model.model) ?? [], showsModelIDs: false)
				.accessibilityIdentifier("new-agent-model")
			Text(ModelSuggestions.note(for: model.model, listedBy: model.modelSuggestions))
				.font(.caption).foregroundStyle(.secondary)
				.accessibilityIdentifier("new-agent-model-note")
		}
		.id(NewAgentDialogModel.Focus.model)
		effortSlider
		githubIdentityRow
		Toggle("Include coding instructions", isOn: $model.keepCodingInstructions)
			.help("On: the instructions are appended to Claude Code's own system prompt, with its coding instructions. Off: they replace it.")
			.accessibilityIdentifier("new-agent-keep-coding-instructions")
	}

	private var buttons: some View {
		HStack(spacing: 10) {
			Spacer()
			DialogButton(title: "Cancel", isFocused: model.focus == .cancel, action: model.cancel)
			DialogButton(title: "Create", isFocused: model.focus == .create, tint: .accentColor, action: model.create)
				.disabled(!model.canCreate)
		}
		.padding(.top, 4)
	}

	/// The instructions as creation would render them, beside the form.
	private var preview: some View {
		VStack(alignment: .leading, spacing: 6) {
			label("Preview")
			InstructionsPreview(preview: model.preview)
		}
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier("new-agent-preview")
	}

	/// Who the agent will act as on GitHub, and Set…, which opens the sheet; a name comes first, since a pasted secret's
	/// keychain item takes it.
	private var githubIdentityRow: some View {
		HStack(alignment: .firstTextBaseline) {
			label("GitHub identity")
			Spacer()
			Text(GitHubIdentitySummary.text(model.githubIdentity))
				.font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
				.accessibilityIdentifier("new-agent-github-identity")
			Button("Set…") { model.editGitHubIdentity() }
				.disabled(model.trimmedName.isEmpty)
				.accessibilityIdentifier("new-agent-github-identity-set")
		}
	}

	/// "Claude Code default", then each effort level, as one stepped slider.
	private var effortSlider: some View {
		let levels = model.effortLevels
		let index = Binding<Double>(
			get: { Double(model.effort.flatMap { levels.firstIndex(of: $0) }.map { $0 + 1 } ?? 0) },
			set: { position in
				let step = Int(position.rounded())
				model.chooseEffort(step == 0 ? nil : levels[step - 1])
			})
		return VStack(alignment: .leading, spacing: 2) {
			HStack {
				label("Effort")
				Spacer()
				Text(model.effort ?? "Claude Code default")
					.font(.caption)
					.foregroundStyle(.secondary)
					.accessibilityIdentifier("new-agent-effort-value")
			}
			Slider(value: index, in: 0...Double(max(levels.count, 1)), step: 1)
				.disabled(levels.isEmpty)
				.accessibilityIdentifier("new-agent-effort")
				.accessibilityValue(model.effort ?? "Claude Code default")
		}
	}

	/// The template the agent's instructions are made of, and its sections. Nothing here changes a template or its
	/// sections: they're made in Settings' Agent system prompt.
	private var templateRow: some View {
		VStack(alignment: .leading, spacing: 4) {
			label("Template")
			Picker("Template", selection: $model.template) {
				ForEach(model.templates, id: \.self) { template in
					Text("\(template.name) (\(templateScopeName(template.scope, profile: nil)))")
						.tag(PromptTemplateRef?.some(template))
				}
			}
			.labelsHidden()
			.fixedSize()
			.accessibilityIdentifier("new-agent-template")
			if !model.templateSections.isEmpty {
				Text(model.templateSections.map(\.name).joined(separator: " · "))
					.font(.caption)
					.foregroundStyle(.secondary)
					.fixedSize(horizontal: false, vertical: true)
					.accessibilityIdentifier("new-agent-template-sections")
			}
		}
	}

	private func fieldRow(_ agentField: AgentField) -> some View {
		VStack(alignment: .leading, spacing: 4) {
			HStack {
				label(AgentFieldLabel.text(for: agentField.key))
				Spacer()
				Button(saveLabel(agentField)) { model.save(agentField) }
					.buttonStyle(.borderless)
					.font(.caption)
					.disabled(model.value(of: agentField).isEmpty || model.saved.contains(agentField.key))
					.accessibilityIdentifier("new-agent-save-\(agentField.key)")
			}
			TextField(agentField.key, text: Binding(
				get: { model.value(of: agentField) },
				set: { model.edits[agentField.key] = $0 }), axis: .vertical)
				.textFieldStyle(.roundedBorder)
				.lineLimit(1...4)
				.focused($field, equals: .field(agentField.key))
				.accessibilityIdentifier("new-agent-field-\(agentField.key)")
			Text(["{{\(agentField.key)}}", sourceLabel(agentField.source)].filter { !$0.isEmpty }.joined(separator: " · "))
				.font(.caption2.monospaced())
				.foregroundStyle(.tertiary)
		}
	}

	private func saveLabel(_ agentField: AgentField) -> String {
		if model.saved.contains(agentField.key) { return "Saved" }
		return model.saveScope(of: agentField) == .global ? "Save to global" : "Save to profile"
	}

	private func sourceLabel(_ source: AgentFieldSource?) -> String {
		switch source {
		case nil: "required"
		case .default: "Devora default"
		case .global: "from global config"
		case .profile: "from profile config"
		case .derived: ""
		}
	}

	private func label(_ text: String) -> some View {
		Text(text).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
	}
}

/// The creation's steps, then its failure; Cancel during it, Close after a failure.
private struct AgentCreationProgress: View {
	let run: AgentCreationRun
	let cancel: () -> Void

	var body: some View {
		VStack(alignment: .leading, spacing: 6) {
			ForEach(Array(run.steps.enumerated()), id: \.offset) { _, step in
				Text(step).font(.callout)
			}
			switch run.outcome {
			case .failed(let message):
				Text(message).font(.callout.monospaced()).foregroundStyle(.red).textSelection(.enabled)
			case .cancelled:
				Text("Cancelled").foregroundStyle(.secondary)
			case .done, nil:
				ProgressView().controlSize(.small)
			}
			HStack {
				Spacer()
				Button(run.isRunning ? "Cancel" : "Close", action: cancel)
					.accessibilityIdentifier("new-agent-progress-action")
			}
		}
		.accessibilityIdentifier("new-agent-progress")
	}
}

/// User-facing labels for template placeholders: the built-in ones by name, any other key from its words ("repo.notes" reads "Repo notes").
enum AgentFieldLabel {
	static let known = [
		"agent.name": "Name",
		"agent.role": "Role",
		"intro": "Intro",
		"custom.sections": "Custom sections",
		"space.path": "Space path",
		"memory.path": "Memory path",
		"space.repos": "Repositories",
	]

	/// What goes in the intro, said under its label wherever it's edited.
	static let introHint = "Who the agent is, the team it works in, and its goals: a few paragraphs, as you would brief a new teammate."

	static func text(for key: String) -> String {
		if let known = known[key] { return known }
		let words = key.split(whereSeparator: { $0 == "." || $0 == "_" }).joined(separator: " ")
		return words.prefix(1).uppercased() + words.dropFirst()
	}
}
