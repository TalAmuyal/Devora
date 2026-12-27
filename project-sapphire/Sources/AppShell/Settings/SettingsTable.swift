import SwiftUI

/// A settings card's table: its header, its rows, or what it says without any.
struct SettingsTable<Header: View, Rows: View>: View {
	/// Shown while there are no rows; nil when there are.
	let empty: String?
	@ViewBuilder let header: Header
	@ViewBuilder let rows: Rows

	var body: some View {
		VStack(spacing: 0) {
			header
			Divider()
			if let empty { Text(empty).foregroundStyle(.secondary).padding(.vertical, 10) }
			rows
		}
		.background(.background, in: .rect(cornerRadius: 6))
		.clipShape(.rect(cornerRadius: 6))
		.overlay(RoundedRectangle(cornerRadius: 6).stroke(.separator))
	}
}

extension View {
	/// A row of a `SettingsTable`: a click selects it, and a double click opens it.
	func settingsTableRow(isSelected: Bool, select: @escaping () -> Void, open: @escaping () -> Void) -> some View {
		background(isSelected ? Color.accentColor.opacity(0.22) : .clear)
			.contentShape(.rect)
			.onRowClicks(select: select, open: open)
			.accessibilityElement(children: .combine)
			.accessibilityAddTraits(isSelected ? [.isButton, .isSelected] : .isButton)
	}

	/// A sheet's field, outlined in red while its value is refused.
	func outlined(refused: Bool) -> some View {
		overlay(RoundedRectangle(cornerRadius: 6).stroke(refused ? .red : .clear, lineWidth: 1.5))
	}
}

/// The buttons under a `SettingsTable`; `id` starts their accessibility identifiers.
struct SettingsTableButtons: View {
	let id: String
	let canEdit: Bool
	let canRemove: Bool
	let add: () -> Void
	let edit: () -> Void
	let remove: () -> Void

	var body: some View {
		HStack(spacing: 8) {
			Button(action: add) { Label("Add", systemImage: "plus") }
				.accessibilityIdentifier("\(id)-add")
			Button("Edit…", action: edit).disabled(!canEdit)
				.accessibilityIdentifier("\(id)-edit")
			Button("Remove", action: remove).disabled(!canRemove)
				.accessibilityIdentifier("\(id)-remove")
		}
	}
}

/// The sheet that adds or edits a `SettingsTable`'s row: its fields, why the last save failed, and Cancel and Save.
/// `id` starts their accessibility identifiers.
struct SettingsEntrySheet<Fields: View>: View {
	let id: String
	let title: String
	let width: CGFloat
	let failure: String?
	/// Said beside the buttons.
	var note: String?
	let canSave: Bool
	let cancel: () -> Void
	let save: () -> Void
	@ViewBuilder let fields: Fields

	var body: some View {
		VStack(alignment: .leading, spacing: 14) {
			Text(title).font(.headline)
			VStack(alignment: .leading, spacing: 10) { fields }
			if let failure {
				Text(failure).font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
					.accessibilityIdentifier("\(id)-failure")
			}
			HStack {
				if let note { Text(note).font(.caption).foregroundStyle(.secondary) }
				Spacer()
				Button("Cancel", action: cancel).keyboardShortcut(.cancelAction)
					.accessibilityIdentifier("\(id)-cancel")
				Button("Save", action: save).keyboardShortcut(.defaultAction).disabled(!canSave)
					.accessibilityIdentifier("\(id)-save")
			}
		}
		.padding(20)
		.frame(width: width)
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier("\(id)-sheet")
	}
}

/// A sheet's row: its label beside its fields.
struct SheetRow<Content: View>: View {
	let label: String
	let labelWidth: CGFloat
	@ViewBuilder let content: Content

	var body: some View {
		HStack(alignment: .firstTextBaseline, spacing: 12) {
			Text(label).foregroundStyle(.secondary).frame(width: labelWidth, alignment: .leading)
			VStack(alignment: .leading, spacing: 3) { content }
		}
	}
}
