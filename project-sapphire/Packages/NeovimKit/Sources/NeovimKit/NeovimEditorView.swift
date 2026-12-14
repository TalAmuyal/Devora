import AppKit
import SwiftUI

/// The embedded editor: the native grid, with Neovim's command line, popup menu and messages drawn natively over it.
public struct NeovimEditorView: View {
	let editor: NeovimPromptEditor
	/// The grid view once it's made, for its owner to focus and route keys to.
	let onGridView: (GridView) -> Void
	private let cell = Fonts(size: 13).cell

	public init(editor: NeovimPromptEditor, onGridView: @escaping (GridView) -> Void) {
		self.editor = editor
		self.onGridView = onGridView
	}

	public var body: some View {
		ZStack(alignment: .topLeading) {
			GridRepresentable(editor: editor, onGridView: onGridView)
			if let popup = editor.model.popup {
				PopupMenu(popup: popup)
					.offset(x: CGFloat(popup.col) * cell.width, y: CGFloat(popup.row + 1) * cell.height)
			}
			VStack(alignment: .leading, spacing: 6) {
				Spacer()
				MessageList(messages: editor.model.messages)
				if let cmdline = editor.model.cmdline {
					CmdlineBar(cmdline: cmdline)
				}
			}
			.padding(8)
			.allowsHitTesting(false)
		}
		.clipped()
	}
}

private struct GridRepresentable: NSViewRepresentable {
	let editor: NeovimPromptEditor
	let onGridView: (GridView) -> Void

	func makeNSView(context: Context) -> GridView {
		let view = GridView(editor: editor)
		onGridView(view)
		return view
	}

	func updateNSView(_ view: GridView, context: Context) {}
}

/// `ext_cmdline`: a native command line instead of Neovim's last grid row.
private struct CmdlineBar: View {
	let cmdline: CmdlineState

	var body: some View {
		let utf8 = Array(cmdline.text.utf8)
		let pos = min(cmdline.pos, utf8.count)
		let before = String(decoding: utf8[..<pos], as: UTF8.self)
		let after = String(decoding: utf8[pos...], as: UTF8.self)
		HStack(spacing: 0) {
			Text(cmdline.firstc + cmdline.prompt + before)
			Rectangle().frame(width: 2, height: 16).foregroundStyle(.tint)
			Text((cmdline.specialChar ?? "") + after)
			Spacer(minLength: 0)
		}
		.font(.body.monospaced())
		.padding(.horizontal, 10)
		.padding(.vertical, 6)
		.background(.regularMaterial, in: .rect(cornerRadius: 8))
		.shadow(radius: 4)
	}
}

/// `ext_popupmenu`: a native completion list anchored under the cursor.
private struct PopupMenu: View {
	let popup: PopupState

	var body: some View {
		VStack(alignment: .leading, spacing: 0) {
			ForEach(popup.items.prefix(12)) { item in
				HStack {
					Text(item.word).font(.body.monospaced())
					Spacer(minLength: 16)
					Text(item.kind.isEmpty ? item.menu : item.kind).foregroundStyle(.secondary).font(.caption)
				}
				.padding(.horizontal, 8)
				.padding(.vertical, 2)
				.background(item.id == popup.selected ? Color.accentColor.opacity(0.35) : .clear)
			}
		}
		.frame(minWidth: 180, alignment: .leading)
		.padding(.vertical, 4)
		.background(.regularMaterial, in: .rect(cornerRadius: 6))
		.shadow(radius: 6)
		.fixedSize()
	}
}

/// `ext_messages`: messages as native notices rather than grid rows.
private struct MessageList: View {
	let messages: [MessageLine]

	var body: some View {
		ForEach(messages.suffix(4)) { message in
			Text(message.text)
				.font(.callout.monospaced())
				.foregroundStyle(message.kind.contains("err") ? .red : .primary)
				.padding(.horizontal, 10)
				.padding(.vertical, 4)
				.background(.thinMaterial, in: .rect(cornerRadius: 6))
		}
	}
}
