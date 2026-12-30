import AppKit
import Testing

@testable import TerminalKit

/// The terminal's layer follows its window's scale, so that after a move between a 2x and a 1x screen the compositor
/// doesn't scale what libghostty already draws at the window's scale (the terminal over a quarter of the view).
@MainActor
struct TerminalViewScaleTests {
	private func window() -> NSWindow {
		let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 400, height: 300), styleMask: [.titled], backing: .buffered, defer: false)
		window.isReleasedWhenClosed = false
		return window
	}

	/// A terminal view whose layer is at a scale that isn't the window's (the old screen's). The layer is the view's own,
	/// as libghostty's is (a layer-hosting view), so AppKit leaves its scale alone.
	private func staleView(scale: CGFloat) -> TerminalView {
		let view = TerminalView(session: TerminalSession())
		view.layer = CALayer()
		view.wantsLayer = true
		view.layer!.contentsScale = scale + 1
		return view
	}

	private func stale() -> (NSWindow, TerminalView) {
		let window = window()
		let view = staleView(scale: window.backingScaleFactor)
		window.contentView!.addSubview(view)
		view.layer!.contentsScale = window.backingScaleFactor + 1
		return (window, view)
	}

	@Test func aBackingChangeBringsTheLayerToTheWindowsScale() {
		let (window, view) = stale()
		defer { window.close() }

		view.viewDidChangeBackingProperties()

		#expect(view.layer?.contentsScale == window.backingScaleFactor)
	}

	/// AppKit doesn't always report a new screen's scale as a backing change, so a move to another screen updates it too.
	@Test func aMoveToAnotherScreenBringsTheLayerToTheWindowsScale() async {
		let (window, view) = stale()
		defer { window.close() }

		NotificationCenter.default.post(name: NSWindow.didChangeScreenNotification, object: window)

		// The update runs on a later turn of the main queue: look once per turn, a bounded number of times.
		var turns = 0
		while view.layer?.contentsScale != window.backingScaleFactor && turns < 100 {
			turns += 1
			await withCheckedContinuation { done in DispatchQueue.main.async { done.resume() } }
		}
		#expect(view.layer?.contentsScale == window.backingScaleFactor)
	}

	/// A terminal out of the window while the screen changed (a tab in the background) takes the window's scale when it
	/// enters it, the first time and when it comes back.
	@Test func aTerminalEnteringAWindowTakesItsScale() {
		let window = window()
		defer { window.close() }
		let view = staleView(scale: window.backingScaleFactor)

		window.contentView!.addSubview(view)
		#expect(view.layer?.contentsScale == window.backingScaleFactor)

		// A tab's terminal comes back to the window it was in before.
		view.removeFromSuperview()
		view.layer!.contentsScale = window.backingScaleFactor + 1
		window.contentView!.addSubview(view)
		#expect(view.layer?.contentsScale == window.backingScaleFactor, "a return to the same window too")
	}
}
