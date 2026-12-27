import AppKit
import CoreBindings
import Layers
import NeovimKit
import Store
import SwiftUI
import TerminalKit

/// What the app does before it quits (`applicationShouldTerminate`).
public enum AppTermination {
	@MainActor public static var saveDrafts: (() -> Bool)?
	/// Whether the quit can go on now; while agents are still working it holds them, shows who it waits for, and answers false, quitting by itself once they have stopped.
	@MainActor public static var mayQuit: (() -> Bool)?
	/// Stops every agent, interrupting what still runs, and returns what went wrong; set on the main thread once the core runs, and run off the main actor.
	nonisolated(unsafe) public static var pauseAgents: (@Sendable () async -> [String])?
	/// Shows what went wrong while stopping, whose Quit then quits (`quitAfterProblems`).
	@MainActor public static var showProblems: (([String]) -> Void)?
	/// Writes a line to the app's log.
	@MainActor public static var logWarning: ((String) -> Void)?
	/// The next quit skips the wait: "Interrupt and quit".
	@MainActor public static var skipWait = false
	/// The agents are stopped already, so the next quit goes straight on.
	@MainActor public static var stopped = false

	/// "Interrupt and quit": today's quit, which cuts the agents' work short.
	@MainActor public static func interruptAndQuit() {
		skipWait = true
		NSApp.terminate(nil)
	}

	/// Quits after the problems were shown.
	@MainActor public static func quitAfterProblems() {
		NSApp.terminate(nil)
	}
}

/// What the app has one of, made once per process: the store, the app state's only writer, and what's built from it.
///
/// Not made in the `App`'s `init`, where there's no `NSApp` yet: SwiftUI builds the window's content as the app finishes
/// launching, before it shows the window, and the first `RootView` makes them there.
@MainActor
private final class AppObjects {
	static let shared = AppObjects()

	let store: Store
	let terminals = Terminals()
	let surfaces: Surfaces
	let appearance = AppAppearance()
	let following: AppFollowing

	private init() {
		// The app can't report anything without its log, so it stops if it can't be opened, as Ember does.
		let log: AppLog
		do {
			log = try AppLog.openSession()
		} catch {
			fatalError("couldn't open the log: \(Store.describe(error))")
		}
		TerminalRuntime.logWarning = { message in try? log.write(level: .warn, message: message) }
		NeovimPromptEditor.logWarning = { message in try? log.write(level: .warn, message: message) }
		store = Store(configPath: nil, state: .app, log: log)
		appearance.apply(store.appearance)
		surfaces = Surfaces(store: store)
		following = AppFollowing(
			store: store, effective: { [appearance] in appearance.effective },
			effects: .init(
				applyAppearance: { [appearance] in appearance.apply($0) },
				applyPalette: RootView.applyTerminalPalette,
				launch: { [store, terminals, surfaces, appearance] in
					await RootView.launch(store: store, terminals: terminals, surfaces: surfaces, appearance: appearance)
				}))
	}
}

/// The window's content: the active tab's terminal over the tab bar, under the window's surfaces (the Workspace Hub).
public struct RootView: View {
	private let store: Store
	private let terminals: Terminals
	private let surfaces: Surfaces
	private let appearance: AppAppearance
	private let following: AppFollowing

	/// Makes nothing of its own: SwiftUI runs it more than once.
	public init() {
		let app = AppObjects.shared
		(store, terminals, surfaces) = (app.store, app.terminals, app.surfaces)
		(appearance, following) = (app.appearance, app.following)
	}

	public var body: some View {
		Group {
			if let problem = store.startupProblem {
				StartupProblemView(problem: problem, store: store)
			} else {
				VStack(spacing: 0) {
					TabContent(store: store, terminals: terminals, surfaces: surfaces)
					TabBar(store: store)
				}
				.overlay { LayerHost(stack: surfaces.windowStack) }
				.background(KeyRouterInstaller(router: surfaces.router, shortcuts: surfaces.shortcuts))
				.background(WindowCloseQuits())
			}
		}
		.overlay(alignment: .top) { ErrorBannerStack(store: store) }
		.background(FrameDriver(store: store))
		.navigationTitle(store.windowTitle)
		.toolbar {
			if store.startupProblem == nil {
				// Its own item, left of the pause status and toggle, so it gets its own capsule.
				ToolbarItem {
					UserInboxButton(status: store.userInboxStatus) { store.dispatch(.openUserInbox) }
				}
				if let indicator = surfaces.shutdownProblems != nil ? "Stopped" : store.pauseIndicator {
					// Its own item, so that the toolbar gives it its own, evenly padded capsule.
					ToolbarItem {
						Button(indicator) { surfaces.showPauseStatus() }
							.accessibilityIdentifier("global-pause-indicator")
							.help(surfaces.shutdownProblems != nil ? "Show what went wrong while stopping, and quit" : "Show who Devora is still waiting for")
							.popover(isPresented: Binding(
								get: { surfaces.pauseProgress != nil },
								set: { if !$0 { surfaces.hidePauseProgress() } }
							), arrowEdge: .bottom) {
								if let model = surfaces.pauseProgress {
									PauseProgressView(model: model, store: store, show: surfaces.showAgent(tab:))
								}
							}
					}
				}
				ToolbarItem {
					Button {
						store.dispatch(.setGlobalPaused(!store.app.globalPaused))
					} label: {
						Label(store.app.globalPaused ? "Resume Devora" : "Pause Devora", systemImage: store.app.globalPaused ? "play.fill" : "pause.fill")
					}
					.accessibilityIdentifier("global-pause-toggle")
					.help(store.app.globalPaused ? "Resume Devora" : "Pause Devora after current work finishes")
				}
			}
		}
		.onReceive(NSWorkspace.shared.notificationCenter.publisher(for: NSWorkspace.didWakeNotification)) { _ in
			Task {
				await store.repoUpdatesWoke()
				await store.artifactWatchWoke()
			}
		}
		// A test run copies into a pasteboard of its own, so no test touches the user's clipboard.
		.environment(\.pasteboard, Self.pasteboard)
		.frame(minWidth: 900, minHeight: 560)
		.task {
			following.start()
			if store.startupProblem == nil {
				await Self.launch(store: store, terminals: terminals, surfaces: surfaces, appearance: appearance)
			} else if TestBridge.isEnabled {
				// Early, so that the harness can see the problem and answer it.
				TestBridge.start(store: store, terminals: terminals, surfaces: surfaces, appearance: appearance)
			}
		}
	}

	fileprivate static func applyTerminalPalette(_ name: TerminalPaletteName, effective: AppAppearance.Effective) {
		let family = TerminalPalette.Family(name)
		TerminalRuntime.shared.apply(light: family.light, dark: family.dark, isDark: effective == .dark)
	}

	/// Runs once the app state is open: the restored tabs are already in the core, and the Workspace Hub opens when there are none, as Ember's launch always opens it.
	/// Where copies go: a pasteboard of the test run's own when it is one.
	private static let pasteboard: any Pasteboard = TestBridge.isEnabled ? TestBridge.pasteboard : SystemPasteboard()

	fileprivate static func launch(store: Store, terminals: Terminals, surfaces: Surfaces, appearance: AppAppearance) async {
		AppTermination.saveDrafts = { [weak store] in
			guard let store else { return true }
			let inbox = store.flushUserInboxDrafts()
			return store.flushAgentDrafts() && inbox
		}
		AppTermination.pauseAgents = store.agentShutdown()
		AppTermination.mayQuit = { [weak surfaces] in surfaces?.mayQuit() ?? true }
		store.runningAgentsChanged = { [weak surfaces] in surfaces?.finishPendingQuit() }
		surfaces.follow(terminals: terminals)
		AppTermination.showProblems = { [weak surfaces] problems in surfaces?.showShutdownProblems(problems) }
		AppTermination.logWarning = { [weak store] message in store?.logWarning(message) }
		await store.dispatch(.load).value
		await store.startRepoUpdates()
		await store.startArtifactWatch()
		// A test run says what the Mac's state is through the bridge (`POST /test/system-state`), so the machine's own can't change a scenario.
		if !TestBridge.isEnabled { store.watchSystem(MacSystemMonitor()) }
		// Restored agent tabs resume in the background, each showing its own failure.
		Task { await store.restoreAgentSpaces() }
		if store.hasNoTabs() {
			surfaces.openWorkspaceHub()
		}
		// Started after the launch's commands, so that the harness finds them dispatched.
		if TestBridge.isEnabled {
			TestBridge.start(store: store, terminals: terminals, surfaces: surfaces, appearance: appearance)
		}
	}
}
