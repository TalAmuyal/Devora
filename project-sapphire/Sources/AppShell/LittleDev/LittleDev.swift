import AppKit
import Store
import SwiftUI

/// Little Dev: Devora's small windows beside the main one, each showing one thing (a file, for now), closed with Esc
/// or ⌘W.
///
/// Each is an ordinary window, not a panel: a panel hides when the app deactivates, and what it shows must stay while
/// the user works in another app. So it's in the Window menu and Mission Control as one of Devora's windows. It isn't
/// part of the core's window state (the main window's): nothing of it is kept across launches.
///
/// None of the main window's keys act in one: its key router and its shortcuts take only the main window's events
/// (`LayerRouter.install`, `AppShortcuts.install`), so ⌘W and Esc there never reach a tab.
@MainActor
final class LittleDev: NSObject, NSWindowDelegate {
	/// The open windows, by the file they show; opening a shown file again brings its window forward.
	private(set) var windows: [String: LittleDevWindow] = [:]
	private let store: Store
	private weak var mainWindow: NSWindow?
	private var mainWindowClosing: NSObjectProtocol?

	init(store: Store) {
		self.store = store
	}

	/// Shows the file at `path`, in its window if one is open.
	func open(file path: String) {
		if let window = windows[path] {
			window.makeKeyAndOrderFront(nil)
			return
		}
		let model = FileViewerModel(store: store, path: path)
		let window = LittleDevWindow(content: FileViewerView(model: model), onClose: { model.stop() })
		window.title = model.name
		window.subtitle = ((path as NSString).deletingLastPathComponent as NSString).abbreviatingWithTildeInPath
		window.representedURL = URL(fileURLWithPath: path)
		window.setAccessibilityIdentifier("little-dev-window")
		window.delegate = self
		if let key = NSApp.keyWindow ?? mainWindow {
			_ = window.cascadeTopLeft(from: NSPoint(x: key.frame.minX + 24, y: key.frame.maxY - 24))
		} else {
			window.center()
		}
		windows[path] = window
		model.start()
		window.makeKeyAndOrderFront(nil)
	}

	/// Closing the main window quits, as it does with no Little Dev window open (`AppDelegate`): a quit the user then
	/// cancels (agents still working, or a sheet's question) leaves every Little Dev window open, and one that goes on
	/// closes them all. AppKit would quit by itself only once the last window closed.
	func follow(mainWindow window: NSWindow) {
		guard window !== mainWindow else { return }
		mainWindow = window
		if let mainWindowClosing { NotificationCenter.default.removeObserver(mainWindowClosing) }
		mainWindowClosing = NotificationCenter.default.addObserver(
			forName: NSWindow.willCloseNotification, object: window, queue: .main
		) { [weak self] _ in
			MainActor.assumeIsolated {
				guard let self, !self.windows.isEmpty else { return }
				DispatchQueue.main.async { NSApp.terminate(nil) }
			}
		}
	}

	func windowWillClose(_ notification: Notification) {
		guard let window = notification.object as? LittleDevWindow,
			let path = windows.first(where: { $0.value === window })?.key
		else { return }
		windows[path] = nil
		window.onClose()
	}
}

/// One Little Dev window: titled, with its title bar over the content, closable, resizable and at the normal level.
final class LittleDevWindow: NSWindow {
	let onClose: () -> Void

	init(content: some View, onClose: @escaping () -> Void) {
		self.onClose = onClose
		super.init(
			contentRect: NSRect(x: 0, y: 0, width: 760, height: 560),
			styleMask: [.titled, .closable, .miniaturizable, .resizable],
			backing: .buffered, defer: false)
		isReleasedWhenClosed = false
		isRestorable = false
		tabbingMode = .disallowed
		contentView = NSHostingView(rootView: content)
	}

	/// Esc and ⌘W close the window, whatever in it has the focus (the web view doesn't pass Esc on as a cancel).
	override func sendEvent(_ event: NSEvent) {
		if event.type == .keyDown {
			let modifiers = event.modifierFlags.intersection([.command, .control, .option, .shift])
			let escape = event.keyCode == 0x35 && modifiers.isEmpty
			let closeKey = event.charactersIgnoringModifiers == "w" && modifiers == .command
			if escape || closeKey {
				performClose(nil)
				return
			}
		}
		super.sendEvent(event)
	}
}
