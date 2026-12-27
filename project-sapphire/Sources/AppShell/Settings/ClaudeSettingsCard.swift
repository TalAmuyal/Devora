import CoreBindings
import SwiftUI

/// Claude's settings, in two cards: the model of each tier, and how Claude Code runs otherwise. One view, so that the
/// two share the focus of their inputs.
struct ClaudeSettingsCards: View {
	let model: ClaudeSettingsModel
	/// The scope's agent settings, whose compaction threshold the Claude Code card shows.
	let agent: AgentSettingsModel?
	@FocusState private var focus: String?

	var body: some View {
		VStack(alignment: .leading, spacing: 14) {
			card("Tiers", id: "claude-tiers-card") {
				combo("opus-model", "Opus", "ANTHROPIC_DEFAULT_OPUS_MODEL", modes: ClaudeMode.allCases)
				combo("sonnet-model", "Sonnet", "ANTHROPIC_DEFAULT_SONNET_MODEL", modes: ClaudeMode.allCases)
				combo("haiku-model", "Haiku", "ANTHROPIC_DEFAULT_HAIKU_MODEL", modes: ClaudeMode.allCases)
			}
			card("Claude Code", id: "claude-settings-card") {
				// The program itself: always a value, so no None.
				combo("command", "Claude Code command", "a command name or a path", modes: [.custom, .default])
				SettingRow("Effort", hint: "--effort") {
					// A menu: beside its label, a segment per level wouldn't fit the window at its narrowest.
					Picker("Effort", selection: Binding(get: { model.effort }, set: { if $0 != model.effort { model.selectEffort($0) } })) {
						ForEach(effortLabels, id: \.self) { Text($0).tag($0) }
					}
					.labelsHidden().fixedSize()
					.accessibilityIdentifier("claude-picker-effort")
					if model.effort == "Default" { hint("effort") }
					if model.effort == "None" { Text("No override — Claude Code decides").foregroundStyle(.secondary) }
				}
				combo("permission-mode", "Permission mode", "--permission-mode", modes: ClaudeMode.allCases)
				if let agent { AgentSettingsFields(model: agent, part: .compactThreshold) }
				SettingRow("Default model", hint: "ANTHROPIC_MODEL") {
					segments("default-model", ["On", "Off"], selected: model.defaultModelOn ? "On" : "Off") {
						model.setDefaultModel($0 == "On")
					}
					Text(model.defaultModelOn ? "→ opusplan" : "→ not set").foregroundStyle(.secondary)
				}
			}
		}
		.syncedFocus(Bindable(model).focusedKey, $focus)
	}

	private func card(_ title: String, id: String, @ViewBuilder fields: () -> some View) -> some View {
		SettingsCard(title: title) {
			if model.settings == nil || model.choices == nil {
				Text("Loading…").foregroundStyle(.secondary)
			} else {
				fields()
			}
		}
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier(id)
	}

	/// The core's levels, and a level a config names that the core doesn't offer, so the menu can show it.
	private var effortLabels: [String] {
		let labels = ClaudeSegments.effortLabels(model.choices)
		return labels.contains(model.effort) ? labels : labels + [model.effort]
	}

	private func combo(_ key: String, _ label: String, _ detail: String, modes: [ClaudeMode]) -> some View {
		SettingRow(label, hint: detail) {
			let mode = model.mode(key)
			segments(key, modes.map(\.label), selected: mode.label) { label in
				if let mode = ClaudeMode.allCases.first(where: { $0.label == label }) { model.select(mode, key: key) }
			}
			if mode == .custom {
				HStack(spacing: 6) {
					TextField(placeholder(key), text: Binding(get: { model.input(key) }, set: { model.edit(key, $0) }))
						.textFieldStyle(.roundedBorder)
						.frame(maxWidth: 340)
						.focused($focus, equals: key)
						.modelSuggestions(key.hasSuffix("-model") ? model.suggestions(forTier: key) : [], showsModelIDs: true)
						.onSubmit { model.commit(key) }
						.accessibilityIdentifier("claude-input-\(key)")
					if model.showsSave(key) {
						Button { model.commit(key); focus = key } label: { Image(systemName: "square.and.arrow.down") }
							.help("Save")
							.accessibilityLabel("Save")
							.accessibilityIdentifier("claude-save-\(key)")
					}
				}
				ViewThatFits(in: .horizontal) {
					HStack(spacing: 6) {
						ForEach(suggestions(key), id: \.self) { suggestion in suggestionButton(key, suggestion) }
					}
					VStack(alignment: .leading, spacing: 6) {
						ForEach(suggestions(key), id: \.self) { suggestion in suggestionButton(key, suggestion) }
					}
				}
			} else if mode == .default {
				hint(key)
			} else {
				Text("No override — Claude Code decides").foregroundStyle(.secondary)
			}
		}
	}

	private func placeholder(_ key: String) -> String {
		switch key {
		case "permission-mode": "permission mode, then Enter"
		case "command": "command or path, then Enter"
		default: "model ID, then Enter"
		}
	}

	/// The permission mode's suggestions are buttons; a model tier's are its field's menu (`modelSuggestions`), as a
	/// subscription offers too many models for buttons.
	private func suggestions(_ key: String) -> [String] {
		key == "permission-mode" ? model.choices?.permissionModeSuggestions ?? [] : []
	}

	private func suggestionButton(_ key: String, _ suggestion: String) -> some View {
		Button(suggestion) { model.edit(key, suggestion); model.commit(key); focus = key }
			.font(.caption)
			.accessibilityIdentifier("claude-suggestion-\(key)-\(suggestion)")
	}

	private func hint(_ key: String) -> some View {
		Text(model.inheritedHint(key)).foregroundStyle(.secondary).accessibilityIdentifier("claude-hint-\(key)")
	}

	private func segments(_ key: String, _ labels: [String], selected: String, select: @escaping (String) -> Void) -> some View {
		ClaudeSegments(key: key, labels: labels, selected: selected, select: select)
			.accessibilityIdentifier("claude-segments-\(key)")
	}
}

/// A Claude setting's choices as a segmented control, always at its natural width: squeezed on the first layout, a
/// segmented control holds its natural width on later ones, so the detail's minimum would change with any change in the
/// card; at its natural width it's the same on every layout, and it's what the Settings Hub's divider stops at.
struct ClaudeSegments: View {
	let key: String
	let labels: [String]
	let selected: String
	let select: (String) -> Void

	/// "Default", the core's effort levels from the highest, then "None"; the same in every scope.
	static func effortLabels(_ choices: ClaudeSettingChoices?) -> [String] {
		["Default"] + Array((choices?.effortLevels ?? []).reversed()) + ["None"]
	}

	var body: some View {
		Picker(key, selection: Binding(get: { selected }, set: { if $0 != selected { select($0) } })) {
			ForEach(labels, id: \.self) { Text($0).tag($0) }
		}
		.pickerStyle(.segmented).labelsHidden()
		.fixedSize()
	}
}

struct AsanaTokenRow: View {
	@Bindable var model: AsanaTokenModel

	var body: some View {
		SettingRow {
			Text("Asana API token")
			Text(model.isSet.map { $0 ? "Set" : "Not set" } ?? "Loading…")
				.font(.caption).foregroundStyle(.secondary)
				.accessibilityIdentifier("asana-token-status")
		} content: {
			HStack {
				SecureField("API token", text: $model.draft)
					.textFieldStyle(.roundedBorder).frame(maxWidth: 340)
					.onSubmit { model.saveToken() }
					.accessibilityIdentifier("asana-token-input")
				Button("Save") { model.saveToken() }.disabled(!model.canSave)
					.accessibilityIdentifier("asana-token-save")
				Button("Clear") { model.clearToken() }.disabled(model.isSet != true)
					.accessibilityIdentifier("asana-token-clear")
			}
			Text("Stored in your macOS keychain and shared with Debi.").font(.caption).foregroundStyle(.secondary)
		}
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier("asana-token-row")
	}
}
