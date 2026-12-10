import AppKit

/// What the app-wide shortcuts decided for each modifier event, the inbox messages' hovers and the pointer's events,
/// appended to the file `DEVORA_INPUT_TRACE` names: the UI tests set it, and attach or quote it when a shortcut doesn't
/// fire or a hover isn't seen, so that a failure in CI shows whether the event arrived, for which window, and how the app
/// read it. Without the variable, nothing is written.
enum InputTrace {
	private static let file: FileHandle? = {
		guard let path = ProcessInfo.processInfo.environment["DEVORA_INPUT_TRACE"] else { return nil }
		FileManager.default.createFile(atPath: path, contents: nil)
		return FileHandle(forWritingAtPath: path)
	}()

	static var isOn: Bool { file != nil }

	/// The pointer's events as the app receives them, with the key window, and each change of the key window: for a UI
	/// test's failure to say whether a hover's move reached Devora at all, and its window was key (hover tracking needs it).
	@MainActor static func watchPointer() {
		guard isOn, pointerMonitor == nil else { return }
		pointerMonitor = NSEvent.addLocalMonitorForEvents(matching: [.mouseMoved, .mouseEntered, .mouseExited]) { event in
			let kind = event.type == .mouseMoved ? "moved" : event.type == .mouseEntered ? "entered" : "exited"
			note("pointer \(kind) in window \(event.windowNumber), key \(NSApp.keyWindow?.windowNumber ?? -1)")
			return event
		}
		for (name, change) in [(NSWindow.didBecomeKeyNotification, "became key"), (NSWindow.didResignKeyNotification, "resigned key")] {
			NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { notification in
				note("window \((notification.object as? NSWindow)?.windowNumber ?? -1) \(change)")
			}
		}
	}

	@MainActor private static var pointerMonitor: Any?

	static func note(_ line: @autoclosure () -> String) {
		guard let file else { return }
		let stamp = String(format: "%.3f", ProcessInfo.processInfo.systemUptime)
		file.write(Data("\(stamp) \(line())\n".utf8))
	}
}
