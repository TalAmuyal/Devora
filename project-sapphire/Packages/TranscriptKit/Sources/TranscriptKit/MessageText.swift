import AppKit
import SwiftUI

/// A message's Markdown in one read-only text view (`MessageTextView`), so that a selection runs across all of it
/// (ADR-014): the transcript's user bubbles, replies and thinking, and the inbox's messages.
struct MessageText: NSViewRepresentable {
	let blocks: [MarkdownBlock]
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
		let source = Source(blocks: blocks, theme: theme, diagrams: diagrams, scheme: scheme)
		guard view.source != source else { return }
		view.source = source
		view.show(
			MessageAttributedText.build(blocks, style: .init(theme, drawsDiagrams: diagrams != nil)),
			attachmentEnvironment: { content in
				AnyView(content.environment(\.transcriptTheme, theme).environment(\.diagrams, diagrams)
					.environment(\.colorScheme, scheme).environment(\.openURL, environment.linkOpening.action))
			},
			codeBlockFill: NSColor(theme.codeBlock), border: NSColor(theme.border), quoteEdge: NSColor(theme.quoteEdge))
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

	private var codeBlockFill = NSColor.tertiarySystemFill
	private var border = NSColor.separatorColor
	private var quoteEdge = NSColor.controlAccentColor
	/// Each code block's copy button and the sensor that tells it of the pointer, in reading order.
	private var codeBlocks: [(range: NSRange, code: String, control: CodeBlockCopyControl, sensor: PointerSensorView, button: NSView)] = []
	private var laidOutWidth: CGFloat = -1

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
		delegate = self
		// The row is one element for VoiceOver, with the message as its value (ADR-014's accessibility).
		setAccessibilityElement(false)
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
		quoteEdge: NSColor
	) {
		self.codeBlockFill = codeBlockFill
		self.border = border
		self.quoteEdge = quoteEdge
		text.enumerateAttribute(.attachment, in: NSRange(location: 0, length: text.length)) { value, _, _ in
			(value as? MessageAttachment)?.environment = attachmentEnvironment
		}
		let selection = selectedRange()
		textStorage?.setAttributedString(text)
		// A finished message keeps a selection through its row being drawn again; a streaming one loses it.
		setSelectedRange(NSMaxRange(selection) <= text.length && selection.length > 0 ? selection : NSRange(location: 0, length: 0))
		rebuildCodeBlocks(text)
		laidOutWidth = -1
		needsLayout = true
		needsDisplay = true
	}

	/// The size the text takes at `width`: its height, and its width when it needs less (a short message's bubble
	/// hugs it).
	func fittingSize(width: CGFloat) -> CGSize {
		guard let manager = textLayoutManager, let container = manager.textContainer else { return .zero }
		if container.size.width != width {
			container.size = CGSize(width: width, height: .greatestFiniteMagnitude)
		}
		manager.ensureLayout(for: manager.documentRange)
		let used = manager.usageBoundsForTextContainer
		return CGSize(width: min(width, ceil(used.maxX)), height: ceil(used.maxY))
	}

	override func layout() {
		super.layout()
		if laidOutWidth != bounds.width {
			laidOutWidth = bounds.width
			_ = fittingSize(width: bounds.width)
		}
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
				(kept.button as? NSHostingView<AnyView>)?.rootView = button(code, kept.control)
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
				for line in fragment.textLineFragments {
					let bounds = line.typographicBounds.offsetBy(dx: origin.x, dy: origin.y)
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
			let size = block.button.fittingSize
			block.button.frame = CGRect(x: fill.maxX - size.width, y: fill.minY, width: size.width, height: size.height)
		}
	}

	override func drawBackground(in rect: NSRect) {
		super.drawBackground(in: rect)
		guard let storage = textStorage else { return }
		for block in codeBlocks {
			guard let fill = fillFrame(of: block.range), fill.intersects(rect) else { continue }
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
		return CGRect(origin: .zero, size: MainActor.assumeIsolated { attachment.value.size(width: width) })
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
	var body: some View { Rectangle().fill(theme.border).frame(height: 1).padding(.vertical, 2) }
}
