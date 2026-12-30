import AppKit
import SwiftUI

/// A message's Markdown in one read-only text view (`MessageTextView`), so that a selection runs across all of it
/// (ADR-014): the transcript's user bubbles, replies and thinking, and the inbox's messages.
struct MessageText: NSViewRepresentable {
	let blocks: [MarkdownBlock]
	/// The message as written, which its menu's "Copy Message as Markdown" copies.
	let markdown: String
	@Environment(\.transcriptTheme) private var theme
	@Environment(\.diagrams) private var diagrams
	@Environment(\.colorScheme) private var scheme

	/// What the text is built from: built again only when one of these changes, since a streaming reply's row is drawn
	/// again with each delta.
	struct Source: Equatable {
		let blocks: [MarkdownBlock]
		let theme: TranscriptTheme
		let diagrams: [String: DiagramOutcome]?
		let scheme: ColorScheme
	}

	func makeNSView(context: Context) -> MessageTextView {
		let view = MessageTextView()
		update(view, context: context)
		return view
	}

	func updateNSView(_ view: MessageTextView, context: Context) {
		update(view, context: context)
	}

	private func update(_ view: MessageTextView, context: Context) {
		let environment = context.environment
		view.codeCopy = environment.codeCopy
		view.codeBlockAppeared = environment.codeBlockAppeared
		view.linkOpening = environment.linkOpening
		view.markdown = markdown
		let source = Source(blocks: blocks, theme: theme, diagrams: diagrams, scheme: scheme)
		guard view.source != source else { return }
		// Only the blocks changed (a reply streaming): what's the same as before is kept, and laid out again only from
		// where it changes.
		let sameLook = view.source.map { $0.theme == theme && $0.diagrams == diagrams && $0.scheme == scheme } ?? false
		view.source = source
		view.show(
			MessageAttributedText.build(blocks, style: .init(theme, drawsDiagrams: diagrams != nil)),
			attachmentEnvironment: { content in
				AnyView(content.environment(\.transcriptTheme, theme).environment(\.diagrams, diagrams)
					.environment(\.colorScheme, scheme).environment(\.openURL, environment.linkOpening.action))
			},
			codeBlockFill: NSColor(theme.codeBlock), border: NSColor(theme.border), quoteEdge: NSColor(theme.quoteEdge),
			keepingTheSame: sameLook)
	}

	func sizeThatFits(_ proposal: ProposedViewSize, nsView view: MessageTextView, context: Context) -> CGSize? {
		view.fittingSize(width: proposal.width ?? MessageTextView.unboundedWidth)
	}
}

/// The text view a message is drawn in. It never takes the key focus: a drag still selects in it, while the composer or
/// the page keeps the keys, so typing after a selection goes where it went before.
final class MessageTextView: NSTextView, NSTextViewDelegate {
	static let unboundedWidth: CGFloat = 10_000

	fileprivate var source: MessageText.Source?
	var codeCopy = CodeCopy.app(environment: ProcessInfo.processInfo.environment)
	var codeBlockAppeared: (@MainActor (CodeBlockCopyControl) -> Void)?
	var linkOpening = LinkOpening.app(environment: ProcessInfo.processInfo.environment)
	var markdown = ""
	/// Set while the view changes its own selection, which isn't the reader starting one.
	private var settingSelection = false

	private var codeBlockFill = NSColor.tertiarySystemFill
	private var border = NSColor.separatorColor
	private var quoteEdge = NSColor.controlAccentColor
	/// Each code block's copy button and the sensor that tells it of the pointer, in reading order.
	private var codeBlocks: [(range: NSRange, code: String, control: CodeBlockCopyControl, sensor: PointerSensorView, button: NSView)] = []
	/// The text's size at each width it was asked for, until the text changes: SwiftUI asks at several widths per
	/// update (the ideal one included), and each new width lays the whole text out again.
	private var sizes: [CGFloat: CGSize] = [:]
	private var codeBlocksStale = false

	init() {
		let storage = NSTextContentStorage()
		let layout = NSTextLayoutManager()
		storage.addTextLayoutManager(layout)
		let container = NSTextContainer(size: CGSize(width: Self.unboundedWidth, height: CGFloat.greatestFiniteMagnitude))
		container.lineFragmentPadding = 0
		container.widthTracksTextView = false
		layout.textContainer = container
		super.init(frame: .zero, textContainer: container)
		isEditable = false
		isSelectable = true
		isRichText = true
		drawsBackground = false
		textContainerInset = .zero
		isVerticallyResizable = false
		isHorizontallyResizable = false
		// The links draw as the theme says; only the pointer changes over them.
		linkTextAttributes = [.cursor: NSCursor.pointingHand]
		// A selection keeps the text's own colours: the default also sets `selectedTextColor`, white in Dark, over the links.
		selectedTextAttributes = [.backgroundColor: NSColor.selectedTextBackgroundColor]
		delegate = self
		// Read by VoiceOver as text with its links, as the inbox shows it; a transcript row is one element of its own,
		// which ignores what's inside it (ADR-014's accessibility).
	}

	required init?(coder: NSCoder) { fatalError("not coded") }

	override init(frame: NSRect, textContainer: NSTextContainer?) {
		super.init(frame: frame, textContainer: textContainer)
	}

	// A click doesn't ask a view that doesn't accept it, and a call to `makeFirstResponder` is refused: a drag still selects.
	override var acceptsFirstResponder: Bool { false }
	override func becomeFirstResponder() -> Bool { false }

	func show(
		_ text: NSAttributedString, attachmentEnvironment: @escaping (AnyView) -> AnyView, codeBlockFill: NSColor, border: NSColor,
		quoteEdge: NSColor, keepingTheSame: Bool
	) {
		self.codeBlockFill = codeBlockFill
		self.border = border
		self.quoteEdge = quoteEdge
		text.enumerateAttribute(.attachment, in: NSRange(location: 0, length: text.length)) { value, _, _ in
			// Only the new build's: an attachment kept from before (`keepingTheSame`) keeps its environment and size, which
			// stay right because the look is the same.
			(value as? MessageAttachment)?.environment = attachmentEnvironment
		}
		let selection = selectedRange()
		settingSelection = true
		defer { settingSelection = false }
		if let storage = textStorage {
			let kept = keepingTheSame ? Self.sameParagraphs(storage, text) : 0
			storage.replaceCharacters(
				in: NSRange(location: kept, length: storage.length - kept),
				with: text.attributedSubstring(from: NSRange(location: kept, length: text.length - kept)))
		}
		// A selection that still fits is kept: a finished message's through its row being drawn again, a streaming one's
		// through its next delta.
		setSelectedRange(NSMaxRange(selection) <= text.length && selection.length > 0 ? selection : NSRange(location: 0, length: 0))
		if selectedRange().length == 0 { MessageSelection.ended(in: self) }
		noteBlocks(text)
		codeBlocksStale = true
		sizes = [:]
		needsLayout = true
		needsDisplay = true
	}

	/// How much of `old` `new` starts with, in whole paragraphs, text and attributes both: TextKit lays out again only
	/// what is replaced, so a long reply streaming doesn't lay all of itself out at each delta.
	static func sameParagraphs(_ old: NSAttributedString, _ new: NSAttributedString) -> Int {
		let oldString = old.string as NSString, newString = new.string as NSString
		let limit = min(oldString.length, newString.length)
		var same = 0
		while same < limit, oldString.character(at: same) == newString.character(at: same) { same += 1 }
		// Attributes can differ in the same text (a list's last item gets the list's spacing): the first run that does.
		var location = 0
		while location < same {
			var oldRun = NSRange(), newRun = NSRange()
			let oldAttributes = old.attributes(at: location, effectiveRange: &oldRun)
			let newAttributes = new.attributes(at: location, effectiveRange: &newRun)
			guard Self.same(oldAttributes, newAttributes) else { break }
			location = min(NSMaxRange(oldRun), NSMaxRange(newRun))
		}
		same = min(same, location)
		// Back to the start of its paragraph: a paragraph is laid out whole.
		guard same > 0 else { return 0 }
		let previous = oldString.range(of: "\n", options: .backwards, range: NSRange(location: 0, length: same))
		return previous.location == NSNotFound ? 0 : NSMaxRange(previous)
	}

	/// The same text with the same attributes, by `same`'s rule.
	static func alike(_ a: NSAttributedString, _ b: NSAttributedString) -> Bool {
		guard a.string == b.string else { return false }
		var location = 0
		while location < a.length {
			var aRun = NSRange(), bRun = NSRange()
			guard same(a.attributes(at: location, effectiveRange: &aRun), b.attributes(at: location, effectiveRange: &bRun)) else { return false }
			location = min(NSMaxRange(aRun), NSMaxRange(bRun))
		}
		return true
	}

	/// Attributes alike, a table, diagram or rule being the same when it shows the same (each build makes new ones).
	private static func same(_ old: [NSAttributedString.Key: Any], _ new: [NSAttributedString.Key: Any]) -> Bool {
		var old = old, new = new
		if let a = old.removeValue(forKey: .attachment) as? MessageAttachment {
			guard let b = new.removeValue(forKey: .attachment) as? MessageAttachment, a.kind == b.kind, a.secondary == b.secondary else { return false }
		}
		return (old as NSDictionary).isEqual(to: new)
	}

	/// The size the text takes at `width`: its height, and its width when it needs less (a short message's bubble
	/// hugs it).
	func fittingSize(width proposed: CGFloat) -> CGSize {
		// SwiftUI may propose no width (infinity) or none at all (zero).
		let width = proposed.isFinite ? min(max(proposed, 1), Self.unboundedWidth) : Self.unboundedWidth
		if let size = sizes[width] { return size }
		let size = laidOut(width: width)
		sizes[width] = size
		// Measured at another width than it's drawn at: drawn at its own again at the next layout.
		if bounds.width > 0, width != bounds.width { needsLayout = true }
		return size
	}

	private func laidOut(width: CGFloat) -> CGSize {
		guard let manager = textLayoutManager, let container = manager.textContainer else { return .zero }
		if container.size.width != width {
			container.size = CGSize(width: width, height: .greatestFiniteMagnitude)
		}
		manager.ensureLayout(for: manager.documentRange)
		let used = manager.usageBoundsForTextContainer
		// A code block, table or rule spans the width it's given; only text alone hugs it (a short message's bubble).
		// Asked for its ideal width (no width given), it's as wide as its text.
		let fills = (codeBlockRanges.isEmpty == false || hasAttachment) && width < Self.unboundedWidth
		return CGSize(width: fills ? width : min(width, ceil(used.maxX)), height: ceil(used.maxY) + ends.top + ends.bottom)
	}

	/// The room a code block's fill needs at the text's start and end, which TextKit's paragraph spacing leaves out
	/// there.
	private var ends: (top: CGFloat, bottom: CGFloat) = (0, 0)
	private var codeBlockRanges: [NSRange] = []
	private var hasAttachment = false

	override var textContainerOrigin: NSPoint { NSPoint(x: 0, y: ends.top) }

	private func noteBlocks(_ text: NSAttributedString) {
		codeBlockRanges = []
		hasAttachment = false
		let whole = NSRange(location: 0, length: text.length)
		text.enumerateAttribute(.messageCodeBlock, in: whole) { value, range, _ in if value != nil { codeBlockRanges.append(range) } }
		text.enumerateAttribute(.attachment, in: whole) { value, _, stop in
			if value != nil { hasAttachment = true; stop.pointee = true }
		}
		let padding = MessageAttributedText.codePadding
		ends = (
			codeBlockRanges.first?.location == 0 ? padding : 0,
			codeBlockRanges.last.map { NSMaxRange($0) >= text.length } == true ? padding : 0)
	}

	override func viewDidMoveToWindow() {
		super.viewDidMoveToWindow()
		if window == nil { MessageSelection.ended(in: self) }
		// Its code blocks' buttons, which it builds only in a window.
		if window != nil, codeBlocksStale { needsLayout = true }
	}

	override func layout() {
		super.layout()
		// Only a text view in a window has buttons: the transcript measures its rows in a view of their own, offscreen.
		if codeBlocksStale, window != nil, let text = textStorage {
			codeBlocksStale = false
			rebuildCodeBlocks(text)
		}
		// Drawn at its own width: a measurement may have laid it out at another.
		if textContainer?.size.width != bounds.width { _ = laidOut(width: bounds.width) }
		placeCodeBlockControls()
	}

	// MARK: Code blocks and quotes

	/// The code blocks' buttons, the nth block keeping the nth's control: a streaming reply is built again with each
	/// delta, and its block's hover and checkmark must last through it.
	private func rebuildCodeBlocks(_ text: NSAttributedString) {
		var found: [(NSRange, String)] = []
		text.enumerateAttribute(.messageCodeBlock, in: NSRange(location: 0, length: text.length)) { value, range, _ in
			if let code = value as? String { found.append((range, code)) }
		}
		for block in codeBlocks.dropFirst(found.count) {
			block.sensor.removeFromSuperview()
			block.button.removeFromSuperview()
		}
		codeBlocks = found.enumerated().map { index, block in
			let (range, code) = block
			if index < codeBlocks.count {
				let kept = codeBlocks[index]
				// Only the block still streaming changes: the others keep their button as it is.
				if kept.code != code { (kept.button as? NSHostingView<AnyView>)?.rootView = button(code, kept.control) }
				return (range, code, kept.control, kept.sensor, kept.button)
			}
			let control = CodeBlockCopyControl()
			let sensor = PointerSensorView()
			sensor.changed = { control.hovered = $0 }
			let host = NSHostingView(rootView: button(code, control))
			host.safeAreaRegions = []
			addSubview(sensor)
			addSubview(host)
			codeBlockAppeared?(control)
			return (range, code, control, sensor, host)
		}
	}

	/// The copy button's size, the same for every block: measured once, since measuring a hosted view is slow.
	private static var measuredButtonSize: CGSize?
	private static func buttonSize(_ button: NSView) -> CGSize {
		if let measuredButtonSize { return measuredButtonSize }
		let size = button.fittingSize
		measuredButtonSize = size
		return size
	}

	private func button(_ code: String, _ control: CodeBlockCopyControl) -> AnyView {
		AnyView(CodeBlockCopyButton(text: code, control: control).environment(\.codeCopy, codeCopy))
	}

	/// Where `range`'s lines are drawn: the union of their line fragments' typographic bounds, in the view's coordinates,
	/// without the paragraphs' spacing.
	private func frame(of range: NSRange) -> CGRect? {
		guard let manager = textLayoutManager, let storage = manager.textContentManager,
			let start = storage.location(storage.documentRange.location, offsetBy: range.location),
			let end = storage.location(start, offsetBy: range.length),
			let textRange = NSTextRange(location: start, end: end)
		else { return nil }
		var frame: CGRect?
		manager.enumerateTextLayoutFragments(from: start, options: [.ensuresLayout]) { fragment in
			guard fragment.rangeInElement.location.compare(end) == .orderedAscending else { return false }
			if fragment.rangeInElement.intersects(textRange) {
				let origin = fragment.layoutFragmentFrame.origin
				// In the view's coordinates: the container starts below the top's room.
				let offset = ends.top
				for line in fragment.textLineFragments {
					let bounds = line.typographicBounds.offsetBy(dx: origin.x, dy: origin.y + offset)
					frame = frame.map { $0.union(bounds) } ?? bounds
				}
			}
			return true
		}
		return frame
	}

	/// A code block's fill: its text's frame, widened to the text's own width and out by its padding.
	private func fillFrame(of range: NSRange) -> CGRect? {
		guard var frame = frame(of: range), let style = textStorage?.attribute(.paragraphStyle, at: range.location, effectiveRange: nil) as? NSParagraphStyle
		else { return nil }
		let left = style.headIndent - MessageAttributedText.codePadding
		frame.origin.x = left
		frame.size.width = bounds.width - left
		return frame.insetBy(dx: 0, dy: -MessageAttributedText.codePadding)
	}

	private func placeCodeBlockControls() {
		for block in codeBlocks {
			guard let fill = fillFrame(of: block.range) else { continue }
			block.sensor.frame = fill
			let size = Self.buttonSize(block.button)
			block.button.frame = CGRect(x: fill.maxX - size.width, y: fill.minY, width: size.width, height: size.height)
		}
	}

	override func drawBackground(in rect: NSRect) {
		super.drawBackground(in: rect)
		guard let storage = textStorage else { return }
		// Its blocks' ranges, not their buttons, which only a view in a window has.
		for range in codeBlockRanges {
			guard let fill = fillFrame(of: range), fill.intersects(rect) else { continue }
			let path = NSBezierPath(roundedRect: fill, xRadius: 6, yRadius: 6)
			codeBlockFill.setFill()
			path.fill()
			border.setStroke()
			let edge = NSBezierPath(roundedRect: fill.insetBy(dx: 0.5, dy: 0.5), xRadius: 6, yRadius: 6)
			edge.lineWidth = 1
			edge.stroke()
		}
		storage.enumerateAttribute(.messageQuoteDepth, in: NSRange(location: 0, length: storage.length)) { value, range, _ in
			guard let depth = value as? Int, let frame = frame(of: range), frame.intersects(rect) else { return }
			quoteEdge.setFill()
			for level in 0..<depth {
				let x = CGFloat(level) * MessageAttributedText.quoteIndent
				NSBezierPath(roundedRect: CGRect(x: x, y: frame.minY, width: 3, height: frame.height), xRadius: 1, yRadius: 1).fill()
			}
		}
	}

	// MARK: Selection, Copy and the menu

	func textViewDidChangeSelection(_ notification: Notification) {
		guard !settingSelection else { return }
		if selectedRange().length > 0 { MessageSelection.began(in: self) } else { MessageSelection.ended(in: self) }
	}

	/// Another message's selection began.
	func clearSelection() {
		settingSelection = true
		defer { settingSelection = false }
		setSelectedRange(NSRange(location: 0, length: 0))
	}

	/// Copies the selection as plain and rich text (`MessageCopy`), through `CodeCopy` as every Copy does.
	func copySelection() {
		let range = selectedRange()
		guard range.length > 0 else { return }
		codeCopy.copy(attributedString().attributedSubstring(from: range))
	}

	/// Dragging a selection out writes what a copy does (`MessageCopy`), not the drawn text with its colours.
	override var writablePasteboardTypes: [NSPasteboard.PasteboardType] { [.rtf, .string] }

	override func writeSelection(to pboard: NSPasteboard, types: [NSPasteboard.PasteboardType]) -> Bool {
		let range = selectedRange()
		guard range.length > 0 else { return false }
		let selected = attributedString().attributedSubstring(from: range)
		pboard.declareTypes([.rtf, .string], owner: nil)
		let rich = MessageCopy.rich(selected)
		if let rtf = rich.rtf(from: NSRange(location: 0, length: rich.length), documentAttributes: [:]) { pboard.setData(rtf, forType: .rtf) }
		return pboard.setString(MessageCopy.plain(selected), forType: .string)
	}

	/// No Look Up: on a link, its preview loads the page outside `LinkOpening`, and the text is the agent's, untrusted.
	override func quickLook(with event: NSEvent) {}
	override func quickLookPreviewItems(_ sender: Any?) {}

	/// The message's own menu, in place of the text view's (Look Up, Translate, Services and the rest).
	override func menu(for event: NSEvent) -> NSMenu? {
		let menu = NSMenu()
		let copy = NSMenuItem(title: "Copy", action: #selector(copySelectionFromMenu), keyEquivalent: "")
		copy.target = self
		copy.isEnabled = selectedRange().length > 0
		menu.addItem(copy)
		let whole = NSMenuItem(title: Self.copyMessage, action: #selector(copyMarkdown), keyEquivalent: "")
		whole.target = self
		menu.addItem(whole)
		menu.autoenablesItems = false
		return menu
	}

	/// The menu item that copies the whole message as it was written, here and on the rest of its row.
	static let copyMessage = "Copy Message as Markdown"

	@objc private func copySelectionFromMenu() { copySelection() }
	@objc private func copyMarkdown() { codeCopy.copy(markdown) }

	// MARK: Links

	func textView(_ textView: NSTextView, clickedOnLink link: Any, at charIndex: Int) -> Bool {
		if let url = link as? URL ?? (link as? String).flatMap(URL.init(string:)) { linkOpening.openIfAllowed(url) }
		// Handled, whatever it was: nothing else may open what an agent wrote.
		return true
	}
}

// MARK: Attachments

/// An attachment carried into `MainActor.assumeIsolated`: TextKit calls its view provider off any actor, but on the main
/// thread, where the attachment is made and used.
private struct MainThreadOnly: @unchecked Sendable {
	let value: MessageAttachment
}

/// Draws a message's table, diagram or rule as a SwiftUI view inside its text, at the text's width.
final class MessageAttachmentViewProvider: NSTextAttachmentViewProvider {
	// TextKit lays out and loads attachments' views on the main thread.
	override func loadView() {
		guard let attachment = (textAttachment as? MessageAttachment).map(MainThreadOnly.init) else { return }
		view = MainActor.assumeIsolated {
			let host = NSHostingView(rootView: attachment.value.content)
			host.safeAreaRegions = []
			return host
		}
	}

	override func attachmentBounds(
		for attributes: [NSAttributedString.Key: Any], location: any NSTextLocation, textContainer: NSTextContainer?,
		proposedLineFragment: CGRect, position: CGPoint
	) -> CGRect {
		guard let attachment = (textAttachment as? MessageAttachment).map(MainThreadOnly.init) else { return .zero }
		let indent = (attributes[.paragraphStyle] as? NSParagraphStyle)?.headIndent ?? 0
		let width = max(1, (textContainer?.size.width ?? proposedLineFragment.width) - indent)
		// On the font's descender line, not its baseline: the line is then the attachment's height, with no gap under it.
		let descender = attachment.value.kind == .rule ? 0 : (attributes[.font] as? NSFont)?.descender ?? 0
		return CGRect(origin: CGPoint(x: 0, y: descender), size: MainActor.assumeIsolated { attachment.value.size(width: width) })
	}
}

extension MessageAttachment {
	override func viewProvider(for parentView: NSView?, location: any NSTextLocation, textContainer: NSTextContainer?) -> NSTextAttachmentViewProvider? {
		let provider = MessageAttachmentViewProvider(textAttachment: self, parentView: parentView, textLayoutManager: textContainer?.textLayoutManager, location: location)
		provider.tracksTextAttachmentViewBounds = true
		return provider
	}

	/// The SwiftUI view it shows, in its message's environment.
	@MainActor var content: AnyView {
		let view: AnyView = switch kind {
		case .table(let alignments, let header, let rows):
			AnyView(MarkdownTableView(alignments: alignments, header: header, rows: rows))
		case .diagram(let source):
			AnyView(DiagramBlockView(source: source))
		case .rule:
			AnyView(RuleView())
		}
		let placed = AnyView(view.frame(maxWidth: .infinity, alignment: .leading).foregroundStyle(secondary ? AnyShapeStyle(.secondary) : AnyShapeStyle(.primary)))
		return environment?(placed) ?? placed
	}

	/// Its height at `width`, measured once per width.
	@MainActor func size(width: CGFloat) -> CGSize {
		if let measured, measured.width == width { return measured }
		let host = NSHostingView(rootView: content.frame(width: width))
		let size = CGSize(width: width, height: ceil(host.fittingSize.height))
		measured = size
		return size
	}
}

private struct RuleView: View {
	@Environment(\.transcriptTheme) private var theme
	var body: some View {
		Rectangle().fill(theme.border).frame(height: 1).padding(.vertical, (MessageAttributedText.ruleHeight - 1) / 2)
	}
}
