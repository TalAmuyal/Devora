import SwiftUI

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

/// A setting's choices as a segmented control, always at its natural width: squeezed on the first layout, a segmented
/// control holds its natural width on later ones, so the detail's minimum, where the Settings Hub's divider stops, would
/// change with any change in the card.
struct SettingSegments<Value: Hashable>: View {
	let label: String
	let values: [Value]
	let selected: Value
	let title: (Value) -> String
	let select: (Value) -> Void

	var body: some View {
		Picker(label, selection: Binding(get: { selected }, set: { if $0 != selected { select($0) } })) {
			ForEach(values, id: \.self) { Text(title($0)).tag($0) }
		}
		.pickerStyle(.segmented).labelsHidden()
		.fixedSize()
	}
}

/// Saves the text field it's beside.
struct SettingSaveButton: View {
	let save: () -> Void

	var body: some View {
		Button(action: save) { Image(systemName: "square.and.arrow.down") }
			.help("Save")
			.accessibilityLabel("Save")
	}
}
