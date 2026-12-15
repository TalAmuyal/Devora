import AppKit
import CoreText

/// Draws the Neovim grid with Core Text and turns keyboard and IME input into `nvim_input`.
@MainActor
public final class GridView: NSView, @preconcurrency NSTextInputClient {
	let editor: NeovimPromptEditor
	private let fonts: Fonts
	private var markedText = ""
	private var colorCache: [UInt32: CGColor] = [:]
	private var lastSize = (cols: 0, rows: 0)
	/// Where Command+V reads from; tests give it a pasteboard of their own, so they never touch the user's clipboard.
	var pasteboard = NSPasteboard.general
	/// The editor's colours for an appearance; tests stand in for the system's, since the accent colour and Increase
	/// Contrast are the user's settings.
	var resolvePalette: @MainActor (NSAppearance) -> NeovimPalette
	private lazy var overlay = OverlayPresenter(
		grid: self, model: editor.model, cell: fonts.cell, identifier: accessibilityIdentifier())
	static let fontSize: CGFloat = 13

	/// `background`: what the grid is drawn on, which it leaves showing where Neovim's own background would be.
	init(editor: NeovimPromptEditor, identifier: String, background: NSColor) {
		self.editor = editor
		self.fonts = Fonts(size: Self.fontSize)
		resolvePalette = { NeovimPalette.resolved(for: $0, background: background) }
		super.init(frame: .zero)
		setAccessibilityIdentifier(identifier)
		// Since macOS 14 views don't clip by default, and draw(_:) can get a dirty rect past the bounds: the
		// background fill painted over the neighbouring pane.
		clipsToBounds = true
		editor.model.onGridFlush = { [weak self] dirty in self?.gridFlushed(dirty) }
		// The accent colour and Increase Contrast change the system's colours without changing the appearance.
		NotificationCenter.default.addObserver(
			self, selector: #selector(systemColorsChanged), name: NSColor.systemColorsDidChangeNotification, object: nil)
		NSWorkspace.shared.notificationCenter.addObserver(
			self, selector: #selector(systemColorsChanged),
			name: NSWorkspace.accessibilityDisplayOptionsDidChangeNotification, object: nil)
	}

	/// The editor's colours follow this view's own appearance, which Devora's Appearance setting can make differ from
	/// the system's.
	private func updatePalette() {
		editor.setPalette(resolvePalette(effectiveAppearance))
	}

	@objc private func systemColorsChanged(_ notification: Notification) {
		updatePalette()
	}

	override public func viewDidChangeEffectiveAppearance() {
		super.viewDidChangeEffectiveAppearance()
		updatePalette()
	}

	@available(*, unavailable)
	required init?(coder: NSCoder) { fatalError() }

	// A text area holding the prompt's text, for accessibility and the UI tests.
	override public func isAccessibilityElement() -> Bool { true }
	override public func accessibilityRole() -> NSAccessibility.Role? { .textArea }
	override public func accessibilityValue() -> Any? { editor.text }

	override public var isFlipped: Bool { true }
	override public var acceptsFirstResponder: Bool { true }
	// Neovim's background isn't drawn: what is behind the grid shows instead, which in dark is the window tinted by the
	// wallpaper, a colour no palette can know.
	override public var isOpaque: Bool { false }

	// The cursor is drawn hollow without the focus, and the overlay window shows only with it.
	override public func becomeFirstResponder() -> Bool {
		focusChanged()
		return true
	}

	override public func resignFirstResponder() -> Bool {
		focusChanged()
		return true
	}

	/// The window's first responder changes only once these return.
	private func focusChanged() {
		needsDisplay = true
		Task { @MainActor [weak self] in self?.overlay.update() }
	}

	override public func viewDidMoveToWindow() {
		super.viewDidMoveToWindow()
		overlay.windowChanged()
	}

	override public func viewDidHide() {
		super.viewDidHide()
		overlay.update()
	}

	override public func viewDidUnhide() {
		super.viewDidUnhide()
		overlay.update()
	}

	/// Layout moved the grid within its window.
	func overlayMoved() {
		overlay.update()
	}

	override public func setFrameSize(_ newSize: NSSize) {
		super.setFrameSize(newSize)
		// Laid out at zero first: Neovim starts at the first real size.
		guard newSize.width >= fonts.cell.width, newSize.height >= fonts.cell.height else { return }
		let cols = Int(newSize.width / fonts.cell.width)
		let rows = Int(newSize.height / fonts.cell.height)
		if (cols, rows) != lastSize {
			lastSize = (cols, rows)
			// Before the first size, which starts Neovim: it starts in these colours. Out of a window too, the effective
			// appearance is the window's, since Devora's Appearance setting is the app's (`NSApp.appearance`), which
			// views and windows inherit alike.
			updatePalette()
			editor.resize(cols: cols, rows: rows)
		}
	}

	// MARK: Rendering

	private func gridFlushed(_ dirty: IndexSet?) {
		guard let dirty else {
			needsDisplay = true
			return
		}
		for row in dirty {
			setNeedsDisplay(CGRect(x: 0, y: CGFloat(row) * fonts.cell.height, width: bounds.width, height: fonts.cell.height))
		}
		let cursorRow = editor.model.cursor.row
		setNeedsDisplay(CGRect(x: 0, y: CGFloat(cursorRow) * fonts.cell.height, width: bounds.width, height: fonts.cell.height))
	}

	private func color(_ rgb: UInt32) -> CGColor {
		if let c = colorCache[rgb] { return c }
		let c = CGColor(
			srgbRed: CGFloat((rgb >> 16) & 0xff) / 255, green: CGFloat((rgb >> 8) & 0xff) / 255,
			blue: CGFloat(rgb & 0xff) / 255, alpha: 1)
		colorCache[rgb] = c
		return c
	}

	private func colors(_ hl: Int) -> (fg: UInt32, bg: UInt32, attr: HighlightAttr) {
		let model = editor.model
		let attr = model.highlights[hl] ?? HighlightAttr()
		var fg = attr.fg ?? model.defaultColors.fg
		var bg = attr.bg ?? model.defaultColors.bg
		if attr.reverse { swap(&fg, &bg) }
		return (fg, bg, attr)
	}

	override public func draw(_ dirtyRect: NSRect) {
		guard let ctx = NSGraphicsContext.current?.cgContext else { return }
		let model = editor.model
		let grid = model.grid
		let cell = fonts.cell
		ctx.textMatrix = CGAffineTransform(scaleX: 1, y: -1)

		let firstRow = max(0, Int(dirtyRect.minY / cell.height))
		let lastRow = min(grid.height - 1, Int(dirtyRect.maxY / cell.height))
		guard firstRow <= lastRow else { return }

		for row in firstRow...lastRow {
			let y = CGFloat(row) * cell.height
			var col = 0
			while col < grid.width {
				let hl = grid[row, col].hl
				var end = col + 1
				while end < grid.width, grid[row, end].hl == hl { end += 1 }
				drawRun(ctx, row: row, from: col, to: end, hl: hl, y: y)
				col = end
			}
		}
		drawCursor(ctx)
	}

	private func drawRun(_ ctx: CGContext, row: Int, from: Int, to: Int, hl: Int, y: CGFloat) {
		let grid = editor.model.grid
		let cell = fonts.cell
		let (fg, bg, attr) = colors(hl)
		if bg != editor.model.defaultColors.bg {
			// The palette's fill is translucent, and drawn so, over what is behind the grid, as the default background is.
			ctx.setFillColor(bg == editor.palette?.fill.packed ? NeovimPalette.fill.cgColor : color(bg))
			ctx.fill(CGRect(x: CGFloat(from) * cell.width, y: y, width: CGFloat(to - from) * cell.width, height: cell.height))
		}
		let font = fonts.font(bold: attr.bold, italic: attr.italic)
		let baseline = y + fonts.ascent
		// ASCII runs keep the font's own advances, which match the cell width; anything else is placed cell by cell so
		// fallback fonts (CJK, emoji) can't push later cells off the grid.
		var text = ""
		var runStart = from
		func flush(_ upTo: Int) {
			if !text.isEmpty {
				drawText(ctx, text, font: font, fg: fg, x: CGFloat(runStart) * cell.width, baseline: baseline)
			}
			text = ""
			runStart = upTo
		}
		for col in from..<to {
			let t = grid[row, col].text
			if t.utf8.count == 1, t != " " || !text.isEmpty {
				text += t
			} else {
				flush(col + 1)
				if !t.isEmpty, t != " " {
					drawText(ctx, t, font: font, fg: fg, x: CGFloat(col) * cell.width, baseline: baseline)
				}
				runStart = col + 1
			}
		}
		flush(to)
		if attr.underline || attr.undercurl || attr.strikethrough {
			ctx.setStrokeColor(color(attr.sp ?? fg))
			ctx.setLineWidth(1)
			let x0 = CGFloat(from) * cell.width, x1 = CGFloat(to) * cell.width
			let lineY = attr.strikethrough ? y + cell.height / 2 : baseline + 2
			ctx.move(to: CGPoint(x: x0, y: lineY))
			ctx.addLine(to: CGPoint(x: x1, y: lineY))
			ctx.strokePath()
		}
	}

	private func drawText(_ ctx: CGContext, _ text: String, font: CTFont, fg: UInt32, x: CGFloat, baseline: CGFloat) {
		let attributed = NSAttributedString(string: text, attributes: [
			NSAttributedString.Key(kCTFontAttributeName as String): font,
			NSAttributedString.Key(kCTForegroundColorAttributeName as String): color(fg),
		])
		let line = CTLineCreateWithAttributedString(attributed)
		ctx.textPosition = CGPoint(x: x, y: baseline)
		CTLineDraw(line, ctx)
	}

	private func drawCursor(_ ctx: CGContext) {
		let model = editor.model
		let (row, col) = model.cursor
		guard row < model.grid.height, col < model.grid.width else { return }
		let cell = fonts.cell
		let rect = CGRect(x: CGFloat(col) * cell.width, y: CGFloat(row) * cell.height, width: cell.width, height: cell.height)
		let (cellFg, cellBg, _) = colors(model.grid[row, col].hl)
		// The mode's cursor highlight (the accent), when it has one; else the cell's colours, reversed.
		let cursorAttr = model.cursorMode.flatMap { $0.attrID == 0 ? nil : model.highlights[$0.attrID] }
		let fg = cursorAttr?.bg ?? cellFg
		let bg = cursorAttr?.fg ?? cellBg

		if !markedText.isEmpty {
			// IME preedit is drawn natively at the cursor, underlined, until the input method commits it.
			let width = CGFloat(max(1, markedText.count)) * cell.width * 2
			ctx.setFillColor(color(cellBg))
			ctx.fill(CGRect(x: rect.minX, y: rect.minY, width: width, height: cell.height))
			drawText(ctx, markedText, font: fonts.font(bold: false, italic: false), fg: cellFg, x: rect.minX, baseline: rect.minY + fonts.ascent)
			ctx.setStrokeColor(color(cellFg))
			ctx.move(to: CGPoint(x: rect.minX, y: rect.maxY - 1))
			ctx.addLine(to: CGPoint(x: rect.minX + width, y: rect.maxY - 1))
			ctx.strokePath()
			return
		}

		let focused = window?.firstResponder === self
		ctx.setFillColor(color(fg))
		switch model.cursorMode?.shape ?? .block {
		case .block where focused:
			ctx.fill(rect)
			let t = model.grid[row, col].text
			if !t.isEmpty, t != " " {
				drawText(ctx, t, font: fonts.font(bold: false, italic: false), fg: bg, x: rect.minX, baseline: rect.minY + fonts.ascent)
			}
		case .block:
			ctx.setStrokeColor(color(fg))
			ctx.stroke(rect.insetBy(dx: 0.5, dy: 0.5))
		case .vertical:
			let w = max(1, cell.width * CGFloat(model.cursorMode?.cellPercentage ?? 25) / 100)
			ctx.fill(CGRect(x: rect.minX, y: rect.minY, width: w, height: cell.height))
		case .horizontal:
			let h = max(1, cell.height * CGFloat(model.cursorMode?.cellPercentage ?? 20) / 100)
			ctx.fill(CGRect(x: rect.minX, y: rect.maxY - h, width: cell.width, height: h))
		}
	}

	// MARK: Input

	/// Edit ▸ Paste and Command+V, which AppKit sends here as an action: Command chords never reach `keyDown`'s keys.
	@objc public func paste(_ sender: Any?) {
		guard let text = pasteboard.string(forType: .string) else { return }
		editor.paste(text)
	}

	private func send(_ keys: String) {
		editor.input(keys)
	}

	/// Return with Control or Command, which the host plugin maps to sending in every mode.
	public enum SendChord: Sendable {
		case control, command
	}

	/// Hands Neovim a send chord, as a key in order with those typed before it. The owner's layer calls it too, since
	/// AppKit takes Control+Return as a context menu before `keyDown`. Nothing sends while input-method text is marked.
	public func send(_ chord: SendChord) -> Bool {
		guard markedText.isEmpty else { return false }
		send(chord == .control ? "<C-CR>" : "<D-CR>")
		return true
	}

	override public func keyDown(with event: NSEvent) {
		if let chord = KeyTranslator.sendChord(event), send(chord) { return }
		if markedText.isEmpty, let keys = KeyTranslator.special(event) {
			send(keys)
		} else {
			interpretKeyEvents([event])
		}
	}

	public func insertText(_ string: Any, replacementRange: NSRange) {
		let text = (string as? NSAttributedString)?.string ?? (string as? String) ?? ""
		markedText = ""
		send(text.replacingOccurrences(of: "<", with: "<lt>"))
		needsDisplay = true
	}

	override public func doCommand(by selector: Selector) {
		// Keys that interpretKeyEvents maps to editing commands but KeyTranslator didn't claim.
		let keys: String? = switch selector {
		case #selector(insertNewline(_:)): "<CR>"
		case #selector(insertTab(_:)): "<Tab>"
		case #selector(deleteBackward(_:)): "<BS>"
		case #selector(cancelOperation(_:)): "<Esc>"
		default: nil
		}
		if let keys { send(keys) }
	}

	public func setMarkedText(_ string: Any, selectedRange: NSRange, replacementRange: NSRange) {
		markedText = (string as? NSAttributedString)?.string ?? (string as? String) ?? ""
		needsDisplay = true
	}

	public func unmarkText() {
		markedText = ""
		needsDisplay = true
	}

	public func selectedRange() -> NSRange { NSRange(location: 0, length: 0) }
	public func markedRange() -> NSRange { markedText.isEmpty ? NSRange(location: NSNotFound, length: 0) : NSRange(location: 0, length: markedText.utf16.count) }
	public func hasMarkedText() -> Bool { !markedText.isEmpty }
	public func attributedSubstring(forProposedRange range: NSRange, actualRange: NSRangePointer?) -> NSAttributedString? { nil }
	public func validAttributesForMarkedText() -> [NSAttributedString.Key] { [] }
	public func characterIndex(for point: NSPoint) -> Int { NSNotFound }

	/// Where the input method's candidate window goes: under the Neovim cursor.
	public func firstRect(forCharacterRange range: NSRange, actualRange: NSRangePointer?) -> NSRect {
		let (row, col) = editor.model.cursor
		let local = CGRect(
			x: CGFloat(col) * fonts.cell.width, y: CGFloat(row) * fonts.cell.height,
			width: fonts.cell.width, height: fonts.cell.height)
		guard let window else { return local }
		return window.convertToScreen(convert(local, to: nil))
	}
}

/// Monospaced fonts and the cell size derived from them.
@MainActor
struct Fonts {
	let regular: CTFont
	let bold: CTFont
	let italic: CTFont
	let boldItalic: CTFont
	let cell: CGSize
	let ascent: CGFloat

	init(size: CGFloat) {
		let base = NSFont.monospacedSystemFont(ofSize: size, weight: .regular) as CTFont
		func variant(_ traits: CTFontSymbolicTraits) -> CTFont {
			CTFontCreateCopyWithSymbolicTraits(base, size, nil, traits, traits) ?? base
		}
		regular = base
		bold = variant(.traitBold)
		italic = variant(.traitItalic)
		boldItalic = variant([.traitBold, .traitItalic])
		var glyph = CGGlyph()
		var advance = CGSize.zero
		var m: UniChar = 0x4D  // "M"
		CTFontGetGlyphsForCharacters(base, &m, &glyph, 1)
		CTFontGetAdvancesForGlyphs(base, .horizontal, &glyph, &advance, 1)
		ascent = ceil(CTFontGetAscent(base))
		cell = CGSize(
			width: advance.width,
			height: ceil(CTFontGetAscent(base) + CTFontGetDescent(base) + CTFontGetLeading(base)) + 2)
	}

	func font(bold isBold: Bool, italic isItalic: Bool) -> CTFont {
		switch (isBold, isItalic) {
		case (true, true): boldItalic
		case (true, false): bold
		case (false, true): italic
		case (false, false): regular
		}
	}
}

/// Keys that bypass the input method and go straight to Neovim in its key notation.
enum KeyTranslator {
	static func sendChord(_ event: NSEvent) -> GridView.SendChord? {
		guard event.keyCode == 0x24 || event.keyCode == 0x4c else { return nil }
		switch event.modifierFlags.intersection([.control, .option, .shift, .command]) {
		case .control: return .control
		case .command: return .command
		default: return nil
		}
	}

	static func special(_ event: NSEvent) -> String? {
		let flags = event.modifierFlags.intersection([.control, .option, .shift, .command])
		if flags.contains(.command) { return nil }
		let named: String? = switch Int(event.keyCode) {
		case 0x24, 0x4c: "CR"
		case 0x30: "Tab"
		case 0x33: "BS"
		case 0x35: "Esc"
		case 0x75: "Del"
		case 0x7b: "Left"
		case 0x7c: "Right"
		case 0x7d: "Down"
		case 0x7e: "Up"
		case 0x73: "Home"
		case 0x77: "End"
		case 0x74: "PageUp"
		case 0x79: "PageDown"
		case 0x7a: "F1"
		case 0x78: "F2"
		case 0x63: "F3"
		case 0x76: "F4"
		default: nil
		}
		var mods = ""
		if flags.contains(.control) { mods += "C-" }
		if let named {
			if flags.contains(.shift) { mods += "S-" }
			if flags.contains(.option) { mods += "M-" }
			return "<\(mods)\(named)>"
		}
		// Control chords skip the input method; plain and Option keys go through it (dead keys, IME, emoji).
		guard flags.contains(.control), let base = event.charactersIgnoringModifiers?.lowercased(), !base.isEmpty else {
			return nil
		}
		let key = base == "<" ? "lt" : base
		return "<\(mods)\(key)>"
	}
}
