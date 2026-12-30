import AppKit
import Store
import SwiftUI

/// Fills the window when the app state couldn't be opened: quit, or, where nothing is lost by it, start fresh.
///
/// In the window rather than in an alert, since AppKit won't quit while an alert's sheet is up.
struct StartupProblemView: View {
	let problem: StartupProblem
	let store: Store

	var body: some View {
		ContentUnavailableView {
			Label(title, systemImage: "exclamationmark.triangle")
		} description: {
			Text(message).textSelection(.enabled)
		} actions: {
			HStack {
				Button("Quit") { NSApp.terminate(nil) }
					.keyboardShortcut(.cancelAction)
				if offersStartFresh {
					Button("Start Fresh") { store.dispatch(.startFresh) }
						.keyboardShortcut(.defaultAction)
				}
			}
		}
	}

	private var offersStartFresh: Bool {
		switch problem {
		case .stateUnreadable, .sapphireDataInTheWay: true
		case .stateInUse, .sapphireRunning, .sapphireDataNotMoved: false
		}
	}

	private var title: String {
		switch problem {
		case .stateInUse: "Devora is already running"
		case .stateUnreadable: "The saved tabs couldn't be opened"
		case .sapphireRunning: "Devora Sapphire is still running"
		case .sapphireDataInTheWay, .sapphireDataNotMoved: "Devora Sapphire's data couldn't be moved"
		}
	}

	private var message: String {
		switch problem {
		case .stateInUse(let path):
			"Another Devora is using the saved tabs at \(path), so this one can't open them. Use the one that's running, or quit it first."
		case .stateUnreadable(let path, let reason):
			"\(reason)\n\nStart Fresh opens without the saved tabs, keeping the old state beside \(path) under a timestamped name. Quit leaves it untouched."
		case .sapphireRunning(let path):
			"Devora Sapphire is now called Devora. Quit Devora Sapphire, then open Devora: it takes over the saved tabs, inbox and drafts at \(path)."
		case .sapphireDataInTheWay(let old, let new):
			"Devora Sapphire is now called Devora. Its saved tabs, inbox and drafts are at \(old), and Devora keeps its own at \(new), which already exists.\n\nTo keep them, quit, move \(new) elsewhere, and open Devora again. Start Fresh opens without them, leaving them where they are."
		case .sapphireDataNotMoved(let old, let new, let reason):
			"Devora Sapphire is now called Devora. Moving its saved tabs, inbox and drafts from \(old) to \(new) failed: \(reason)\n\nThey are still at \(old). Quit, fix the problem or move the folder yourself, then open Devora again."
		}
	}
}
