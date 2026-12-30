import AppKit
import SwiftUI

/// The embedded editor: the native grid, with Neovim's command line drawn natively over its bottom row. The popup menu
/// and the messages don't fit in a composer of a few rows, so the grid view shows them in an overlay window
/// (`OverlayPresenter`).
public struct NeovimEditorView: View {
	let editor: NeovimPromptEditor
	let identifier: String
	/// What the editor is drawn on: the grid leaves its own background showing it, and reads its colours against it.
	let background: NSColor
	/// The grid view once it's made, for its owner to focus and route keys to.
	let onGridView: (GridView) -> Void
	@State private var grid = GridReference()

	public init(
		editor: NeovimPromptEditor, identifier: String, background: NSColor, onGridView: @escaping (GridView) -> Void
	) {
		self.editor = editor
		self.identifier = identifier
		self.background = background
		self.onGridView = onGridView
	}

	public var body: some View {
		let model = editor.model
		ZStack(alignment: .bottomLeading) {
			GridRepresentable(editor: editor, identifier: identifier, background: background) { view in
				grid.view = view
				onGridView(view)
			}
			if let cmdline = model.cmdline {
				CmdlineBar(cmdline: cmdline, block: model.cmdlineBlock, font: Fonts(size: GridView.fontSize).regular)
					.padding(CmdlineBar.margin)
					.accessibilityIdentifier("\(identifier)-cmdline")
			} else if !(model.showmode + model.showcmd).isEmpty {
				ModeBadge(text: [model.showmode, model.showcmd].filter { !$0.isEmpty }.joined(separator: "  "))
					.padding(CmdlineBar.margin)
					.frame(maxWidth: .infinity, alignment: .trailing)
			}
		}
		.clipped()
		// The overlay window follows the grid wherever layout moves it, which the grid view alone doesn't hear of.
		.onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { _ in grid.view?.overlayMoved() }
	}
}

@MainActor
private final class GridReference {
	weak var view: GridView?
}

private struct GridRepresentable: NSViewRepresentable {
	let editor: NeovimPromptEditor
	let identifier: String
	let background: NSColor
	let onGridView: (GridView) -> Void

	func makeNSView(context: Context) -> GridView {
		let view = GridView(editor: editor, identifier: identifier, background: background)
		onGridView(view)
		return view
	}

	func updateNSView(_ view: GridView, context: Context) {}
}

/// `ext_cmdline`: a native command line over the grid's bottom row, where Neovim's own would be.
struct CmdlineBar: View {
	static let margin: CGFloat = 4
	static let padding = EdgeInsets(top: 3, leading: 8, bottom: 3, trailing: 8)
	let cmdline: CmdlineState
	let block: [String]
	let font: CTFont

	/// Where the command line's text starts within the editor, for completion menus anchored to it.
	static func textOrigin(in grid: CGRect, cell: CGSize) -> CGPoint {
		CGPoint(x: grid.minX + margin + padding.leading, y: grid.maxY - margin - padding.bottom - cell.height)
	}

	/// The cells before the command's text, which completion columns don't count.
	static func leadingCells(_ cmdline: CmdlineState) -> Int {
		cmdline.firstc.count + cmdline.prompt.count + cmdline.indent
	}

	var body: some View {
		let utf8 = Array(cmdline.text.utf8)
		let pos = min(max(cmdline.pos, 0), utf8.count)
		let before = String(decoding: utf8[..<pos], as: UTF8.self)
		let after = String(decoding: utf8[pos...], as: UTF8.self)
		let lead = cmdline.firstc + cmdline.prompt + String(repeating: " ", count: cmdline.indent)
		VStack(alignment: .leading, spacing: 0) {
			ForEach(Array(block.enumerated()), id: \.offset) { _, line in
				Text(line).foregroundStyle(.secondary)
			}
			HStack(spacing: 0) {
				Text(lead).foregroundStyle(.secondary)
				Text(before)
				Rectangle().frame(width: 1.5).padding(.vertical, 1).foregroundStyle(.tint)
				Text((cmdline.specialChar ?? "") + after)
				Spacer(minLength: 0)
			}
			.fixedSize(horizontal: false, vertical: true)
		}
		.font(Font(font))
		.lineLimit(1)
		.padding(Self.padding)
		.glassEffect(.regular, in: .rect(cornerRadius: 8))
		.accessibilityElement(children: .ignore)
		// The label, since SwiftUI doesn't expose a value for an element that isn't a control.
		.accessibilityLabel(lead + cmdline.text)
	}
}

/// `msg_showmode` and `msg_showcmd`: the mode ("-- INSERT --", recording) and the keys of a pending command.
private struct ModeBadge: View {
	let text: String

	var body: some View {
		Text(text)
			.font(.caption.monospaced())
			.foregroundStyle(.secondary)
			.padding(.horizontal, 8)
			.padding(.vertical, 2)
			.glassEffect(.regular, in: .capsule)
			.allowsHitTesting(false)
	}
}

/// The overlay window's content: the messages above the editor, and the popup menu by its anchor.
struct NeovimOverlay: View {
	let model: NeovimEditorModel
	let geometry: OverlayGeometry
	let identifier: String

	var body: some View {
		let grid = geometry.gridFrame
		ZStack(alignment: .topLeading) {
			Color.clear
			AboveLayout(anchor: grid, gap: 6) {
				MessageStack(messages: model.messages, identifier: identifier)
			}
			if let popup = model.popup {
				PopupLayout(anchor: anchor(of: popup, grid: grid), prefersAbove: popup.grid == -1) {
					PopupMenu(popup: popup, font: Fonts(size: GridView.fontSize).regular)
						.accessibilityIdentifier("\(identifier)-popup")
				}
			}
		}
		.animation(.easeOut(duration: 0.2), value: model.messages.notices)
		.animation(.easeOut(duration: 0.15), value: model.messages.output)
	}

	/// The cell the popup's first column lines up with: the cursor's in the grid, or the command line's.
	private func anchor(of popup: PopupState, grid: CGRect) -> CGRect {
		let cell = geometry.cell
		guard popup.grid == -1 else {
			return CGRect(
				x: grid.minX + CGFloat(popup.col) * cell.width, y: grid.minY + CGFloat(popup.row) * cell.height,
				width: cell.width, height: cell.height)
		}
		let origin = CmdlineBar.textOrigin(in: grid, cell: cell)
		let lead = model.cmdline.map(CmdlineBar.leadingCells) ?? 0
		return CGRect(
			x: origin.x + CGFloat(lead + popup.col) * cell.width, y: origin.y, width: cell.width, height: cell.height)
	}
}

/// The notices, newest last, with the long-output panel above them.
private struct MessageStack: View {
	let messages: MessageArea
	let identifier: String

	var body: some View {
		VStack(alignment: .leading, spacing: 4) {
			if let output = messages.output {
				OutputPanel(output: output)
					.accessibilityIdentifier("\(identifier)-output")
					.transition(.opacity)
			}
			ForEach(messages.visibleNotices) { notice in
				Text(notice.text)
					.font(.callout.monospaced())
					.foregroundStyle(notice.severity.style)
					.padding(.horizontal, 10)
					.padding(.vertical, 5)
					.glassEffect(.regular, in: .rect(cornerRadius: 8))
					.accessibilityIdentifier("\(identifier)-notice")
					.transition(.opacity)
			}
		}
	}
}

/// Output too long for a notice. Without mouse support it can't be scrolled, so when it doesn't fit, it shows its end.
private struct OutputPanel: View {
	let output: MessageOutput

	var body: some View {
		let lines = VStack(alignment: .leading, spacing: 2) {
			ForEach(output.entries) { entry in
				Text(entry.text).foregroundStyle(entry.severity.style)
			}
		}
		.font(.callout.monospaced())
		.textSelection(.disabled)
		.frame(maxWidth: .infinity, alignment: .leading)
		.padding(10)
		ViewThatFits(in: .vertical) {
			lines
			ScrollView { lines }.defaultScrollAnchor(.bottom).scrollIndicators(.never)
		}
		.glassEffect(.regular, in: .rect(cornerRadius: 10))
		.accessibilityElement(children: .ignore)
		.accessibilityLabel(output.entries.map(\.text).joined(separator: "\n"))
	}
}

/// `ext_popupmenu`: a native completion list, which scrolls to keep its selection in view.
private struct PopupMenu: View {
	static let rowHeight: CGFloat = 20
	let popup: PopupState
	let font: CTFont

	var body: some View {
		VStack(alignment: .leading, spacing: 0) {
			ForEach(popup.visibleItems) { item in
				let selected = item.id == popup.selected
				HStack(spacing: 16) {
					Text(item.word).font(Font(font))
					Spacer(minLength: 0)
					Text([item.kind, item.menu].filter { !$0.isEmpty }.joined(separator: " "))
						.font(.caption)
						.foregroundStyle(selected ? AnyShapeStyle(.white.opacity(0.85)) : AnyShapeStyle(.secondary))
				}
				.foregroundStyle(selected ? AnyShapeStyle(.white) : AnyShapeStyle(.primary))
				.padding(.horizontal, 8)
				.frame(height: Self.rowHeight)
				.background(selected ? AnyShapeStyle(.tint) : AnyShapeStyle(.clear), in: .rect(cornerRadius: 5))
				.accessibilityElement(children: .ignore)
				.accessibilityLabel(item.word)
				.accessibilityAddTraits(selected ? .isSelected : [])
			}
		}
		.lineLimit(1)
		.frame(minWidth: 160, alignment: .leading)
		.padding(4)
		.glassEffect(.regular, in: .rect(cornerRadius: 9))
		.fixedSize()
		.accessibilityElement(children: .contain)
	}
}

extension MessageSeverity {
	var style: AnyShapeStyle {
		switch self {
		case .info: AnyShapeStyle(.primary)
		case .warning: AnyShapeStyle(.orange)
		case .error: AnyShapeStyle(.red)
		}
	}
}

/// Places its content just above `anchor`, as wide as it, with the height left above it.
private struct AboveLayout: Layout {
	let anchor: CGRect
	let gap: CGFloat

	func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
		proposal.replacingUnspecifiedDimensions()
	}

	func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
		let room = ProposedViewSize(width: anchor.width, height: max(0, anchor.minY - gap - bounds.minY))
		for subview in subviews {
			let size = subview.sizeThatFits(room)
			subview.place(
				at: CGPoint(x: bounds.minX + anchor.minX, y: bounds.minY + anchor.minY - gap - size.height),
				anchor: .topLeading, proposal: ProposedViewSize(size))
		}
	}
}

/// Places a popup menu by its anchor cell (`PopupPlacement`).
private struct PopupLayout: Layout {
	let anchor: CGRect
	let prefersAbove: Bool

	func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
		proposal.replacingUnspecifiedDimensions()
	}

	func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
		let local = CGRect(origin: .zero, size: bounds.size)
		for subview in subviews {
			let size = subview.sizeThatFits(.unspecified)
			let origin = PopupPlacement.origin(of: size, anchor: anchor, in: local, prefersAbove: prefersAbove)
			subview.place(
				at: CGPoint(x: bounds.minX + origin.x, y: bounds.minY + origin.y), anchor: .topLeading,
				proposal: ProposedViewSize(size))
		}
	}
}

/// Where a popup menu goes: on its preferred side of the anchor cell if it fits there, else the other side if that
/// fits, else the side with more room; its items line up with the anchor's column, as far as the bounds allow.
enum PopupPlacement {
	/// The menu's padding and its row's inset, so that an item's text starts at the anchor's column.
	static let textInset: CGFloat = 12

	static func origin(of size: CGSize, anchor: CGRect, in bounds: CGRect, prefersAbove: Bool) -> CGPoint {
		let above = anchor.minY - size.height
		let below = anchor.maxY
		let fitsAbove = above >= bounds.minY
		let fitsBelow = below + size.height <= bounds.maxY
		let goesAbove = if prefersAbove ? fitsAbove : fitsBelow {
			prefersAbove
		} else if prefersAbove ? fitsBelow : fitsAbove {
			!prefersAbove
		} else {
			anchor.minY - bounds.minY > bounds.maxY - anchor.maxY
		}
		let y = goesAbove ? max(bounds.minY, above) : min(below, max(bounds.minY, bounds.maxY - size.height))
		let x = min(max(bounds.minX, anchor.minX - textInset), max(bounds.minX, bounds.maxX - size.width))
		return CGPoint(x: x, y: y)
	}
}
