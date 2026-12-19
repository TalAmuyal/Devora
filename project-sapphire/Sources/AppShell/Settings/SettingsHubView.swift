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
				Text(" › Settings").font(.title2).foregroundStyle(.secondary)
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
	/// a profile row's fixed parts (`MasterRow`'s metrics and a two-digit repo count), measured from the fonts, so it
	/// follows the text on any machine.
	static let width: CGFloat = {
		func width(of text: String, _ style: NSFont.TextStyle) -> CGFloat {
			(text as NSString).size(withAttributes: [.font: NSFont.preferredFont(forTextStyle: style)]).width
		}
		let name = width(of: String(repeating: "n", count: nameRoomInCharacters), .body)
		let count = width(of: "99 repos", .caption1)
		return (2 * inset + MasterRow.fixedWidth(name: name, count: count)).rounded(.up)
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
						// By what the row is, not by its text, which the detail's heading repeats.
						.accessibilityIdentifier(MasterRow.identifier(row))
					}
					// The settings sections of the focused row's scope, as the macOS Settings' list.
					Divider().padding(.horizontal, MasterRow.padding).padding(.vertical, 6)
					// No section is marked for the New Profile form, which has none of a scope's settings.
					let shown: SettingsSection? = model.focusedRow == .newProfile ? nil : model.section
					ForEach(SettingsSection.allCases) { section in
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

	/// A profile's row with a name and a repo count this wide: the padding on each side, the dot, and the spacing between
	/// its four parts (dot, name, spacer, count) and as the spacer's minimum.
	static func fixedWidth(name: CGFloat, count: CGFloat) -> CGFloat {
		2 * padding + iconWidth + name + count + 4 * spacing
	}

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
				Spacer(minLength: Self.spacing)
				Text(plural(Int(profile.repoCount), "repo"))
					.font(.caption)
					.foregroundStyle(.secondary)
					.fixedSize()
			case .newProfile:
				Image(systemName: "plus").frame(width: Self.iconWidth)
				Text("New Profile…").foregroundStyle(.secondary)
			}
			// A profile's repo count sits at the row's end; the other rows' content starts at its beginning.
			if case .profile = row {} else { Spacer(minLength: 0) }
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
					case .userDefaults:
						Text("User Defaults").font(.title2.weight(.semibold))
						if model.section == .general {
							Text("Applied to every profile unless a profile overrides a setting.").foregroundStyle(.secondary)
						}
						SectionHeading(section: model.section)
						AgentPromptDetail(model: model)
						if let scope = model.scope { ScopeCards(scope: scope, section: model.section) }
					case .profile(let profile):
						if model.section == .general {
							ProfileDetailView(profile: profile, model: model)
						} else {
							Text(profile.name).font(.title2.weight(.semibold))
						}
						SectionHeading(section: model.section)
						AgentPromptDetail(model: model)
						if let scope = model.scope { ScopeCards(scope: scope, section: model.section) }
					case .newProfile:
						Text("New Profile").font(.title2.weight(.semibold))
						if let form = model.form { ProfileFormView(model: form) }
					}
				}
				.padding(20)
				.frame(maxWidth: model.section == .general ? 760 : .infinity, alignment: .leading)
				.frame(maxWidth: .infinity, alignment: .leading)
			}
			.accessibilityIdentifier("settings-detail-scroll")
		} else {
			Color.clear
		}
	}
}

/// The sections editor in the Agent Prompt section, as the Prompt Sections page has it.
private struct AgentPromptDetail: View {
	let model: SettingsHubModel

	var body: some View {
		if model.section == .agentPrompt, let sections = model.promptSections {
			Text("Prompt Sections").font(.headline).padding(.top, 4)
			PromptSectionsView(model: sections, embedded: true)
				// Short of the detail's visible height by 230 points: about 130 for the headings above it (the scope's name,
				// the section's and its line) and 100 for the next card's heading, which shows under it as a hint that the
				// section has more. A heading added above the editor adds to the 130. The editor's own lists scroll, and the
				// floor keeps it usable in a short window, where the next heading is a scroll away.
				.containerRelativeFrame(.vertical) { height, _ in max(420, height - 230) }
				.background(.background)
				.overlay(RoundedRectangle(cornerRadius: 10).stroke(.separator))
				.accessibilityIdentifier("settings-agent-prompt-editor")
			if let templates = model.promptTemplates {
				Text("Prompt Templates").font(.headline).padding(.top, 10)
				Text("What a template is made of: the sections an agent's instructions list, in order. An agent uses one template.")
					.font(.callout).foregroundStyle(.secondary)
				// As tall as its editor, whose section list grows with its rows, and never shorter than a usable list.
				PromptTemplatesView(model: templates)
					.frame(minHeight: 420)
					.background(.background)
					.overlay(RoundedRectangle(cornerRadius: 10).stroke(.separator))
					.accessibilityIdentifier("settings-agent-prompt-templates")
			}
		}
	}
}

/// The section's name at the top of the detail, with a line on what it holds.
private struct SectionHeading: View {
	let section: SettingsSection

	var body: some View {
		Text(section.rawValue).font(.title3.weight(.semibold)).accessibilityIdentifier("settings-section-title")
		if section == .agentPrompt {
			Text("What an agent's instructions are made of.")
				.font(.callout).foregroundStyle(.secondary)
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
		.foregroundStyle(isSelected ? AnyShapeStyle(.white) : AnyShapeStyle(.primary))
		.background(isSelected ? AnyShapeStyle(Color.accentColor) : AnyShapeStyle(.clear), in: .rect(cornerRadius: 6))
		.contentShape(.rect)
	}
}

private struct ProfileDetailView: View {
	let profile: Profile
	let model: SettingsHubModel

	var body: some View {
		let detail = model.details[profile.path]
		let isActive = model.isActive(profile)
		Text(profile.name).font(.title2.weight(.semibold))
		Text(profile.path).font(.callout.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
		HStack(spacing: 6) {
			if isActive { Badge(text: "active", color: .green) }
			Badge(text: plural(Int(profile.repoCount), "repo"), color: .secondary)
			if let detail {
				Badge(text: plural(detail.workspaceCount, "workspace"), color: .secondary)
				Badge(text: plural(detail.activeTaskCount, "active task"), color: .blue)
			}
		}
		HStack(spacing: 8) {
			Button("Set Active") { model.setActive(profile) }
				.buttonStyle(.borderedProminent)
				.disabled(isActive)
			Button("Clone Repo") { model.cloneRepo(into: profile) }
			Button("Delete", role: .destructive) { model.delete(profile) }
		}
		SettingsCard(title: "Repos") {
			if let detail {
				if detail.repos.isEmpty {
					Text("No repos yet — clone one into \(profile.path)/repos/").foregroundStyle(.secondary)
				} else {
					RepoGrid(repos: detail.repos)
				}
			} else {
				Text("Loading...").foregroundStyle(.secondary)
			}
		}
	}
}

private func plural(_ count: Int, _ noun: String) -> String {
	count == 1 ? "1 \(noun)" : "\(count) \(noun)s"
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

/// The settings cards of one scope and section, which share its settings and the focus of its inputs.
private struct ScopeCards: View {
	let scope: ConfigSettingsModel
	let section: SettingsSection
	@FocusState private var focus: String?

	/// The config cards of the section: the Agent card alone in Agent Prompt, every other one in General.
	private var configCards: [ConfigCard] {
		ConfigCard.all.filter { card in
			(card.title == ConfigCard.agent.title) == (section == .agentPrompt)
				&& card.fields.contains(where: scope.isVisible)
		}
	}

	var body: some View {
		if section == .general {
			if let bases = scope.bases { KnowledgeBasesCard(model: bases) }
			if let claude = scope.claude { ClaudeSettingsCard(model: claude) }
			if let models = scope.models { ModelEntriesCard(model: models) }
		}
		ForEach(configCards, id: \.title) { card in
			SettingsCard(title: card.title) {
				if scope.settings == nil {
					Text("Loading...").foregroundStyle(.secondary)
				} else {
					ForEach(card.fields.filter(scope.isVisible), id: \.key) { field in
						ConfigRow(field: field, scope: scope, focus: $focus)
					}
					if card.title == ConfigCard.agent.title, let agent = scope.agent {
						AgentSettingsFields(model: agent)
						if scope.profilePath == nil {
							Text("The prompt preview is on each profile's Agent card.")
								.font(.caption).foregroundStyle(.secondary)
						}
					}
					if card.title == ConfigCard.taskTracker.title, scope.usesAsana, let token = scope.asana {
						AsanaTokenRow(model: token)
					}
				}
			}
		}
		.syncedFocus(Bindable(scope).focusedKey, $focus)
	}
}

private struct ConfigRow: View {
	let field: ConfigField
	let scope: ConfigSettingsModel
	var focus: FocusState<String?>.Binding

	var body: some View {
		HStack(alignment: .top, spacing: 12) {
			VStack(alignment: .leading, spacing: 2) {
				Text(field.label)
				if let hint = field.hint {
					Text(hint).font(.caption).foregroundStyle(.secondary)
				}
			}
			.frame(width: 150, alignment: .leading)
			VStack(alignment: .leading, spacing: 6) {
				control
				if let problem {
					Text(problem).font(.caption).foregroundStyle(.red)
						.accessibilityIdentifier("config-problem-\(field.key)")
				}
				if let note = field.note {
					Text(note).font(.caption).foregroundStyle(.secondary)
				}
			}
			Spacer(minLength: 0)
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
