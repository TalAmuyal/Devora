import AppKit
import SwiftUI

extension View {
	/// The view as a click target: a button drawn as the view alone, pressed or not, that acts when a press that started on
	/// it is released on it.
	///
	/// Not a SwiftUI tap gesture: SwiftUI judges a tap by when the app handles its events, so a press whose release the app
	/// handles about 0.75 s or more after its press isn't a tap, and does nothing. That is a main thread busy for a moment
	/// (a hiccup for a user, any load in a UI test), or simply a slow press. A button acts however long the press, as
	/// AppKit's controls do. `scripts/ci/lint-tap-gestures.sh` refuses a SwiftUI tap gesture.
	///
	/// Out of the Tab loop (`focusable(false)`): the targets this serves have their own keyboard focus (a list's arrows and
	/// Enter, a dialog's Escape), which a focusable button would compete with.
	func onClick(perform action: @escaping () -> Void) -> some View {
		Button(action: action) { self }
			.buttonStyle(AsDrawn())
			.focusable(false)
	}

	/// A list item or a tab, selected at the mouse-down, as native lists and tabs are: for what can't be a button, since a
	/// button merges its label's accessibility into one element (a tab's close button would leave the accessibility tree,
	/// and a row's texts would become one label). A drag gesture of no distance reports the press with no time limit, for
	/// the reason `onClick` gives. An accessibility press acts too, which the gesture alone wouldn't offer.
	///
	/// Only for an action that leaves the target where it is (moving a selection): one that removes what's under the pointer
	/// sends the release to whatever replaces it. The model picker's pick closed its popover at the press, and the release
	/// went to the closing popover's window, after which Command-Q no longer reached the app; such a target is an `onClick`.
	func onPress(perform action: @escaping () -> Void) -> some View {
		gesture(
			DragGesture(minimumDistance: 0).onChanged { _ in
				// The press itself, not the moves that follow it while the button is down (as `onRowClicks`).
				guard NSApp.currentEvent?.type == .leftMouseDown else { return }
				action()
			}
		)
		// One element holding the item's own (its texts, a tab's close button), so that the press has a place to live.
		.accessibilityElement(children: .contain)
		.accessibilityAction { action() }
	}
}

/// A button style that draws the label as it is: `.plain` dims it while pressed, which on a backdrop would flash the whole
/// window lighter under the pointer.
private struct AsDrawn: ButtonStyle {
	func makeBody(configuration: Configuration) -> some View { configuration.label }
}

/// UI tests only (`DEVORA_TEST_MODE`): a click made with Fn held holds the main thread for a second once its mouse-down is
/// handled, so the app handles that click's mouse-up late, as when it is busy. Armed per click, so nothing stays on.
@MainActor
enum BusyClick {
	private static var monitor: Any?

	static func install() {
		guard TestBridge.isEnabled, monitor == nil else { return }
		monitor = NSEvent.addLocalMonitorForEvents(matching: .leftMouseDown) { event in
			if event.modifierFlags.contains(.function) {
				InputTrace.note("busy click: the main thread is held for 1 s after this mouse-down")
				DispatchQueue.main.async { Thread.sleep(forTimeInterval: 1) }
			}
			return event
		}
	}
}
