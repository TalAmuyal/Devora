import AppKit

/// The app's input, as it received it, appended to the file `DEVORA_INPUT_TRACE` names: the UI tests set it, and attach the
/// file to a failure, so that a click, hover or key that "did nothing" in CI shows whether the app received the event, in
/// which window, and what it landed on. The app-wide shortcuts add what they decided for each modifier event.
/// Without the variable, nothing is written and no monitor is installed.
/// The variable is for tests only: the file gets every key the app receives, so with it set, it holds whatever was typed.
enum InputTrace {
	private static let file: FileHandle? = {
		guard let path = ProcessInfo.processInfo.environment["DEVORA_INPUT_TRACE"] else { return nil }
		// Appended to: a test that relaunches the app keeps each launch's events, in order, in the one file.
		if !FileManager.default.fileExists(atPath: path) { FileManager.default.createFile(atPath: path, contents: nil) }
		guard let file = FileHandle(forWritingAtPath: path) else { return nil }
		file.seekToEndOfFile()
		return file
	}()

	static var isOn: Bool { file != nil }

	static func note(_ line: @autoclosure () -> String) {
		guard let file else { return }
		let stamp = String(format: "%.3f", ProcessInfo.processInfo.systemUptime)
		file.write(Data("\(stamp) \(line())\n".utf8))
	}

	@MainActor private static var monitor: Any?

	/// Traces the app's mouse and key events, when the trace is on: called after the window's own monitors are installed,
	/// since AppKit calls the latest monitor first, and an event one consumes (a key the router handles) reaches no earlier one.
	/// A new monitor that consumes events is installed before this call, which then reinstalls the trace's after it:
	/// installed later, it would hide what it consumes from the trace, with nothing to show they ever arrived.
	/// Hover reaches views as mouse entered and exited, through their tracking areas, and as mouse moved only in a window
	/// that accepts moves, so all three are traced.
	@MainActor
	static func traceEvents() {
		guard isOn else { return }
		if let monitor { NSEvent.removeMonitor(monitor) } else { note("launch: pid \(ProcessInfo.processInfo.processIdentifier)") }
		let events: NSEvent.EventTypeMask = [
			.leftMouseDown, .leftMouseUp, .rightMouseDown, .rightMouseUp, .leftMouseDragged,
			.mouseMoved, .mouseEntered, .mouseExited, .scrollWheel, .keyDown,
		]
		monitor = NSEvent.addLocalMonitorForEvents(matching: events) { event in
			MainActor.assumeIsolated { note(describe(event)) }
			return event
		}
	}

	/// One event, with the window it's for and whether the window was key and the app active; a click also says which view it hit.
	@MainActor
	private static func describe(_ event: NSEvent) -> String {
		let window = event.window
		let at = event.locationInWindow
		var line = "event \(event.type.traceName)\(event.type == .keyDown ? "" : " at (\(Int(at.x)), \(Int(at.y)))") window \(event.windowNumber)"
			+ " key \(window?.isKeyWindow ?? false) active \(NSApp.isActive)"
		switch event.type {
		case .leftMouseDown, .leftMouseUp, .rightMouseDown, .rightMouseUp:
			line += " clicks \(event.clickCount) hit \(hit(at, in: window))"
		case .mouseEntered, .mouseExited:
			line += event.trackingArea.map { " area of \($0.owner.map { String(describing: type(of: $0)) } ?? "no owner")" } ?? " no tracking area"
		case .scrollWheel:
			line += " delta (\(event.scrollingDeltaX), \(event.scrollingDeltaY)) phase \(event.phase.rawValue) momentum \(event.momentumPhase.rawValue)"
		case .keyDown:
			line += " keyCode \(event.keyCode) modifiers \(event.modifierFlags.intersection(.deviceIndependentFlagsMask).rawValue)"
		default:
			break
		}
		return line
	}

	/// The view a click at `point` hits, and the accessibility element there, which is what a UI test aims at: a SwiftUI
	/// control is no view of its own, so its identifier is only the element's.
	@MainActor
	private static func hit(_ point: NSPoint, in window: NSWindow?) -> String {
		guard let window, let frame = window.contentView?.superview else { return "no window" }
		let view = frame.hitTest(point).map { String(describing: type(of: $0)) } ?? "nothing"
		// Asked through Objective-C's dynamic lookup: SwiftUI's elements answer the accessibility methods without
		// declaring NSAccessibilityProtocol.
		guard let element = NSApp.accessibilityHitTest(window.convertPoint(toScreen: point)) as AnyObject? else {
			return "\(view), element none"
		}
		let role = (element.accessibilityRole?() as NSAccessibility.Role?)?.rawValue ?? "of type \(type(of: element))"
		let identifier = (element.accessibilityIdentifier?() as String?).flatMap { $0.isEmpty ? nil : " id \"\($0)\"" } ?? ""
		let label = (element.accessibilityLabel?() as String?).flatMap { $0.isEmpty ? nil : " label \"\($0.prefix(40))\"" } ?? ""
		return "\(view), element \(role)\(identifier)\(label)"
	}
}

extension NSEvent.EventType {
	fileprivate var traceName: String {
		switch self {
		case .leftMouseDown: "leftMouseDown"
		case .leftMouseUp: "leftMouseUp"
		case .rightMouseDown: "rightMouseDown"
		case .rightMouseUp: "rightMouseUp"
		case .leftMouseDragged: "leftMouseDragged"
		case .mouseMoved: "mouseMoved"
		case .mouseEntered: "mouseEntered"
		case .mouseExited: "mouseExited"
		case .scrollWheel: "scrollWheel"
		case .keyDown: "keyDown"
		default: "type \(rawValue)"
		}
	}
}
