import SwiftUI

/// A label over a field.
struct FieldCaption: View {
	let text: String

	init(_ text: String) { self.text = text }

	var body: some View {
		Text(text).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
	}
}

/// A row of the prompt sections' or the templates' list.
struct PromptListRow<Trailing: View>: View {
	let name: String
	let detail: String
	let isProblem: Bool
	@ViewBuilder let trailing: Trailing

	var body: some View {
		HStack {
			VStack(alignment: .leading, spacing: 1) {
				Text(name)
				Text(detail).font(.caption).foregroundStyle(isProblem ? .red : .secondary)
			}
			Spacer()
			trailing
		}
		.accessibilityElement(children: .combine)
	}
}

extension View {
	/// The list beside a prompt editor. Inside Settings' card (`embedded`) the sidebar's material would show the desktop
	/// through it, which no other card does.
	func promptSidebarList(embedded: Bool) -> some View {
		listStyle(.sidebar)
			.scrollContentBackground(embedded ? .hidden : .automatic)
			.background(embedded ? AnyShapeStyle(.background.secondary) : AnyShapeStyle(.clear))
	}
}

/// A prompt editor's save button, under the editor rather than in it, so it's in view however long the content is.
/// `id` starts the accessibility identifiers.
struct PromptSaveBar: View {
	let id: String
	let isNew: Bool
	let canSave: Bool
	var refusal: String?
	let save: () -> Void

	var body: some View {
		Divider()
		HStack {
			if let refusal {
				Text(refusal).font(.callout).foregroundStyle(.red).accessibilityIdentifier("\(id)-refusal")
			}
			Spacer()
			Button(isNew ? "Add" : "Save", action: save)
				.buttonStyle(.borderedProminent)
				.disabled(!canSave)
				.accessibilityIdentifier("\(id)-save")
		}
		.padding(.horizontal, 20).padding(.vertical, 12)
	}
}

/// The agents a rename couldn't reach.
struct UnreachedAgents: View {
	let agents: [String]

	var body: some View {
		if !agents.isEmpty {
			Text("These agents couldn't follow the rename, so they show it missing: \(agents.joined(separator: ", ")).")
				.font(.callout).foregroundStyle(.orange)
		}
	}
}
