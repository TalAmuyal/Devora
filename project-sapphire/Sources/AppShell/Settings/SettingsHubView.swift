import AppKit
import CoreBindings
import Store
import SwiftUI

/// The Settings Hub's page: the master list beside the focused row's detail, and the key hints, as Ember's master/detail split.
struct SettingsHubView: View {
	let model: SettingsHubModel

	var body: some View {
		VStack(spacing: 0) {
			HStack(spacing: 0) {
				Text("Devora").font(.title2.weight(.semibold))
				Text(" › Settings › ").font(.title2).foregroundStyle(.secondary)
				Text(model.focusedRow == .newProfile ? "New profile" : model.section.rawValue)
					.font(.title2).foregroundStyle(.secondary)
					.accessibilityIdentifier("settings-section-title")
				Spacer()
			}
			.padding(.horizontal, 16)
			.padding(.vertical, 12)
			Divider()
			HSplitView {
				// The list starts at its set width and the detail takes the rest (its layout priority), whatever the page and
				// the window's size; dragging the divider widens the list as far as the detail's content can spare.
				MasterList(model: model)
					.frame(minWidth: MasterList.width, idealWidth: MasterList.width)
				DetailPanel(model: model)
					.frame(maxWidth: .infinity)
					.layoutPriority(1)
			}
			Divider()
			KeyHintBar(hints: model.keyHints)
		}
		.background(.windowBackground)
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier(SettingsHubModel.layerName)
	}
}

private struct MasterList: View {
	/// The room a profile's name gets before it's cut, in characters.
	static let nameRoomInCharacters = 20
	/// The space around the rows, on each side.
	static let inset: CGFloat = 6

	/// The list's set width: `nameRoomInCharacters` of the body font's en ("n"), the typographic average character, plus
	/// a profile row's fixed parts (`MasterRow`'s metrics), measured from the fonts, so it follows the text on any machine.
	static let width: CGFloat = {
		let name = (String(repeating: "n", count: nameRoomInCharacters) as NSString)
			.size(withAttributes: [.font: NSFont.preferredFont(forTextStyle: .body)]).width
		return (2 * inset + MasterRow.width(name: name)).rounded(.up)
	}()

	let model: SettingsHubModel

	var body: some View {
		if !model.loaded {
			Text("Loading profiles...")
				.foregroundStyle(.secondary)
				.frame(maxWidth: .infinity, maxHeight: .infinity)
		} else {
			let rows = model.rows
			let focused = model.cursor.position(in: rows.count)
			ScrollView {
				VStack(spacing: 2) {
					ForEach(Array(rows.enumerated()), id: \.element.id) { index, row in
						// Buttons, not tap gestures, which SwiftUI judges by when the app handles the click and so can drop one
						// under load (`RowClicks.swift`).
						Button { model.select(row) } label: {
							MasterRow(row: row, isActive: isActive(row), isFocused: index == focused)
						}
						.buttonStyle(.plain)
						.accessibilityAddTraits(index == focused ? .isSelected : [])
						.accessibilityIdentifier(MasterRow.identifier(row))
					}
					// The settings sections of the focused row's scope, as the macOS Settings' list.
					Divider().padding(.horizontal, MasterRow.padding).padding(.vertical, 6)
					// No section is marked for the New Profile form, which has none of a scope's settings.
					let shown: SettingsSection? = model.focusedRow == .newProfile ? nil : model.section
					ForEach(model.sections) { section in
						Button { model.select(section) } label: {
							SectionRow(section: section, isSelected: shown == section)
						}
						.buttonStyle(.plain)
						.accessibilityAddTraits(shown == section ? .isSelected : [])
						.accessibilityIdentifier("settings-section-\(section.rawValue)")
					}
				}
				.padding(MasterList.inset)
			}
		}
	}

	private func isActive(_ row: SettingsRow) -> Bool {
		if case .profile(let profile) = row { model.isActive(profile) } else { false }
	}
}

private struct MasterRow: View {
	static let padding: CGFloat = 10
	static let iconWidth: CGFloat = 12
	static let spacing: CGFloat = 8

	/// A row with a name this wide: the padding on each side, the icon, and the spacing between its three parts (icon,
	/// name, spacer).
	static func width(name: CGFloat) -> CGFloat { 2 * padding + iconWidth + name + 2 * spacing }

	let row: SettingsRow
	let isActive: Bool
	let isFocused: Bool

	var body: some View {
		HStack(spacing: Self.spacing) {
			switch row {
			case .userDefaults:
				Image(systemName: "globe").frame(width: Self.iconWidth)
				Text("User Defaults")
			case .profile(let profile):
				StatusDotView(dot: isActive ? .clean : .pending)
					.frame(width: Self.iconWidth)
				Text(profile.name).lineLimit(1).truncationMode(.tail)
			case .newProfile:
				Image(systemName: "plus").frame(width: Self.iconWidth)
				Text("New Profile…").foregroundStyle(.secondary)
			}
			Spacer(minLength: 0)
		}
		.padding(.horizontal, Self.padding)
		.padding(.vertical, 7)
		.background(isFocused ? AnyShapeStyle(.selection) : AnyShapeStyle(.clear), in: .rect(cornerRadius: 6))
		.contentShape(.rect)
	}

	static func identifier(_ row: SettingsRow) -> String {
		switch row {
		case .userDefaults: "settings-row-user-defaults"
		case .profile(let profile): "settings-row-profile-\(profile.name)"
		case .newProfile: "settings-row-new-profile"
		}
	}
}

private struct DetailPanel: View {
	let model: SettingsHubModel

	var body: some View {
		if model.loaded {
			ScrollView {
				VStack(alignment: .leading, spacing: 14) {
					switch model.focusedRow {
					case .userDefaults, .profile:
						AgentPromptDetail(model: model)
						if let scope = model.scope, let appScope = model.appScope {
							ScopeCards(model: model, scope: scope, appScope: appScope)
						}
					case .newProfile:
						if let form = model.form { ProfileFormView(model: form) }
					}
				}
				.padding(20)
				.frame(maxWidth: model.section == .agentPrompt ? .infinity : 760, alignment: .leading)
				.frame(maxWidth: .infinity, alignment: .leading)
			}
			.accessibilityIdentifier("settings-detail-scroll")
		} else {
			Color.clear
		}
	}
}

/// The sections editor in the Agent system prompt section, as the Prompt Sections page has it.
private struct AgentPromptDetail: View {
	let model: SettingsHubModel

	/// The height of each editor, whose list shows ten rows without scrolling, under two groups' titles and over the
	/// list's buttons: constant, whatever the window's size. The heights are measured, as `List` doesn't tell them.
	private static let editorHeight: CGFloat = {
		let row: CGFloat = 38, groupTitle: CGFloat = 30, buttons: CGFloat = 31
		return 10 * row + 2 * groupTitle + buttons
	}()

	var body: some View {
		if model.section == .agentPrompt, let sections = model.promptSections {
			Text("Prompt sections").font(.headline)
			PromptSectionsView(model: sections, embedded: true)
				.frame(height: Self.editorHeight)
				.background(.background)
				.overlay(RoundedRectangle(cornerRadius: 10).stroke(.separator))
				.accessibilityIdentifier("settings-agent-prompt-editor")
			if let templates = model.promptTemplates {
				Text("Prompt templates").font(.headline).padding(.top, 10)
				Text("What a template is made of: the sections an agent's instructions list, in order. An agent uses one template, and a new one starts with the default.")
					.font(.callout).foregroundStyle(.secondary)
				PromptTemplatesView(model: templates, agent: model.scope?.agent)
					.frame(height: Self.editorHeight)
					.background(.background)
					.overlay(RoundedRectangle(cornerRadius: 10).stroke(.separator))
					.accessibilityIdentifier("settings-agent-prompt-templates")
			}
		}
	}
}

/// A settings section's row in the master list.
private struct SectionRow: View {
	let section: SettingsSection
	let isSelected: Bool

	var body: some View {
		HStack(spacing: MasterRow.spacing) {
			Image(systemName: section.symbol).frame(width: MasterRow.iconWidth)
			Text(section.rawValue)
			Spacer(minLength: 0)
		}
		.font(.body)
		.padding(.horizontal, MasterRow.padding)
		.padding(.vertical, 7)
		// The section shown is marked in the accent color, where a profile's focused row is marked in the sidebar's grey:
		// two choices, two looks.
		.foregroundStyle(isSelected ? AnyShapeStyle(.white) : section == .deleteProfile ? AnyShapeStyle(.red) : AnyShapeStyle(.primary))
		.background(isSelected ? AnyShapeStyle(Color.accentColor) : AnyShapeStyle(.clear), in: .rect(cornerRadius: 6))
		.contentShape(.rect)
	}
}

/// A profile's repos.
private struct ReposCard: View {
	let profile: Profile
	let repos: [RepoInfo]?

	var body: some View {
		SettingsCard(title: "Repos") {
			if let repos {
				if repos.isEmpty {
					Text("No repos yet — clone one into \(profile.path)/repos/").foregroundStyle(.secondary)
				} else {
					RepoGrid(repos: repos)
				}
			} else {
				Text("Loading...").foregroundStyle(.secondary)
			}
		}
	}
}

/// The one way to delete a profile, which asks first.
private struct DeleteProfileCard: View {
	let profile: Profile
	let delete: () -> Void

	var body: some View {
		SettingsCard(title: "Delete \u{201C}\(profile.name)\u{201D}") {
			Text("Devora forgets the profile. Its directory, \(profile.path), and everything in it remain on disk.")
				.foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
			Button("Delete", role: .destructive, action: delete)
		}
	}
}

private struct RepoGrid: View {
	let repos: [RepoInfo]

	var body: some View {
		Grid(alignment: .leading, horizontalSpacing: 20, verticalSpacing: 6) {
			GridRow {
				Text("Repo")
				Text("Source")
				Text("Path")
			}
			.font(.caption.weight(.semibold))
			.foregroundStyle(.secondary)
			Divider()
			ForEach(repos, id: \.path) { repo in
				GridRow {
					Text(repo.name)
					Text(repo.source).foregroundStyle(.secondary)
					Text(repo.path).font(.callout.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
				}
			}
		}
	}
}

/// A titled card of the detail panel, as Ember's `SettingsCard`.
struct SettingsCard<Content: View>: View {
	let title: String
	@ViewBuilder let content: Content

	var body: some View {
		VStack(alignment: .leading, spacing: 12) {
			Text(title).font(.headline)
			content
		}
		.padding(14)
		.frame(maxWidth: .infinity, alignment: .leading)
		.background(.background.secondary, in: .rect(cornerRadius: 10))
		.overlay(RoundedRectangle(cornerRadius: 10).stroke(.separator))
	}
}

/// A setting's row in a card: its label, with a muted hint under it, beside its control and what is said of it.
struct SettingRow<Label: View, Content: View>: View {
	@ViewBuilder let label: Label
	@ViewBuilder let content: Content

	var body: some View {
		HStack(alignment: .top, spacing: 12) {
			// As wide as the longest hint, the name of a tier's environment variable.
			VStack(alignment: .leading, spacing: 2) { label }.frame(width: 200, alignment: .leading)
			VStack(alignment: .leading, spacing: 6) { content }
			Spacer(minLength: 0)
		}
	}
}

extension SettingRow where Label == TupleView<(Text, Text?)> {
	init(_ label: String, hint: String? = nil, @ViewBuilder content: () -> Content) {
		self.init(
			label: {
				Text(label)
				hint.map { Text($0).font(.caption).foregroundStyle(.secondary) }
			}, content: content)
	}
}

/// The settings cards of the shown section: the focused row's, and the app's, which every row shows alike. The cards of
/// each share its settings and the focus of its inputs.
private struct ScopeCards: View {
	let model: SettingsHubModel
	let scope: ConfigSettingsModel
	let appScope: ConfigSettingsModel
	@FocusState private var focus: String?
	@FocusState private var appFocus: String?

	private var profile: Profile? {
		if case .profile(let profile) = model.focusedRow { profile } else { nil }
	}

	var body: some View {
		Group {
			switch model.section {
			case .general, .agentTools, .lookAndFeel:
				configCards
			case .repos:
				if let profile { Button("Clone Repo") { model.cloneRepo(into: profile) } }
				configCards
				if let profile { ReposCard(profile: profile, repos: model.repos[profile.path]) }
				if let bases = scope.bases { KnowledgeBasesCard(model: bases) }
			case .models:
				if let claude = scope.claude {
					ClaudeSettingsCard(model: claude, part: .tiers)
					ClaudeSettingsCard(model: claude, part: .claudeCode, agent: scope.agent)
				}
				if let models = scope.models { ModelEntriesCard(model: models) }
			case .agentPrompt:
				if let agent = scope.agent {
					SettingsCard(title: "Variables") { AgentSettingsFields(model: agent, part: .variables) }
					if agent.canPreview { AgentPromptPreview(model: agent) }
				}
			case .deleteProfile:
				if let profile { DeleteProfileCard(profile: profile) { model.delete(profile) } }
			}
		}
		.syncedFocus(Bindable(scope).focusedKey, $focus)
		.syncedFocus(Bindable(appScope).focusedKey, $appFocus)
	}

	private var configCards: some View {
		ForEach(ConfigCard.all.filter { $0.section == model.section }, id: \.title) { card in
			let scope = card.isAppWide ? appScope : scope
			SettingsCard(title: card.title) {
				if card.isAppWide {
					Text("The same in every profile.").font(.caption).foregroundStyle(.secondary)
				}
				if scope.settings == nil {
					Text("Loading...").foregroundStyle(.secondary)
				} else {
					ForEach(card.fields.filter(scope.isVisible), id: \.key) { field in
						ConfigRow(field: field, scope: scope, focus: card.isAppWide ? $appFocus : $focus)
					}
					if card.title == ConfigCard.taskTracker.title, scope.usesAsana, let token = scope.asana {
						AsanaTokenRow(model: token)
					}
				}
			}
		}
	}
}

private struct ConfigRow: View {
	let field: ConfigField
	let scope: ConfigSettingsModel
	var focus: FocusState<String?>.Binding

	var body: some View {
		SettingRow(field.label, hint: field.hint) {
			control
			if let problem {
				Text(problem).font(.caption).foregroundStyle(.red)
					.accessibilityIdentifier("config-problem-\(field.key)")
			}
			if let note = field.note {
				Text(note).font(.caption).foregroundStyle(.secondary)
			}
		}
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier("config-row-\(field.key)")
		.task(id: checkedValue) { await check(checkedValue) }
	}

	@State private var problem: String?

	private var checkedValue: String? {
		guard field.problem != nil, case .text(let value)? = scope.resolved(field.key) else { return nil }
		return value
	}

	/// Checked once per value, off the main actor: a check may read the file system, and the body runs at every update.
	private func check(_ value: String?) async {
		guard let check = field.problem, let value else {
			problem = nil
			return
		}
		problem = await Task.detached { check(value) }.value
	}

	@ViewBuilder private var control: some View {
		let key = field.key
		switch field.kind {
		case .text(let placeholder, let whitespace):
			let mode = scope.textMode(key)
			segments(TextMode.allCases, selection: mode, label: \.label) { scope.selectTextMode($0, for: key) }
			if mode == .set {
				HStack(spacing: 6) {
					TextField(placeholder, text: Binding(get: { scope.inputText(key) }, set: { scope.edit(key, to: $0) }))
						.textFieldStyle(.roundedBorder)
						.frame(maxWidth: 340)
						.focused(focus, equals: key)
						.onSubmit { scope.commit(key, whitespace: whitespace) }
						.accessibilityIdentifier("config-input-\(key)")
					if scope.showsSave(key, whitespace: whitespace) {
						Button { scope.commit(key, whitespace: whitespace) } label: {
							Image(systemName: "square.and.arrow.down")
						}
						.help("Save")
						.accessibilityLabel("Save")
						.accessibilityIdentifier("config-save-\(key)")
					}
				}
			} else {
				inheritedHint
			}
		case .bool:
			let choice = scope.boolChoice(key)
			segments(BoolChoice.allCases, selection: choice, label: \.label) { scope.selectBool($0, for: key) }
			if choice == .default { inheritedHint }
		case .choice(let options):
			let chosen = scope.chosenOption(options, for: key)
			segments(options, selection: chosen ?? options[0], label: \.label) { scope.selectOption($0, for: key) }
			if chosen?.value == nil { inheritedHint }
		}
	}

	@ViewBuilder private var inheritedHint: some View {
		if let hint = scope.inheritedHint(field) {
			Text(hint)
				.font(.callout)
				.foregroundStyle(.secondary)
				.accessibilityIdentifier("config-hint-\(field.key)")
		}
	}

	private func segments<Segment: Hashable>(
		_ all: [Segment], selection: Segment, label: KeyPath<Segment, String>, select: @escaping (Segment) -> Void
	) -> some View {
		Picker(field.label, selection: Binding(get: { selection }, set: { if $0 != selection { select($0) } })) {
			ForEach(all, id: \.self) { Text($0[keyPath: label]).tag($0) }
		}
		.pickerStyle(.segmented)
		.labelsHidden()
		.fixedSize()
		.accessibilityIdentifier("config-segments-\(field.key)")
	}
}
