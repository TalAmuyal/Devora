import AppKit
import SwiftUI

/// Where a Copy in the transcript puts its text, and how long a code block's button says it did.
/// Every Copy goes through it, never the pasteboard directly, so that a test can redirect it.
struct CodeCopy {
	/// How long the button is a checkmark after a click.
	static let feedback: Duration = .milliseconds(1500)

	var pasteboard: @MainActor () -> NSPasteboard
	/// The wait before the checkmark goes; a test passes one it ends itself.
	var wait: @MainActor (Duration) async throws -> Void

	/// The app's: the general pasteboard. A test run (`DEVORA_TEST_MODE`) that names a pasteboard
	/// (`DEVORA_TEST_PASTEBOARD`) copies there, so no test ever overwrites the clipboard of whoever's Mac it runs on.
	static func app(environment: [String: String]) -> CodeCopy {
		let named = environment["DEVORA_TEST_MODE"] == "1" ? environment["DEVORA_TEST_PASTEBOARD"].flatMap { $0.isEmpty ? nil : $0 } : nil
		return CodeCopy(
			pasteboard: { named.map { NSPasteboard(name: NSPasteboard.Name($0)) } ?? .general },
			wait: { try await Task.sleep(for: $0) })
	}

	@MainActor
	func copy(_ text: String) {
		let pasteboard = pasteboard()
		pasteboard.clearContents()
		pasteboard.setString(text, forType: .string)
	}
}

extension EnvironmentValues {
	@Entry var codeCopy = CodeCopy.app(environment: ProcessInfo.processInfo.environment)
	/// Told of each code block's control as its block first appears; the tests' way to a block's state, which is the
	/// view's own.
	@Entry var codeBlockAppeared: (@MainActor (CodeBlockCopyControl) -> Void)? = nil
}

/// One code block's copy button: whether it shows, and what it shows after a click.
@MainActor
@Observable
final class CodeBlockCopyControl {
	var hovered = false
	/// The button was just clicked: it is a checkmark, for `CodeCopy.feedback`.
	private(set) var copied = false
	@ObservationIgnored private var reverting: Task<Void, Never>?

	/// Under the pointer, or still saying it copied.
	var shown: Bool { hovered || copied }

	/// A click: copies `text`, the block's as it is now, and shows the checkmark, starting its time over when it was
	/// already showing.
	func press(_ text: String, with copy: CodeCopy) {
		copy.copy(text)
		copied = true
		reverting?.cancel()
		reverting = Task { [weak self] in
			try? await copy.wait(CodeCopy.feedback)
			guard !Task.isCancelled else { return }
			self?.copied = false
		}
	}
}

/// The copy button at a code block's top-right corner.
struct CodeBlockCopyButton: View {
	let text: String
	@Bindable var control: CodeBlockCopyControl
	@Environment(\.codeCopy) private var copy

	var body: some View {
		Button {
			control.press(text, with: copy)
		} label: {
			Image(systemName: control.copied ? "checkmark" : "doc.on.doc")
				.font(.callout)
				.frame(width: 22, height: 20)
				// Opaque, in the page's own colors whatever the row's (a user's bubble included): a long first line runs
				// under it, and must not show through.
				.background(Color(nsColor: .windowBackgroundColor), in: RoundedRectangle(cornerRadius: 5))
				.overlay { RoundedRectangle(cornerRadius: 5).strokeBorder(Color(nsColor: .separatorColor)) }
				.contentShape(.rect)
		}
		.buttonStyle(.plain)
		.foregroundStyle(Color(nsColor: .labelColor))
		.help(control.copied ? "Copied" : "Copy code")
		.padding(4)
		.opacity(control.shown ? 1 : 0)
		.allowsHitTesting(control.shown)
		.accessibilityLabel(control.copied ? "Copied" : "Copy code")
		.accessibilityHidden(!control.shown)
		.accessibilityIdentifier("code-block-copy")
	}
}

/// Says whether the pointer is over the view it backs. SwiftUI's `onHover` hears of the pointer only when it moves, so
/// a block scrolled under a still pointer, or away from it, would keep its old answer; this asks again whenever the
/// transcript scrolls, and answers no once its row is taken out of the window.
struct PointerSensor: NSViewRepresentable {
	let changed: @MainActor (Bool) -> Void

	func makeNSView(context: Context) -> PointerSensorView { PointerSensorView() }

	func updateNSView(_ view: PointerSensorView, context: Context) { view.changed = changed }
}

final class PointerSensorView: NSView {
	/// Where the pointer really is, in the window's coordinates.
	static let systemPointer: @MainActor (NSWindow) -> NSPoint = { $0.mouseLocationOutsideOfEventStream }
	/// Where the pointer is taken to be: a test says where, and puts `systemPointer` back when it's done.
	static var pointer = systemPointer

	var changed: @MainActor (Bool) -> Void = { _ in }
	private(set) var inside = false
	private var tracking: NSTrackingArea?
	private var scrollObserver: NSObjectProtocol?

	override func updateTrackingAreas() {
		super.updateTrackingAreas()
		if let tracking { removeTrackingArea(tracking) }
		let area = NSTrackingArea(rect: .zero, options: [.mouseEnteredAndExited, .activeInActiveApp, .inVisibleRect], owner: self)
		addTrackingArea(area)
		tracking = area
		refresh()
	}

	override func mouseEntered(with event: NSEvent) { refresh() }
	override func mouseExited(with event: NSEvent) { refresh() }
	/// It only watches: clicks go to what is drawn over it.
	override func hitTest(_ point: NSPoint) -> NSView? { nil }

	override func viewDidMoveToWindow() {
		super.viewDidMoveToWindow()
		if let scrollObserver { NotificationCenter.default.removeObserver(scrollObserver) }
		scrollObserver = nil
		if window != nil, let clip = enclosingScrollView?.contentView {
			scrollObserver = NotificationCenter.default.addObserver(forName: NSView.boundsDidChangeNotification, object: clip, queue: .main) { [weak self] _ in
				MainActor.assumeIsolated { self?.refresh() }
			}
		}
		refresh()
	}

	/// Asks where the pointer is now, and tells of a change on the main actor's next turn, since this can run while
	/// SwiftUI lays the view out.
	func refresh() {
		// A view's visible rect can reach past its own bounds (views don't clip by default), so both.
		let now = window.map { !isHiddenOrHasHiddenAncestor && bounds.intersection(visibleRect).contains(convert(Self.pointer($0), from: nil)) } ?? false
		guard now != inside else { return }
		inside = now
		DispatchQueue.main.async { [weak self] in
			guard let self, inside == now else { return }
			changed(now)
		}
	}
}
