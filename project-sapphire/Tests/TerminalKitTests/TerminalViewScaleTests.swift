import AppKit
import Testing

@testable import TerminalKit

/// The terminal's layer follows its window's scale, so that after a move between a 2x and a 1x screen the compositor
/// doesn't scale what libghostty already draws at the window's scale (the terminal over a quarter of the view).
@MainActor
struct TerminalViewScaleTests {
	/// A terminal view in a window, its layer at a scale that isn't the window's (the old screen's).
	private func stale() -> (NSWindow, TerminalView) {
		let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 400, height: 300), styleMask: [.titled], backing: .buffered, defer: false)
		window.isReleasedWhenClosed = false
		let view = TerminalView(session: TerminalSession())
		// libghostty installs its own layer with the surface; any layer shows what the view does with it.
		view.wantsLayer = true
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
}
