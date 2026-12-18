import AppKit
import SwiftUI
import TestSupport
import Testing

@testable import TranscriptKit

/// The checkmark's wait, in the test's hands: it ends when the test fires it.
@MainActor
private final class Waits {
	private var waiting: [CheckedContinuation<Void, Never>] = []
	private(set) var asked: [Duration] = []

	var wait: @MainActor (Duration) async throws -> Void {
		{ duration in
			self.asked.append(duration)
			await withCheckedContinuation { self.waiting.append($0) }
		}
	}

	var pending: Int { waiting.count }

	func fire() { waiting.removeFirst().resume() }
}

/// A pasteboard of the test's own, so that no test touches the clipboard of whoever's Mac it runs on.
@MainActor
private func ownPasteboard() -> NSPasteboard { NSPasteboard(name: NSPasteboard.Name("devora-test-\(UUID().uuidString)")) }

@MainActor
@Suite(.timeLimit(.minutes(1)))
struct CodeBlockCopyTests {
	@Test func whatIsCopiedIsExactlyTheBlocksText() {
		let source = """
			Before.

			```swift
			func f() {
			\tlet a = 1  

			    return
			}
			```

			- In a list:

			  ```
			  ~~~
			  nested fence
			  ~~~
			  ```

			> ```sh
			> echo "quoted"
			> ```

			```mermaid
			graph TD; A-->B
			```
			"""
		let blocks = MarkdownDocument(source).codeBlocks
		#expect(blocks == [
			"func f() {\n\tlet a = 1  \n\n    return\n}",
			"~~~\nnested fence\n~~~",
			"echo \"quoted\"",
			"graph TD; A-->B",
		])
		let pasteboard = ownPasteboard()
		defer { pasteboard.releaseGlobally() }
		let copy = CodeCopy(pasteboard: { pasteboard }, wait: { _ in })
		copy.copy(blocks[0])
		#expect(pasteboard.string(forType: .string) == blocks[0], "tabs, trailing spaces and blank lines as written, no fence, no final newline")
		copy.copy(blocks[1])
		#expect(pasteboard.string(forType: .string) == blocks[1], "a copy replaces what was there")
	}

	@Test func aClickCopiesAndShowsTheCheckmarkForItsTimeEvenWithThePointerGone() async throws {
		let pasteboard = ownPasteboard()
		defer { pasteboard.releaseGlobally() }
		let waits = Waits()
		let copy = CodeCopy(pasteboard: { pasteboard }, wait: waits.wait)
		let control = CodeBlockCopyControl()
		#expect(!control.shown, "at rest, no button")
		control.hovered = true
		#expect(control.shown && !control.copied)
		control.press("let a = 1", with: copy)
		#expect(pasteboard.string(forType: .string) == "let a = 1")
		#expect(control.copied)
		control.hovered = false
		#expect(control.shown, "the checkmark stays for its time")
		try await eventually { waits.pending == 1 }
		#expect(waits.asked == [.milliseconds(1500)])
		waits.fire()
		try await eventually { !control.copied }
		#expect(!control.shown)
	}

	@Test func aSecondClickCopiesTheTextAsItIsThenAndStartsTheCheckmarksTimeOver() async throws {
		let pasteboard = ownPasteboard()
		defer { pasteboard.releaseGlobally() }
		let waits = Waits()
		let copy = CodeCopy(pasteboard: { pasteboard }, wait: waits.wait)
		let control = CodeBlockCopyControl()
		control.press("let a", with: copy)
		try await eventually { waits.pending == 1 }
		// A streaming block has more text by the second click.
		control.press("let a = 1", with: copy)
		#expect(pasteboard.string(forType: .string) == "let a = 1")
		try await eventually { waits.pending == 2 }
		waits.fire()
		// The first click's time is up, and it was cancelled: the second's still runs.
		await Task.yield()
		#expect(control.copied)
		waits.fire()
		try await eventually { !control.copied }
	}

	@Test func onlyATestRunCopiesToAPasteboardItNames() {
		let name = "devora-test-\(UUID().uuidString)"
		#expect(CodeCopy.app(environment: [:]).pasteboard() === NSPasteboard.general)
		#expect(CodeCopy.app(environment: ["DEVORA_TEST_PASTEBOARD": name]).pasteboard() === NSPasteboard.general)
		#expect(CodeCopy.app(environment: ["DEVORA_TEST_MODE": "1"]).pasteboard() === NSPasteboard.general)
		let named = CodeCopy.app(environment: ["DEVORA_TEST_MODE": "1", "DEVORA_TEST_PASTEBOARD": name]).pasteboard()
		defer { named.releaseGlobally() }
		#expect(named.name.rawValue == name)
	}
}

/// The button's hover and state in a real view tree, offscreen. The pointer is where the tests say (one global seam),
/// so the suite runs one test at a time, and each test gives the pointer back. A suite running beside it reads the seam
/// only through blocks of its own, whose hover it doesn't look at.
@MainActor
@Suite(.serialized, .timeLimit(.minutes(1)))
struct CodeBlockHoverTests {
	private final class Shown {
		let window: NSWindow
		let scroll: NSScrollView
		var controls: [CodeBlockCopyControl] = []
		/// Where the tests' pointer is, in the window's coordinates; far away at first.
		var pointer = NSPoint(x: -1000, y: -1000)

		init(window: NSWindow, scroll: NSScrollView) {
			self.window = window
			self.scroll = scroll
		}

		@MainActor
		var sensors: [PointerSensorView] {
			var found: [PointerSensorView] = []
			func walk(_ view: NSView) {
				if let sensor = view as? PointerSensorView { found.append(sensor) }
				view.subviews.forEach(walk)
			}
			walk(scroll)
			// Top to bottom, as the blocks are.
			return found.sorted { $0.convert(NSPoint.zero, to: nil).y > $1.convert(NSPoint.zero, to: nil).y }
		}

		/// Puts the pointer at the middle of `sensor`'s block, without moving it: nothing tells the block.
		@MainActor
		func rest(over sensor: PointerSensorView) {
			pointer = sensor.convert(NSPoint(x: sensor.bounds.midX, y: sensor.bounds.midY), to: nil)
		}

		/// Closes the window and gives the pointer back to the system, for the suites that run after.
		@MainActor
		func close() {
			window.close()
			PointerSensorView.pointer = PointerSensorView.systemPointer
		}

		@MainActor
		func scroll(to y: CGFloat) {
			scroll.contentView.setBoundsOrigin(NSPoint(x: 0, y: y))
			scroll.reflectScrolledClipView(scroll.contentView)
		}
	}

	/// `rows` of Markdown, one hosting view each, stacked in a scroll view 300 pt tall, as the transcript's rows are.
	private func shown(_ rows: [String]) async throws -> Shown {
		let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 500, height: 300), styleMask: [.titled], backing: .buffered, defer: false)
		window.isReleasedWhenClosed = false
		let scroll = NSScrollView(frame: window.contentView!.bounds)
		scroll.contentView.postsBoundsChangedNotifications = true
		let shown = Shown(window: window, scroll: scroll)
		PointerSensorView.pointer = { [weak shown] _ in shown?.pointer ?? NSPoint(x: -1000, y: -1000) }
		let stack = NSStackView()
		stack.orientation = .vertical
		stack.alignment = .leading
		for row in rows {
			let host = NSHostingView(
				rootView: MessageText(blocks: MarkdownDocument(row).blocks, markdown: row).frame(width: 480, alignment: .leading)
					.environment(\.codeBlockAppeared) { [weak shown] in shown?.controls.append($0) })
			stack.addArrangedSubview(host)
		}
		stack.frame = NSRect(origin: .zero, size: stack.fittingSize)
		let document = FlippedView(frame: stack.frame)
		document.addSubview(stack)
		scroll.documentView = document
		window.contentView!.addSubview(scroll)
		window.layoutIfNeeded()
		let blocks = rows.filter { $0.contains("```") }.count
		try await eventually { shown.controls.count == blocks && shown.sensors.count == blocks }
		return shown
	}

	private final class FlippedView: NSView {
		override var isFlipped: Bool { true }
	}

	private let filler = (0..<30).map { "Paragraph \($0)." }.joined(separator: "\n\n")

	@Test func thePointerOverABlockShowsItsButtonAndOnlyThatBlocks() async throws {
		let shown = try await shown(["```\nfirst\n```", "```\nsecond\n```"])
		defer { shown.close() }
		let sensors = shown.sensors
		#expect(shown.controls.allSatisfy { !$0.shown })
		shown.rest(over: sensors[0])
		sensors.forEach { $0.refresh() }
		try await eventually { shown.controls.filter(\.hovered).count == 1 }
		shown.rest(over: sensors[1])
		sensors.forEach { $0.refresh() }
		try await eventually { sensors[1].inside && !sensors[0].inside }
		try await eventually { shown.controls.filter(\.hovered).count == 1 }
	}

	/// The pointer doesn't move, so nothing would tell SwiftUI's own hover: the transcript's scroll does.
	@Test func aBlockScrolledAwayUnderAStillPointerHidesItsButtonAndOneScrolledUnderItShowsIt() async throws {
		let shown = try await shown(["```\nfirst\n```", filler, "```\nlast\n```"])
		defer { shown.close() }
		let sensors = shown.sensors
		shown.scroll(to: 0)
		shown.rest(over: sensors[0])
		sensors[0].refresh()
		try await eventually { sensors[0].inside }
		// Scrolled to the end: the first block leaves, and the last arrives where the pointer rests.
		let end = shown.scroll.documentView!.frame.height - 300
		let lastTop = sensors[1].convert(NSPoint.zero, to: nil).y
		shown.scroll(to: end)
		try await eventually { !sensors[0].inside }
		#expect(lastTop != sensors[1].convert(NSPoint.zero, to: nil).y, "the last block moved with the scroll")
		shown.rest(over: sensors[1])
		shown.scroll(to: end - 1)
		try await eventually { sensors[1].inside }
		try await eventually { shown.controls.filter(\.hovered).count == 1 }
	}

	/// A row the table takes away for reuse leaves the window: its block's button doesn't stay showing.
	@Test func aBlockTakenOutOfTheWindowIsNoLongerUnderThePointer() async throws {
		let shown = try await shown(["```\nonly\n```"])
		defer { shown.close() }
		let sensor = shown.sensors[0]
		shown.rest(over: sensor)
		sensor.refresh()
		try await eventually { shown.controls[0].hovered }
		sensor.superview?.superview?.removeFromSuperview()
		sensor.removeFromSuperview()
		try await eventually { !sensor.inside }
	}

	/// A streaming reply's row is given a new view with every delta, as `TranscriptCell.show` does: the block's hover
	/// and its checkmark are the block's own, and last through it.
	@Test func aBlocksStateLastsThroughItsRowsUpdates() async throws {
		let pasteboard = ownPasteboard()
		defer { pasteboard.releaseGlobally() }
		let waits = Waits()
		var controls: [CodeBlockCopyControl] = []
		func row(_ text: String) -> some View {
			MessageText(blocks: MarkdownDocument(text).blocks, markdown: text).frame(width: 480, alignment: .leading)
				.environment(\.codeCopy, CodeCopy(pasteboard: { pasteboard }, wait: waits.wait))
				.environment(\.codeBlockAppeared) { controls.append($0) }
		}
		let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 500, height: 300), styleMask: [.titled], backing: .buffered, defer: false)
		window.isReleasedWhenClosed = false
		defer { window.close() }
		let host = NSHostingView(rootView: AnyView(row("Here:\n\n```\nlet a\n```")))
		host.frame = window.contentView!.bounds
		window.contentView!.addSubview(host)
		window.layoutIfNeeded()
		try await eventually { controls.count == 1 }
		let control = controls[0]
		control.hovered = true
		control.press("let a", with: CodeCopy(pasteboard: { pasteboard }, wait: waits.wait))
		for text in ["Here:\n\n```\nlet a = 1\n```", "Here:\n\n```\nlet a = 1\nlet b = 2\n```\n\nAnd more."] {
			host.rootView = AnyView(row(text))
			window.layoutIfNeeded()
			await Task.yield()
		}
		try await eventually { waits.pending == 1 }
		#expect(controls.count == 1, "the block is the same block: no new one appeared in its place")
		#expect(control.hovered && control.copied)
	}
}
