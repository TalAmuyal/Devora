import AppKit
import Observation
import SwiftUI

/// Where the grid is within the overlay window, which covers the editor's window: the overlay draws the popup menu and
/// the messages around it.
@MainActor
@Observable
final class OverlayGeometry {
	/// The grid's frame, top-left origin, in the overlay window's coordinates.
	var gridFrame = CGRect.zero
	let cell: CGSize

	init(cell: CGSize) {
		self.cell = cell
	}
}

/// A transparent window over the editor's window, for what doesn't fit in a composer of a few rows: the popup menu and
/// the messages. It never takes the keys (the grid keeps them, and the layer router never sees another first
/// responder) nor, until the editor has mouse support, the mouse.
final class NeovimOverlayPanel: NSPanel {
	init() {
		super.init(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: true)
		isOpaque = false
		backgroundColor = .clear
		hasShadow = false
		ignoresMouseEvents = true
		isReleasedWhenClosed = false
		animationBehavior = .none
	}

	override var canBecomeKey: Bool { false }
	override var canBecomeMain: Bool { false }
}

/// Shows the overlay window while the editor is in front of the user with something to show: the grid has the focus in
/// the key window of the active app, and nothing hides it (minimised, on another Space, a hidden tab). A layer of ours
/// that covers the composer takes the focus, so that hides it too.
@MainActor
final class OverlayPresenter {
	private weak var grid: GridView?
	private let model: NeovimEditorModel
	private let geometry: OverlayGeometry
	private var panel: NeovimOverlayPanel?
	private var observedWindow: NSWindow?
	/// The editor's accessibility identifier, which the overlay's own identifiers start with.
	private let identifier: String

	init(grid: GridView, model: NeovimEditorModel, cell: CGSize, identifier: String) {
		self.grid = grid
		self.identifier = identifier
		self.model = model
		geometry = OverlayGeometry(cell: cell)
		for name in [NSApplication.didBecomeActiveNotification, NSApplication.didResignActiveNotification] {
			NotificationCenter.default.addObserver(self, selector: #selector(notified), name: name, object: NSApp)
		}
		model.onAnnouncement = { notice in
			NSAccessibility.post(element: NSApp as Any, notification: .announcementRequested, userInfo: [
				.announcement: notice.text, .priority: NSAccessibilityPriorityLevel.high.rawValue,
			])
		}
		trackContent()
	}

	/// The grid moved to another window, or out of every window.
	func windowChanged() {
		let center = NotificationCenter.default
		if let observedWindow {
			for name in Self.windowNotifications { center.removeObserver(self, name: name, object: observedWindow) }
		}
		observedWindow = grid?.window
		if let window = observedWindow {
			for name in Self.windowNotifications {
				center.addObserver(self, selector: #selector(notified), name: name, object: window)
			}
		}
		update()
	}

	private static let windowNotifications: [Notification.Name] = [
		NSWindow.didBecomeKeyNotification, NSWindow.didResignKeyNotification, NSWindow.didMiniaturizeNotification,
		NSWindow.didDeminiaturizeNotification, NSWindow.didChangeOcclusionStateNotification,
		NSWindow.didResizeNotification, NSWindow.didMoveNotification, NSWindow.willCloseNotification,
	]

	@objc private func notified(_ notification: Notification) {
		update()
	}

	/// Shows or hides the overlay window, and keeps it over the editor's window.
	func update() {
		guard let grid, let window = grid.window, let content = window.contentView, isShown(grid, in: window) else {
			hide()
			return
		}
		let panel = self.panel ?? makePanel()
		let contentFrame = content.convert(content.bounds, to: nil)
		panel.setFrame(window.convertToScreen(contentFrame), display: false)
		let gridInWindow = grid.convert(grid.bounds, to: nil)
		geometry.gridFrame = CGRect(
			x: gridInWindow.minX - contentFrame.minX, y: contentFrame.maxY - gridInWindow.maxY,
			width: gridInWindow.width, height: gridInWindow.height)
		if panel.parent !== window {
			panel.parent?.removeChildWindow(panel)
			window.addChildWindow(panel, ordered: .above)
		}
	}

	private func isShown(_ grid: GridView, in window: NSWindow) -> Bool {
		model.hasOverlay && NSApp.isActive && window.isKeyWindow && window.firstResponder === grid && window.isVisible
			&& !window.isMiniaturized && window.occlusionState.contains(.visible) && !grid.isHiddenOrHasHiddenAncestor
	}

	private func hide() {
		guard let panel, let parent = panel.parent else { return }
		parent.removeChildWindow(panel)
		panel.orderOut(nil)
	}

	private func makePanel() -> NeovimOverlayPanel {
		let panel = NeovimOverlayPanel()
		panel.contentView = NSHostingView(rootView: NeovimOverlay(model: model, geometry: geometry, identifier: identifier))
		self.panel = panel
		return panel
	}

	/// Whether there is anything to show changes with the model: follow it.
	private func trackContent() {
		withObservationTracking {
			_ = model.hasOverlay
		} onChange: { [weak self] in
			Task { @MainActor in
				guard let self else { return }
				self.update()
				self.trackContent()
			}
		}
	}
}
