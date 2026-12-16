import AppKit
import SwiftUI

extension View {
	/// A table row's clicks: a click selects the row at once, and the second click of a double click opens it too.
	///
	/// The double click is AppKit's click count, never `onTapGesture(count: 2)`: SwiftUI judges a double tap by when the
	/// app handles the two clicks, so a main thread that is busy for a moment between them (a hiccup for a user, any load
	/// in a UI test) turns a double click into two single ones. AppKit counts from the clicks' own timing and the user's
	/// double-click speed. `scripts/ci/lint-double-taps.sh` refuses a SwiftUI double tap.
	func onRowClicks(select: @escaping () -> Void, open: @escaping () -> Void) -> some View {
		onTapGesture {
			select()
			if RowClicks.isDoubleClick(NSApp.currentEvent) { open() }
		}
	}
}

enum RowClicks {
	/// Whether the tap is a double click's second click. Only a mouse event has a click count (`clickCount` raises on any
	/// other), and a tap can come from elsewhere (an accessibility press, a key), which is a single tap. Exactly two, so
	/// that a triple click opens once.
	static func isDoubleClick(_ event: NSEvent?) -> Bool {
		guard let event, event.type == .leftMouseUp || event.type == .leftMouseDown else { return false }
		return event.clickCount == 2
	}
}
