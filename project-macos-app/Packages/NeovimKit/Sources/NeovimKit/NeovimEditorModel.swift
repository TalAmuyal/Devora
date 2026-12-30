import Foundation
import Observation

/// The main grid (`ext_linegrid` without `ext_multigrid`, so floating windows are drawn into it).
public struct Grid: Sendable {
	public struct Cell: Sendable, Equatable {
		/// One grapheme, or "" for the right half of a double-width character.
		public var text: String
		public var hl: Int
	}

	public private(set) var width = 0
	public private(set) var height = 0
	private var cells: [Cell] = []

	public subscript(row: Int, col: Int) -> Cell {
		get { cells[row * width + col] }
		set { cells[row * width + col] = newValue }
	}

	public func rowText(_ row: Int) -> String {
		(0..<width).map { self[row, $0].text }.joined()
	}

	mutating func resize(width: Int, height: Int) {
		var resized = Grid()
		resized.width = width
		resized.height = height
		resized.cells = Array(repeating: Cell(text: " ", hl: 0), count: width * height)
		for row in 0..<min(height, self.height) {
			for col in 0..<min(width, self.width) { resized[row, col] = self[row, col] }
		}
		self = resized
	}

	mutating func clear() {
		cells = Array(repeating: Cell(text: " ", hl: 0), count: width * height)
	}

	/// `grid_scroll`: rows > 0 moves the region's content up.
	mutating func scroll(top: Int, bot: Int, left: Int, right: Int, rows: Int) {
		if rows > 0 {
			for row in top..<(bot - rows) {
				for col in left..<right { self[row, col] = self[row + rows, col] }
			}
		} else if rows < 0 {
			for row in stride(from: bot - 1, through: top - rows, by: -1) {
				for col in left..<right { self[row, col] = self[row + rows, col] }
			}
		}
	}
}

public struct CmdlineState: Sendable, Equatable {
	public var firstc: String
	public var prompt: String
	public var text: String
	/// Byte position of the cursor in `text`.
	public var pos: Int
	public var level: Int
	public var indent: Int
	public var specialChar: String?
}

public struct PopupState: Sendable, Equatable {
	public static let visibleRows = 12

	public var items: [PopupItem]
	/// -1 when no item is selected.
	public private(set) var selected: Int
	public var row: Int
	public var col: Int
	/// -1 for the command line's completion, anchored to the command line instead of the grid.
	public var grid: Int
	/// The first of the rows shown, which scroll only as far as it takes to keep the selection in view.
	public private(set) var firstVisible = 0

	init(items: [PopupItem], selected: Int, row: Int, col: Int, grid: Int) {
		self.items = items
		self.row = row
		self.col = col
		self.grid = grid
		self.selected = -1
		select(selected)
	}

	public var visibleItems: ArraySlice<PopupItem> {
		items[firstVisible..<min(items.count, firstVisible + Self.visibleRows)]
	}

	mutating func select(_ index: Int) {
		selected = index
		guard index >= 0 else { return }
		if index < firstVisible {
			firstVisible = index
		} else if index >= firstVisible + Self.visibleRows {
			firstVisible = index - Self.visibleRows + 1
		}
	}
}

/// Everything the editor pane renders. Grid changes are pushed to the grid view (`onGridFlush`) rather than observed,
/// so typing doesn't re-evaluate SwiftUI; the overlays (cmdline, popup menu, messages) are observed.
@MainActor
@Observable
public final class NeovimEditorModel {
	/// The command lines by level: Control+R `=` opens one inside another, and the innermost is the one shown.
	private var cmdlines: [Int: CmdlineState] = [:]
	/// The lines already entered of a multi-line command (`:function`, `:lua << EOF`).
	public private(set) var cmdlineBlock: [String] = []
	public private(set) var popup: PopupState?
	public private(set) var messages: MessageArea
	public private(set) var showmode = ""
	public private(set) var showcmd = ""
	public private(set) var modeName = "normal"

	@ObservationIgnored public private(set) var grid = Grid()
	@ObservationIgnored public private(set) var cursor = (row: 0, col: 0)
	@ObservationIgnored public private(set) var highlights: [Int: HighlightAttr] = [:]
	@ObservationIgnored public private(set) var defaultColors = (fg: UInt32(0xffffff), bg: UInt32(0), sp: UInt32(0xff0000))
	@ObservationIgnored public private(set) var cursorModes: [CursorMode] = []
	@ObservationIgnored public private(set) var modeIndex = 0
	/// Rows changed since the last flush, or nil for "everything" (resize, clear, colors).
	@ObservationIgnored private var dirtyRows: IndexSet? = IndexSet()
	/// The `msg_show` kinds of the batch so far: an `empty` message alone in its batch clears the notices.
	@ObservationIgnored private var batchMessageKinds: [String] = []
	@ObservationIgnored private var expiry: Task<Void, Never>?
	@ObservationIgnored private var expiryDeadline: ContinuousClock.Instant?
	@ObservationIgnored public var onGridFlush: ((IndexSet?) -> Void)?
	@ObservationIgnored public var onFlush: (() -> Void)?
	/// A notice that a screen reader should announce, since the overlay window it appears in is silent otherwise.
	@ObservationIgnored public var onAnnouncement: ((Notice) -> Void)?

	public init(noticeLifetime: NoticeLifetime) {
		messages = MessageArea(lifetime: noticeLifetime)
	}

	public var cursorMode: CursorMode? { modeIndex < cursorModes.count ? cursorModes[modeIndex] : nil }

	/// The palette's colours, drawn with until Neovim sends its own (the same ones), so that the grid's first frame, and
	/// the one after a change of appearance, isn't in the previous colours.
	/// Cells with highlights of their own keep the old colours until Neovim redraws them, a frame or two of mixed colours
	/// on an appearance switch, which is accepted: waiting for Neovim instead would show the old background as long.
	func assumeDefaultColors(fg: UInt32, bg: UInt32) {
		defaultColors = (fg, bg, defaultColors.sp)
		onGridFlush?(nil)
	}

	public var cmdline: CmdlineState? { cmdlines.max { $0.key < $1.key }?.value }

	/// Anything for the overlay window to show.
	public var hasOverlay: Bool { popup != nil || !messages.notices.isEmpty || messages.output != nil }

	/// A key on its way to Neovim; returns whether it was spent closing the output panel.
	func keyPressed(_ keys: String) -> Bool {
		messages.keyPressed(keys)
	}

	/// Neovim went away (shut down, or starting again): nothing it showed stays, and no fade is pending.
	func removeOverlays() {
		cmdlines = [:]
		cmdlineBlock = []
		popup = nil
		messages.removeAll()
		showmode = ""
		showcmd = ""
		scheduleExpiry()
	}

	private func scheduleExpiry() {
		let deadline = messages.nextDeadline
		guard deadline != expiryDeadline else { return }
		expiry?.cancel()
		expiryDeadline = deadline
		guard let deadline else { return }
		expiry = Task { [weak self] in
			try? await Task.sleep(until: deadline, clock: .continuous)
			guard !Task.isCancelled, let self else { return }
			self.expiryDeadline = nil
			self.messages.expire(at: .now)
			self.scheduleExpiry()
		}
	}

	func apply(_ events: [RedrawEvent]) {
		for event in events { apply(event) }
	}

	private func markAll() { dirtyRows = nil }
	private func mark(_ row: Int) { dirtyRows?.insert(row) }

	private func apply(_ event: RedrawEvent) {
		switch event {
		case .gridResize(_, let width, let height):
			grid.resize(width: width, height: height)
			markAll()
		case .gridLine(_, let row, let colStart, let runs):
			guard row < grid.height else { return }
			var col = colStart
			for run in runs {
				for _ in 0..<run.repeatCount where col < grid.width {
					grid[row, col] = Grid.Cell(text: run.text, hl: run.hl)
					col += 1
				}
			}
			mark(row)
		case .gridClear:
			grid.clear()
			markAll()
		case .gridCursorGoto(_, let row, let col):
			mark(cursor.row)
			cursor = (row, col)
			mark(row)
		case .gridScroll(_, let top, let bot, let left, let right, let rows):
			grid.scroll(top: top, bot: bot, left: left, right: right, rows: rows)
			dirtyRows?.insert(integersIn: top..<bot)
		case .hlAttrDefine(let id, let attr):
			highlights[id] = attr
			markAll()
		case .defaultColorsSet(let fg, let bg, let sp):
			defaultColors = (fg, bg, sp)
			markAll()
		case .modeInfoSet(_, let modes):
			cursorModes = modes
		case .modeChange(let name, let index):
			modeName = name
			modeIndex = index
			mark(cursor.row)
		case .cmdlineShow(let content, let pos, let firstc, let prompt, let indent, let level):
			cmdlines[level] = CmdlineState(
				firstc: firstc, prompt: prompt, text: content.map(\.text).joined(), pos: pos, level: level, indent: indent)
		case .cmdlinePos(let pos, let level):
			cmdlines[level]?.pos = pos
			cmdlines[level]?.specialChar = nil
		case .cmdlineSpecialChar(let char, _, let level):
			cmdlines[level]?.specialChar = char
		case .cmdlineHide(let level):
			cmdlines[level] = nil
			if cmdlines.isEmpty { messages.promptEnded() }
		case .cmdlineBlockShow(let lines):
			cmdlineBlock = lines
		case .cmdlineBlockAppend(let line):
			cmdlineBlock.append(line)
		case .cmdlineBlockHide:
			cmdlineBlock = []
		case .popupmenuShow(let items, let selected, let row, let col, let grid):
			popup = PopupState(items: items, selected: selected, row: row, col: col, grid: grid)
		case .popupmenuSelect(let selected):
			popup?.select(selected)
		case .popupmenuHide:
			popup = nil
		case .msgShow(let kind, let content, let replaceLast, let append, let id):
			batchMessageKinds.append(kind)
			let before = messages.notices.map(\.id)
			messages.show(
				kind: kind, text: content.map(\.text).joined(), replaceLast: replaceLast, append: append, id: id, at: .now)
			for notice in messages.notices where !before.contains(notice.id) && notice.severity != .info {
				onAnnouncement?(notice)
			}
		case .msgClear:
			messages.clearNotices()
		case .msgHistoryShow(let entries):
			messages.showHistory(entries)
		case .msgShowmode(let content):
			showmode = content.map(\.text).joined()
		case .msgShowcmd(let content):
			showcmd = content.map(\.text).joined()
		case .msgRuler:
			break
		case .flush:
			if batchMessageKinds == ["empty"] { messages.clearNotices() }
			batchMessageKinds = []
			scheduleExpiry()
			let dirty = dirtyRows
			dirtyRows = IndexSet()
			onGridFlush?(dirty)
			onFlush?()
		}
	}
}
