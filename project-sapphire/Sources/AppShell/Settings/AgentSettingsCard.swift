import AppKit
import CoreBindings
import Store
import SwiftUI

/// A scope's agent settings: the variables its agents' instructions are filled with, or only the compaction threshold,
/// for the Claude Code card.
struct AgentSettingsFields: View {
	enum Part { case variables, compactThreshold }

	let model: AgentSettingsModel
	let part: Part
	@FocusState private var focus: String?

	var body: some View {
		Group {
			if model.settings == nil {
				Text("Loading agent settings…").foregroundStyle(.secondary)
			} else {
				switch part {
				case .variables:
					Text("What the prompt sections' {{placeholders}} are filled with. Names use letters, digits, dots and underscores.")
						.font(.caption).foregroundStyle(.secondary)
					ForEach(AgentSettingsField.variables.filter(model.shows)) { row($0) }
					inputs
				case .compactThreshold:
					row(.compactThreshold)
				}
			}
		}
		.syncedFocus(Bindable(model).focusedKey, $focus)
	}

	private func row(_ field: AgentSettingsField) -> some View {
		SettingRow(field.label) { control(field) }
			.accessibilityElement(children: .contain)
			.accessibilityIdentifier("agent-setting-\(field.key)")
	}

	@ViewBuilder private func control(_ field: AgentSettingsField) -> some View {
		Picker(field.label, selection: Binding(
			get: { model.mode(field.key) }, set: { model.select($0, key: field.key) })) {
			ForEach(TextMode.allCases, id: \.self) { mode in Text(mode.label).tag(mode) }
		}
		.pickerStyle(.segmented).labelsHidden().fixedSize()
		.accessibilityIdentifier("agent-mode-\(field.key)")
		if model.mode(field.key) == .set {
			fieldEditor(field)
			if case .cleared? = model.entry(field.key)?.stored {
				Text("Explicitly cleared in this config. Default removes the override.")
					.font(.caption).foregroundStyle(.secondary)
			}
		}
		if let entry = model.entry(field.key) {
			Text(model.hint(entry)).font(.callout).foregroundStyle(.secondary)
				.textSelection(.enabled).lineLimit(3)
				.accessibilityIdentifier("agent-hint-\(field.key)")
		}
	}

	@ViewBuilder private func fieldEditor(_ field: AgentSettingsField) -> some View {
		let text = Binding(get: { model.input(field.key) }, set: { model.edit(field.key, $0) })
		if field.multiline {
			if field.key == "intro" {
				Text(AgentFieldLabel.introHint).font(.caption).foregroundStyle(.secondary)
					.fixedSize(horizontal: false, vertical: true)
			}
			TextEditor(text: text)
				.font(.body).frame(height: field.key == "intro" ? 170 : 85).border(.separator)
				.focused($focus, equals: field.key)
				.accessibilityIdentifier("agent-input-\(field.key)")
		} else {
			HStack {
				TextField(field.key == "compact-threshold" ? CompactThreshold.placeholder : "Template path", text: text)
					.textFieldStyle(.roundedBorder).frame(maxWidth: 340).focused($focus, equals: field.key)
					.onSubmit { model.commit(field.key) }
					.accessibilityIdentifier("agent-input-\(field.key)")
				if field.key == "template-file" {
					Button("Browse…") {
						Task {
							if let path = await AgentTemplatePicker.choose() { model.edit(field.key, path) }
						}
					}
					.accessibilityIdentifier("agent-template-browse")
				}
			}
		}
		if field.key == "compact-threshold", let note = model.thresholdNote {
			Text(note).font(.caption).foregroundStyle(.secondary)
				.accessibilityIdentifier("agent-compact-threshold-note")
		}
		if model.showsSave(field) {
			Button("Save") { model.commit(field.key) }
				.accessibilityIdentifier("agent-save-\(field.key)")
		}
	}

	@ViewBuilder private var inputs: some View {
		if model.settings?.inputsCleared == true {
			Text("This config explicitly clears the inherited variables.")
			Button("Default") { model.resetInputs() }
				.accessibilityIdentifier("agent-inputs-default")
		} else {
			ForEach(model.settings?.inputs ?? [], id: \.key) { entry in inputRow(entry) }
			Divider()
			SettingRow {
				TextField("New variable", text: Binding(get: { model.newInput.key }, set: { model.newInput.key = $0 }))
					.textFieldStyle(.roundedBorder).accessibilityIdentifier("agent-new-input-key")
			} content: {
				TextEditor(text: Binding(get: { model.newInput.value }, set: { model.newInput.value = $0 }))
					.font(.body).frame(height: 65).border(.separator).accessibilityIdentifier("agent-new-input-value")
				Button("Add variable") { model.addInput() }
					.disabled(model.newInput.key.isEmpty).accessibilityIdentifier("agent-add-input")
			}
			.disabled(model.savingInputs.contains("$new"))
		}
	}

	private func inputRow(_ entry: AgentSettingEntry) -> some View {
		SettingRow {
			if entry.stored != nil {
				TextField("Name", text: Binding(
					get: { model.inputDraft(entry).key }, set: { model.editInput(entry, key: $0) }))
					.textFieldStyle(.roundedBorder).accessibilityIdentifier("agent-map-key-\(entry.key)")
			} else {
				Text(entry.key).font(.body.monospaced())
			}
		} content: {
			TextEditor(text: Binding(
				get: { model.inputDraft(entry).value }, set: { model.editInput(entry, value: $0) }))
				.font(.body).frame(height: 65).border(.separator).accessibilityIdentifier("agent-map-value-\(entry.key)")
			HStack {
				Button("Save") { model.saveInput(entry) }.accessibilityIdentifier("agent-map-save-\(entry.key)")
				if entry.stored != nil {
					Button("Default") { model.defaultInput(entry) }.accessibilityIdentifier("agent-map-default-\(entry.key)")
				}
			}
			Text(model.hint(entry)).font(.callout).foregroundStyle(.secondary).lineLimit(3)
		}
		.disabled(model.savingInputs.contains(entry.key))
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier("agent-map-row-\(entry.key)")
	}
}

/// The instructions a new agent of the profile would get, from the saved settings.
struct AgentPromptPreview: View {
	let model: AgentSettingsModel

	var body: some View {
		SettingsCard(title: "Preview") {
			Text("A new agent's instructions, from the saved settings.").font(.caption).foregroundStyle(.secondary)
			InstructionsPreview(
				preview: model.preview, textHeight: 220, textIdentifier: "agent-settings-preview-text",
				errorIdentifier: "agent-settings-preview-error")
		}
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier("agent-settings-preview")
	}
}

enum AgentTemplatePicker {
	@MainActor
	static func choose() async -> String? {
		let panel = NSOpenPanel()
		panel.canChooseDirectories = false
		panel.canChooseFiles = true
		panel.allowsMultipleSelection = false
		panel.prompt = "Choose Template"
		let response = if let window = NSApp.keyWindow {
			await panel.beginSheetModal(for: window)
		} else {
			panel.runModal()
		}
		return response == .OK ? panel.url?.path : nil
	}
}
