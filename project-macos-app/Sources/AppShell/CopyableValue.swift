import AppKit
import SwiftUI

/// Where a copy goes: the system's pasteboard in the app, a test's own in tests, so no test touches the user's.
protocol Pasteboard: Sendable {
	@MainActor func copy(_ text: String)
}

struct SystemPasteboard: Pasteboard {
	@MainActor func copy(_ text: String) {
		NSPasteboard.general.clearContents()
		NSPasteboard.general.setString(text, forType: .string)
	}
}

extension EnvironmentValues {
	@Entry var pasteboard: any Pasteboard = SystemPasteboard()
}

/// What a copy did, for the view that shows it: the value copied, and the toast's text.
@MainActor
struct CopyAction {
	let pasteboard: any Pasteboard

	/// Copies `value` and says so: the toast's text, which VoiceOver also announces.
	func callAsFunction(_ value: String) -> String {
		pasteboard.copy(value)
		let said = "Copied \(value)"
		AccessibilityNotification.Announcement(said).post()
		return said
	}
}

/// A value worth quoting elsewhere (a subscription's ID), shown in a small monospaced tag that copies it on a click: on
/// hover it shows a copy glyph and the pointing hand. Its owner shows the toast `onCopied` hands it.
struct CopyableValue: View {
	let value: String
	let onCopied: (String) -> Void
	@Environment(\.pasteboard) private var pasteboard
	@State private var hovered = false

	var body: some View {
		Button {
			onCopied(CopyAction(pasteboard: pasteboard)(value))
		} label: {
			HStack(spacing: 3) {
				Text(value).font(.system(.caption, design: .monospaced))
				Image(systemName: "doc.on.doc").font(.caption2).opacity(hovered ? 1 : 0)
			}
			.foregroundStyle(hovered ? Color.accentColor : Color.secondary)
			.padding(.horizontal, 5).padding(.vertical, 1)
			.background(
				hovered ? AnyShapeStyle(Color.accentColor.opacity(0.14)) : AnyShapeStyle(.quaternary),
				in: RoundedRectangle(cornerRadius: 4))
		}
		.buttonStyle(.plain)
		// The pointer style, not an `NSCursor` push and pop: a view that goes while hovered never gets its pop.
		.pointerStyle(.link)
		.onHover { hovered = $0 }
		.help("Copy \(value)")
		.accessibilityLabel("\(value), copy")
		.accessibilityHint("Copies \(value)")
	}
}

/// A test run's pasteboard: it keeps what was copied, and the user's clipboard is left alone.
final class RecordingPasteboard: Pasteboard, @unchecked Sendable {
	@MainActor private(set) var copied: [String] = []
	@MainActor func copy(_ text: String) { copied.append(text) }
}
