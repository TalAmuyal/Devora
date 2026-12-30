import AppKit
import SwiftUI

extension View {
	/// A table row's clicks, acted on at the mouse-down, as a native table does: a click selects the row, and the second
	/// click of a double click opens it too. An accessibility press selects it.
	///
	/// No SwiftUI tap gesture decides either: SwiftUI judges a tap by when the app handles its events, so a main thread
	/// busy for a moment (a hiccup for a user, any load in a UI test) turns a double click into two single ones when it
	/// falls between the clicks (`onTapGesture(count: 2)`), and drops a click when it falls between a click's down and up
	/// (`onTapGesture`: the press looks too long to be a tap). A drag gesture of no distance reports the mouse-down
	/// without a time limit, and the double click is AppKit's click count, from the clicks' own timing and the user's
	/// double-click speed. `scripts/ci/lint-tap-gestures.sh` refuses a SwiftUI tap gesture.
	///
	/// A gesture reading `NSApp.currentEvent` rather than an AppKit view's `mouseDown(with:)`, which would be handed the
	/// event: a view laid over the row would take its hit testing and hover from SwiftUI (the cell's `.help` tooltip) and
	/// sit outside the row's combined accessibility element.
	func onRowClicks(select: @escaping () -> Void, open: @escaping () -> Void) -> some View {
		gesture(
			DragGesture(minimumDistance: 0).onChanged { _ in
				// The press itself, not the moves that follow it while the button is down. Decided by the event rather than
				// by state reset at the gesture's end, which a sheet opened mid-press may never deliver.
				guard let event = NSApp.currentEvent, event.type == .leftMouseDown else { return }
				// Exactly two, so that a triple click opens once.
				let opens = event.clickCount == 2
				InputTrace.note("row press: clicks \(event.clickCount), \(opens ? "selects and opens" : "selects")")
				select()
				if opens { open() }
			}
		)
		.accessibilityAction { select() }
	}
}
