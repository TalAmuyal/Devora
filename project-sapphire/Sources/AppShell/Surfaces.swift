import AppKit
import CoreBindings
import Layers
import Store
import SwiftUI
import TerminalKit

/// The window's layer stacks and its key router, wired to the store: the composition root of the layer system.
///
/// It keeps one stack per tab, for exactly as long as the tab is in the core's state, with the tab's terminal as its bottom layer, under the progress page of a tab creating its workspace.
@MainActor
@Observable
final class Surfaces {
	@ObservationIgnored private(set) var router: LayerRouter!
	@ObservationIgnored private(set) var shortcuts: AppShortcuts!
	private(set) var agentPanels: [UInt64: AgentPanelModel] = [:]
	/// The open inbox tab's model; nil while it isn't open.
	private(set) var userInbox: UserInboxModel?
	private(set) var tabStacks: [UInt64: LayerStack] = [:]
	/// Transient preview rendering models, keyed by the core-owned pane ID.
	private(set) var previewModels: [UInt64: PreviewPaneModel] = [:]
	/// The open Workspace Hub's model; nil while it is closed.
	@ObservationIgnored private(set) var hub: WorkspaceHubModel?
	/// The open New Agent dialog; nil while none is.
	@ObservationIgnored private(set) var newAgent: NewAgentDialogModel?
	/// The open cheatsheet's scrolling; nil while it is closed.
	@ObservationIgnored private(set) var cheatsheet: VimScroll?
	@ObservationIgnored private(set) var quickOpen: QuickOpenModel?
	/// The Little Dev windows beside the main one.
	@ObservationIgnored private(set) var littleDev: LittleDev!
	/// The open confirmation dialog; nil while none is.
	@ObservationIgnored private(set) var dialog: ConfirmationDialogModel?
	/// The pause progress the toolbar's pause status shows in its popover; nil while it is hidden.
	private(set) var pauseProgress: PauseProgressModel?
	/// A quit waits for the agents to stop cleanly: it goes on by itself once they have, until Cancel, even with its layer closed to answer a question.
	private(set) var quitPending = false
	/// What a held quit waits for, by agent, as last logged.
	@ObservationIgnored private var quitWaitsFor: [String: AgentActivity] = [:]
	/// What went wrong while stopping the agents, once shown: the agents are stopped, so the app can only quit, and the toolbar keeps offering that until it does.
	private(set) var shutdownProblems: [String]?
	/// The open New Task dialog; nil while none is.
	@ObservationIgnored private(set) var newTask: NewTaskDialogModel?
	/// The open Settings Hub; nil while it is closed.
	@ObservationIgnored private(set) var settings: SettingsHubModel?
	/// The open Health Hub; nil while it is closed.
	@ObservationIgnored private(set) var health: HealthHubModel?
	/// The open Usage page; nil while it is closed.
	@ObservationIgnored private(set) var usage: UsageModel?
	/// The open Prompt Sections page; nil while it is closed.
	@ObservationIgnored private(set) var promptSections: PromptSectionsModel?
	/// The open guide's rendering model; observed by the test bridge.
	@ObservationIgnored private(set) var userGuide: UserGuideModel?
	/// The open Command Palette; nil while it is closed.
	@ObservationIgnored private(set) var palette: CommandPaletteModel?
	/// The open Repurpose dialog; nil while none is.
	@ObservationIgnored private(set) var repurposeDialog: RepurposeDialogModel?
	/// The open Add Repo dialog; nil while none is.
	@ObservationIgnored private(set) var addRepo: AddRepoDialogModel?
	/// The open Clone Repo dialog; nil while none is.
	@ObservationIgnored private(set) var cloneRepo: CloneRepoDialogModel?
	/// The dialogs opening (`openDialog`), by layer name, from the key that opens one until it is up.
	@ObservationIgnored private var opening: Set<String> = []
	@ObservationIgnored private var hubMenu: LayerHandle?
	@ObservationIgnored private var userInboxTab: UInt64?
	@ObservationIgnored private let store: Store
	/// How a held quit quits once nothing is left to wait for; a test's own.
	@ObservationIgnored var terminate: @MainActor () -> Void = { NSApp.terminate(nil) }
	/// What follows the store from here (`follow(terminals:)`).
	@ObservationIgnored private var followings: [Following] = []
	/// The active tab the focus last went to.
	@ObservationIgnored private var focusedTab: UInt64?

	init(store: Store) {
		self.store = store
		router = LayerRouter { [unowned self] in store.app.window.activeTab.flatMap { tabStacks[$0] } }
		shortcuts = AppShortcuts(store: store, windowStack: router.windowStack,
			openWorkspaceHub: { [unowned self] in workspaceHubShortcut() },
			openUserGuide: { [unowned self] in openUserGuide() })
		router.shortcuts = shortcuts.handle
		shortcuts.openCommandPalette = { [unowned self] in openCommandPalette() }
		littleDev = LittleDev(store: store)
	}

	/// Quick Open over the active tab's workspace or agent space; a file picked opens in Little Dev.
	func openQuickOpen() {
		guard windowStack.find(QuickOpenModel.layerName) == nil else { return }
		let model = QuickOpenModel(space: store.quickOpenSpaceOfActiveTab()) { [store] space, query, ignored in
			await store.quickOpen(space: space, query: query, showIgnored: ignored)
		}
		model.isEditingText = { [unowned self] in router.isEditingText }
		model.open = { [unowned self] path in littleDev.open(file: path) }
		var spec = pageLayer(LayerSpec(name: QuickOpenModel.layerName) { QuickOpenView(model: model) })
		spec.onKey = model.handleKey
		spec.focus = { model.fieldFocused = true }
		spec.onCleanup = { [unowned self] in if quickOpen === model { quickOpen = nil } }
		router.clearFocus()
		let handle = windowStack.push(spec)
		model.close = { [unowned self] in windowStack.remove(handle) }
		quickOpen = model
		model.start()
	}

	var windowStack: LayerStack { router.windowStack }

	/// Opens immediately, then refreshes only the profile rows without delaying the search field.
	func openCommandPalette() {
		guard windowStack.find(CommandPaletteModel.layerName) == nil else { return }
		let model = CommandPaletteModel(commands: PaletteCommand.commands(profiles: store.profiles, active: store.selectedProfilePath, globalPaused: store.app.globalPaused))
		model.isEditingText = { [unowned self] in router.isEditingText }
		var spec = pageLayer(LayerSpec(name: CommandPaletteModel.layerName) { CommandPaletteView(model: model) })
		spec.onKey = model.handleKey
		spec.focus = { model.fieldFocused = true }
		spec.onCleanup = { [unowned self] in if palette === model { palette = nil } }
		// SwiftUI mounts the field on the next turn; the previous terminal must not receive keys in between.
		router.clearFocus()
		let handle = windowStack.push(spec)
		model.close = { [unowned self] in windowStack.remove(handle) }
		model.run = { [unowned self] action in runPaletteCommand(action) }
		model.counted = { [store] key in store.recordCommandUse(key) }
		palette = model
		Task { [weak self, weak model, store] in
			guard await store.listProfiles(), let self, let model, self.palette === model else { return }
			model.updateProfiles(store.profiles, active: store.selectedProfilePath, globalPaused: store.app.globalPaused)
		}
	}

	private func runPaletteCommand(_ action: PaletteCommand.Action) {
		switch action {
		case .runRepoUpdates: Task { await store.runRepoUpdates() }
		case .toggleGlobalPause: store.dispatch(.setGlobalPaused(!store.app.globalPaused))
		case .workspaceHub: openWorkspaceHub(on: .agents)
		case .openFile: openQuickOpen()
		case .newShell: store.dispatch(.openShell)
		case .addRepo:
			if let target = store.addRepoTargetOfActiveTab() { openAddRepoDialog(for: target) {} }
		case .cloneRepo:
			guard let profile = store.selectedProfilePath else {
				store.showError("No active profile — open the Workspace Hub and set one first")
				return
			}
			openCloneRepoDialog(profilePath: profile) { _ in }
		case .closeSession:
			if let tab = store.app.window.activeTab { store.dispatch(.closeTab(id: tab)) }
		case .health: openHealthHub()
		case .usage: openUsage()
		case .newProfile: openSettingsHub(.newProfile)
		case .settings: openSettingsHub(.list)
		case .promptSections:
			if let settings { settings.select(.agentPrompt) } else { openSettingsHub(.agentPrompt) }
		case .switchProfile(let path):
			Task { [unowned self, store] in
				await store.dispatch(.selectProfile(path: path)).value
				openWorkspaceHub()
			}
		case .duplicate: duplicateCurrentSession()
		case .repurpose: repurposeCurrentSession()
		}
	}

	private func duplicateCurrentSession() {
		let window = store.app.window
		guard let tab = window.tabs.first(where: { $0.id == window.activeTab }),
		      case .workspace(let path) = tab.session.kind, let profile = tab.session.profilePath else {
			store.showError("Cannot duplicate: the current session has no associated workspace")
			return
		}
		Task { [unowned self, store] in
			await store.dispatch(.selectProfile(path: profile)).value
			guard let workspace = store.workspaces.first(where: { $0.path == path }) else {
				store.showError("Cannot duplicate: the current workspace could not be found")
				return
			}
			openWorkspaceHub()
			openNewTaskDialog(duplicating: workspace)
		}
	}

	private func repurposeCurrentSession() {
		let window = store.app.window
		guard let tab = window.tabs.first(where: { $0.id == window.activeTab }),
		      case .workspace(let path) = tab.session.kind else {
			store.showError("Cannot repurpose: the current session has no associated workspace")
			return
		}
		let id = tab.id
		Task { [unowned self, store] in
			guard let title = await store.prepareRepurpose(workspacePath: path),
			      windowStack.find(RepurposeDialogModel.layerName) == nil else { return }
			let model = RepurposeDialogModel(title: title)
			model.clearFocus = { [unowned self] in router.clearFocus() }
			let handle = pushModal(model, in: \.repurposeDialog, focus: { model.focus = .title }) {
				RepurposeDialogView(model: model)
			}
			model.close = { [unowned self] in windowStack.remove(handle) }
			model.submit = { [store] title in Task { await store.repurpose(workspacePath: path, title: title, tab: id) } }
		}
	}

	/// Makes a stack for each new tab, with a progress page while the tab creates its workspace, and tears down the stacks of closed tabs.
	func sync(with tabs: [AppTab]) {
		let previewIDs = Set(tabs.flatMap { $0.previews.map(\.id) })
		previewModels = previewModels.filter { previewIDs.contains($0.key) }
		for id in previewIDs where previewModels[id] == nil { previewModels[id] = PreviewPaneModel() }
		let live = Set(tabs.map(\.id))
		for (id, stack) in tabStacks where !live.contains(id) {
			stack.clear()
			tabStacks[id] = nil
			agentPanels[id] = nil
			if userInboxTab == id {
				store.flushUserInboxDrafts()
				userInbox = nil
				userInboxTab = nil
			}
		}
		for tab in tabs where tabStacks[tab.id] == nil {
			let id = tab.id
			tabStacks[id] = router.makeTabStack { [store] in store.app.window.activeTab == id }
		}
		for tab in tabs {
			guard case .agentSpace = tab.session.kind, let stack = tabStacks[tab.id],
			      stack.find(AgentChatPanel.layerName) == nil else { continue }
			guard let chat = store.agentChat(tab: tab.id) else { continue }
			let model = AgentPanelModel(chat: chat)
			agentPanels[tab.id] = model
			model.composer.onReady = { [weak self] in self?.router.focusActiveTab() }
			let tabID = tab.id
			model.isOnScreen = { [weak self, store, weak stack] in
				guard let self, let stack else { return false }
				return store.app.window.activeTab == tabID && !windowStack.hasOpaqueLayer
					&& stack.top?.id == stack.find(AgentChatPanel.layerName)
			}
			var spec = pageLayer(LayerSpec(name: AgentChatPanel.layerName) { AgentChatPanel(model: model) })
			spec.onKey = model.handle
			spec.focus = model.focus
			spec.onCleanup = { [store] in chat.flushDraft(); store.forgetAgentChat(tab: chat.tab) }
			// Closing the agent is closing its tab, which pauses it (ADR-012).
			spec.onUserDismissRequest = { .veto }
			stack.push(spec)
		}
		for tab in tabs {
			guard case .userInbox = tab.session.kind, let stack = tabStacks[tab.id],
			      stack.find(UserInboxModel.layerName) == nil else { continue }
			pushUserInbox(on: stack, tab: tab.id)
		}
		for tab in tabs where tab.session.kind.isCreation {
			if let stack = tabStacks[tab.id], stack.find(CreationProgressPage.layerName) == nil {
				pushProgressPage(on: stack, tab: tab.id)
			}
		}
	}

	/// The inbox tab's page: its keys (Escape, and the reply bar's send chords), its focus, and no dismissal, since
	/// closing it is closing its tab.
	private func pushUserInbox(on stack: LayerStack, tab: UInt64) {
		let model = UserInboxModel(store: store)
		userInbox = model
		userInboxTab = tab
		var spec = pageLayer(LayerSpec(name: UserInboxModel.layerName) { UserInboxView(model: model) })
		spec.onKey = model.handle
		spec.focus = model.focus
		spec.onUserDismissRequest = { .veto }
		stack.push(spec)
	}

	/// From the launch on: keeps each tab's surfaces and terminal in step with the window's tabs, retiring the progress
	/// pages of the tabs that have their workspace; gives the active tab the focus when it changes; and on a pause or a
	/// resume, updates the open palette and lets a held quit finish if that was all it waited for (a resume, with only
	/// idle agents left: nothing in the running agents changes then).
	func follow(terminals: Terminals) {
		followings += [
			// One follower, so the order is this code's: a new tab, which is also the active one, has its stack before the
			// focus looks for it.
			Following({ [store] in TabsAndActive(tabs: store.app.window.tabs, active: store.app.window.activeTab) }) {
				[unowned self, store] new in
				sync(with: new.tabs)
				terminals.sync(with: new.tabs, store: store) { tab, session in
					self.pushTerminal(session, tab: tab.id) { store.dispatch(.closeTab(id: tab.id)) }
				}
				retireProgressPages(of: new.tabs)
				if new.active != focusedTab {
					focusedTab = new.active
					router.focusActiveTab()
				}
			},
			Following({ [store] in store.app.globalPaused }, initial: false) { [unowned self, store] paused in
				palette?.updateProfiles(store.profiles, active: store.selectedProfilePath, globalPaused: paused)
				finishPendingQuit()
			},
		]
	}

	/// Removes the progress page of each tab that has its workspace; its terminal is already beneath it (`pushTerminal`), so the page reveals it.
	func retireProgressPages(of tabs: [AppTab]) {
		for tab in tabs where !tab.session.kind.isCreation {
			if let stack = tabStacks[tab.id], let page = stack.find(CreationProgressPage.layerName) { stack.remove(page) }
		}
	}

	/// A page, so it takes `q` and Escape from the stack's dismissal, and consumes the plain keys it has no use for, which would otherwise reach whatever has the focus, such as another tab's terminal.
	private func pushProgressPage(on stack: LayerStack, tab: UInt64) {
		let store = store
		var spec = pageLayer(LayerSpec(name: CreationProgressPage.layerName) { CreationProgressPage(store: store, tab: tab) })
		spec.onKey = { $0.isUnusedOnAPage }
		spec.onUserDismissRequest = {
			CreationPageState(store: store, tab: tab).closeOrCancel()
			return .handled
		}
		stack.push(spec)
	}

	/// Opens the Workspace Hub over the window on `kind`, and lists it; it is a page, so a page closing over it lists that kind again.
	func openWorkspaceHub(on kind: HubKind = .workspaces) {
		guard windowStack.find(WorkspaceHubModel.layerName) == nil else { return }
		let router = router!
		let model = WorkspaceHubModel(
			store: store, kind: kind, isEditingText: { router.isEditingText }, clearFocus: { router.clearFocus() })
		var spec = pageLayer(LayerSpec(name: WorkspaceHubModel.layerName) { WorkspaceHubView(model: model) })
		spec.onKey = model.handleKey
		spec.onReveal = model.reload
		spec.onUserDismissRequest = model.dismissDecision
		spec.onCleanup = { [unowned self] in
			model.close()
			if hub === model { hub = nil }
		}
		let handle = windowStack.push(spec)
		let workspaces = model.workspaces, agents = model.agents
		// Opening a workspace closes the hub without asking it, as Ember's `dismissWsHub` does.
		workspaces.openWorkspace = { [unowned self, store] workspace in
			closeHubMenu()
			windowStack.remove(handle)
			store.dispatch(.openWorkspace(workspace))
		}
		agents.open = { [unowned self, store] space in
			closeHubMenu()
			windowStack.remove(handle)
			Task { await store.openAgentSpace(space.name) }
		}
		model.showCheatsheet = { [unowned self] in openCheatsheet() }
		model.toggleMenu = { [unowned self, unowned model] menu in toggleHubMenu(menu, of: model) }
		model.closeMenu = { [unowned self] in closeHubMenu() }
		workspaces.confirm = { [unowned self] confirmation, action in confirm(confirmation, then: action) }
		agents.confirm = workspaces.confirm
		workspaces.newTask = { [unowned self] source in openNewTaskDialog(duplicating: source) }
		agents.newAgent = { [unowned self] in openNewAgentDialog() }
		model.openSettings = { [unowned self] opening in
			closeHubMenu()
			openSettingsHub(opening)
		}
		workspaces.addRepo = { [unowned self, unowned workspaces] workspace in
			closeHubMenu()
			openAddRepoDialog(for: AddRepoTarget(workspace)) { [weak workspaces] in workspaces?.repoAdded() }
		}
		hub = model
		model.load()
	}

	/// `Ctrl+S` (ADR-012): shows the agents, in the Workspace Hub when it is on top, which it never closes, or else in a hub it opens, unless another window surface is open.
	func workspaceHubShortcut() {
		if windowStack.top?.spec.name == WorkspaceHubModel.layerName {
			hub?.show(.agents)
		} else if !windowStack.hasOpaqueLayer {
			openWorkspaceHub(on: .agents)
		}
	}

	/// Opens the New Agent dialog over the Workspace Hub once the profile's repos have loaded; a created agent opens in its tab, closing the hub.
	private func openNewAgentDialog() {
		openDialog(NewAgentDialogModel.layerName) { [unowned self, store] in
			guard let repos = await store.registeredRepos() else { return }
			let bases = if let profile = store.selectedProfilePath { await store.knowledgeBases(profilePath: profile) ?? [] } else { [ListedKnowledgeBase]() }
			let model = NewAgentDialogModel(store: store, repos: repos, bases: bases, clearFocus: { [unowned self] in router.clearFocus() })
			let handle = pushModal(
				model, in: \.newAgent, focus: { model.focus = .name }, dismiss: model.cancel, onCleanup: model.dismissed
			) {
				NewAgentDialogView(model: model)
			}
			model.close = { [unowned self] in windowStack.remove(handle) }
			model.opened = { [unowned self, store] name in
				windowStack.remove(handle)
				if let hub = windowStack.find(WorkspaceHubModel.layerName) { windowStack.remove(hub) }
				Task { await store.openAgentSpace(name) }
			}
			model.refreshFields()
		}
	}

	/// A header dropdown is a popup layer: it routes `q` and Escape to closing it and passes every other key on to the hub, while the hub draws it under its trigger.
	private func toggleHubMenu(_ menu: HubMenu, of model: WorkspaceHubModel) {
		let wasOpen = model.openMenu
		closeHubMenu()
		guard wasOpen != menu else { return }
		var spec = popupLayer(LayerSpec(name: "dropdown-menu") { EmptyView() })
		spec.onCleanup = { [unowned self, unowned model] in
			model.openMenu = nil
			hubMenu = nil
		}
		hubMenu = windowStack.push(spec)
		model.openMenu = menu
	}

	/// Callers close the dropdown before removing the surface beneath it: removing a layer that isn't the top reveals nothing, so the focus wouldn't move on.
	private func closeHubMenu() {
		if let hubMenu { windowStack.remove(hubMenu) }
	}

	/// Opens a dialog on the main actor's next turn, once `open` has loaded what it needs (a profile's repos): from the
	/// key that asks for it until then, and while it is up, asking again (a held or repeated key) opens no second one.
	private func openDialog(_ layer: String, _ open: @escaping @MainActor () async -> Void) {
		guard !opening.contains(layer), windowStack.find(layer) == nil else { return }
		opening.insert(layer)
		Task { [unowned self] in
			defer { opening.remove(layer) }
			await open()
		}
	}

	/// Pushes a modal dialog over the window: its keys and its focus ring, `focus` when its layer gets the focus,
	/// `dismiss` for the user's own dismissal (a click outside it), `onCleanup` for whatever the dialog does when its
	/// layer goes, however it goes, and `slot`, which holds the model while its layer is up and is cleared when the layer
	/// goes, unless another dialog of its kind has taken it meanwhile. Returns the layer, which the dialog's close removes.
	@discardableResult
	private func pushModal<Model: ModalDialogModel>(
		_ model: Model, in slot: ReferenceWritableKeyPath<Surfaces, Model?>, focus: (() -> Void)? = nil,
		dismiss: (() -> Void)? = nil, onCleanup: (() -> Void)? = nil, view: () -> some View
	) -> LayerHandle {
		var spec = modalLayer(LayerSpec(name: Model.layerName, content: view))
		spec.onKey = model.handleKey
		spec.cycleFocus = { model.cycleFocus(backward: $0) }
		spec.focus = focus
		if let dismiss {
			spec.onUserDismissRequest = {
				dismiss()
				return .handled
			}
		}
		spec.onCleanup = { [unowned self] in
			onCleanup?()
			if self[keyPath: slot] === model { self[keyPath: slot] = nil }
		}
		let handle = windowStack.push(spec)
		self[keyPath: slot] = model
		return handle
	}

	/// Shows a confirmation dialog as a modal layer over the window, and runs `action` once the user confirms; cancelling it changes nothing.
	func confirm(_ confirmation: Confirmation, then action: @escaping () -> Void) {
		var handle: LayerHandle?
		let close = { [unowned self] in
			if let handle { windowStack.remove(handle) }
		}
		let model = ConfirmationDialogModel(confirmation, onConfirm: { close(); action() }, onCancel: close)
		handle = pushModal(model, in: \.dialog) { ConfirmationDialogView(model: model) }
	}

	/// Shows who the global hold still waits for, in the toolbar's popover, replacing what it showed.
	func showPauseProgress(_ mode: PauseProgressModel.Mode) {
		let actions: [PauseProgressModel.Action] = switch mode {
		case .pausing:
			[.init(title: "Close", isDefault: true) { [unowned self] in hidePauseProgress() }]
		case .quitting:
			[
				.init(title: "Interrupt and Quit", isDestructive: true) { [unowned self] in
					// This quit replaces the waiting one, which must not quit again once the agents are gone.
					quitPending = false
					hidePauseProgress()
					AppTermination.interruptAndQuit()
				},
				.init(title: "Cancel Quit", isDefault: true) { [unowned self] in
					quitPending = false
					hidePauseProgress()
				},
			]
		case .problems:
			[.init(title: "Quit", isDefault: true) { AppTermination.quitAfterProblems() }]
		}
		pauseProgress = PauseProgressModel(mode: mode, actions: actions)
	}

	/// Shows what went wrong while stopping, and keeps it until the app quits (`shutdownProblems`).
	func showShutdownProblems(_ problems: [String]) {
		quitPending = false
		shutdownProblems = problems
		showPauseProgress(.problems(problems))
	}

	/// What the toolbar's status opens: the shutdown's problems once there are any, else the waiting quit or the hold's progress.
	func showPauseStatus() {
		if let shutdownProblems {
			showPauseProgress(.problems(shutdownProblems))
		} else {
			showPauseProgress(quitPending ? .quitting : .pausing)
		}
	}

	/// Hides the popover; a waiting quit stays armed.
	func hidePauseProgress() {
		pauseProgress = nil
	}

	/// Activates an agent's tab from the popover, hiding it, so that its question can be answered.
	func showAgent(tab: UInt64) {
		hidePauseProgress()
		store.dispatch(.activateTab(id: tab))
	}

	/// Whether a quit can go on now; while agents are still working, it holds them instead, shows who it waits for, and quits by itself once they have stopped (`finishPendingQuit`).
	func mayQuit() -> Bool {
		guard store.quitMustWait else { return true }
		if !store.app.globalPaused { store.dispatch(.setGlobalPaused(true)) }
		quitPending = true
		quitWaitsFor = runningActivities()
		store.logInfo("Quit held: waiting for \(Self.describe(quitWaitsFor))")
		showPauseProgress(.quitting)
		return false
	}

	/// Quits once a pending quit has nothing left to wait for; the log says each change in what it waits for.
	func finishPendingQuit() {
		guard quitPending else { return }
		logQuitWaitChanges()
		guard !store.quitMustWait else { return }
		store.logInfo("Quit held: nothing left to wait for, quitting")
		quitPending = false
		hidePauseProgress()
		terminate()
	}

	/// The running agents' activities, by name: what a held quit waits for.
	private func runningActivities() -> [String: AgentActivity] {
		Dictionary(store.runningAgents.running.map { ($0.name, $0.activity) }, uniquingKeysWith: { first, _ in first })
	}

	private func logQuitWaitChanges() {
		let now = runningActivities()
		for (name, activity) in quitWaitsFor.sorted(by: { $0.key < $1.key }) where now[name] != activity {
			if let next = now[name] {
				store.logInfo("Quit held: \(name) is now \(PauseProgressModel.describe(next)), was \(PauseProgressModel.describe(activity))")
			} else {
				store.logInfo("Quit held: \(name) stopped")
			}
		}
		quitWaitsFor = now
	}

	private static func describe(_ activities: [String: AgentActivity]) -> String {
		activities.sorted { $0.key < $1.key }.map { "\($0.key) (\(PauseProgressModel.describe($0.value)))" }.joined(separator: ", ")
	}

	/// Opens the New Task dialog over the hub, once the selected profile's repos have loaded; with a `source`, it duplicates that workspace's task, with its title and its repos selected.
	/// Creating the task closes the dialog and the hub, then hands the creation to its own tab (`Command.createTask`), as Ember's hand-off does.
	private func openNewTaskDialog(duplicating source: Workspace?) {
		guard store.selectedProfilePath != nil else { return }
		openDialog(NewTaskDialogModel.layerName) { [unowned self, store] in
			// A failed call has its banner; the dialog still opens, as Ember's does.
			let repos = await store.registeredRepos() ?? []
			// The hub may have closed meanwhile, and the dialog would be stranded over a terminal.
			guard let hubHandle = windowStack.find(WorkspaceHubModel.layerName) else { return }
			var handle: LayerHandle?
			let close = { [unowned self] in
				if let handle { windowStack.remove(handle) }
			}
			let selected = Set(repos.filter { source?.repos.contains($0.name) == true }.map(\.path))
			let router = router!
			let model = NewTaskDialogModel(
				repos: repos, title: source?.title ?? "", selected: selected, isDuplicating: source != nil,
				clearFocus: { router.clearFocus() },
				onCreate: { [unowned self] title, repoPaths in
					close()
					closeHubMenu()
					windowStack.remove(hubHandle)
					store.dispatch(.createTask(title: title, repoPaths: repoPaths, sourceWorkspacePath: source?.path))
				},
				onCancel: close)
			if let profile = store.selectedProfilePath {
				// After a clone, the list is the profile's repos again, with the clone selected, as Ember's `refreshAfterClone` does.
				model.cloneRepo = { [unowned self, unowned model, store] in
					openCloneRepoDialog(profilePath: profile) { [weak model] cloned in
						Task {
							guard let repos = await store.registeredRepos(inProfile: profile) else { return }
							model?.reposChanged(repos, selecting: cloned.path)
						}
					}
				}
			}
			closeHubMenu()
			handle = pushModal(model, in: \.newTask, focus: { model.focus = .title }) { NewTaskDialogView(model: model) }
		}
	}

	/// Opens the Add Repo dialog over the window for a workspace, once the repos of the workspace's profile have loaded; a profile with none has a banner instead, as in Ember.
	/// `onAdded` runs once a repo was added, after the store has listed the workspaces again.
	func openAddRepoDialog(for target: AddRepoTarget, onAdded: @escaping () -> Void) {
		openDialog(AddRepoDialogModel.layerName) { [unowned self, store] in
			guard let repos = await store.registeredRepos(inProfile: target.profilePath) else { return }
			guard !repos.isEmpty else {
				store.showError("No repos are registered in this profile")
				return
			}
			let router = router!
			var handle: LayerHandle?
			let close = { [unowned self] in
				if let handle { windowStack.remove(handle) }
			}
			let model = AddRepoDialogModel(
				target: target, repos: repos, store: store, clearFocus: { router.clearFocus() }, close: close, onAdded: onAdded)
			handle = pushModal(model, in: \.addRepo, focus: { model.focus = .filter }, dismiss: model.dismiss) {
				AddRepoDialogView(model: model)
			}
		}
	}

	/// Opens the Clone Repo dialog over the window, cloning into the profile; `onCloned` runs once the repo was cloned, with its path and name.
	/// It opens on the main actor's next turn: a SwiftUI field made while AppKit dispatches the key that opens its dialog (Space on "+ Clone Repo") never gets the focus it is given.
	func openCloneRepoDialog(profilePath: String, onCloned: @escaping (CreatedWorkspace) -> Void) {
		openDialog(CloneRepoDialogModel.layerName) { [unowned self] in
			pushCloneRepoDialog(profilePath: profilePath, onCloned: onCloned)
		}
	}

	private func pushCloneRepoDialog(profilePath: String, onCloned: @escaping (CreatedWorkspace) -> Void) {
		let router = router!
		var handle: LayerHandle?
		let close = { [unowned self] in
			if let handle { windowStack.remove(handle) }
		}
		let model = CloneRepoDialogModel(
			profilePath: profilePath, store: store, clearFocus: { router.clearFocus() }, close: close, onCloned: onCloned)
		handle = pushModal(model, in: \.cloneRepo, focus: { model.focus = .url }, dismiss: model.dismiss) {
			CloneRepoDialogView(model: model)
		}
	}

	/// Opens the Settings Hub over the Workspace Hub, a page, so that closing it reloads the hub, which lists the active profile's workspaces.
	private func openSettingsHub(_ opening: SettingsHubModel.Opening) {
		guard windowStack.find(SettingsHubModel.layerName) == nil else { return }
		let router = router!
		let model = SettingsHubModel(
			store: store, opening: opening, isEditingText: { router.isEditingText }, clearFocus: { router.clearFocus() })
		var spec = pageLayer(LayerSpec(name: SettingsHubModel.layerName) { SettingsHubView(model: model) })
		spec.onKey = model.handleKey
		spec.onCleanup = { [unowned self] in
			if settings === model { settings = nil }
		}
		let handle = windowStack.push(spec)
		model.close = { [unowned self] in windowStack.remove(handle) }
		model.confirm = { [unowned self] confirmation, action in confirm(confirmation, then: action) }
		model.cloneRepo = { [unowned self] profilePath, onCloned in
			openCloneRepoDialog(profilePath: profilePath) { _ in onCloned() }
		}
		settings = model
		model.load()
	}

	/// Opens the Prompt Sections page for a profile (nil: the global inventory alone), on an entry of `profilePath`'s scope
	/// or adding one there; `closed` runs once it's gone, for whatever opened it to read the inventories again.
	func openPromptSections(
		profilePath: String?, select: String? = nil, adding: PromptSectionsModel.Adding? = nil, closed: @escaping () -> Void = {}
	) {
		guard windowStack.find(PromptSectionsModel.layerName) == nil else { return }
		let router = router!
		let profileName = profilePath.flatMap { path in store.profiles.first { $0.path == path }?.name }
		let model = PromptSectionsModel(store: store, profilePath: profilePath, profileName: profileName)
		model.isEditingText = { router.isEditingText }
		model.confirm = { [unowned self] confirmation, action in confirm(confirmation, then: action) }
		var spec = pageLayer(LayerSpec(name: PromptSectionsModel.layerName) { PromptSectionsView(model: model) })
		spec.onKey = model.handleKey
		spec.onCleanup = { [unowned self] in
			if promptSections === model { promptSections = nil }
			closed()
		}
		let handle = windowStack.push(spec)
		model.close = { [unowned self] in windowStack.remove(handle) }
		promptSections = model
		Task { await model.load(select: select, scope: profilePath, adding: adding) }
	}

	/// Runs Health on a page above the Workspace Hub and cancels it on dismissal.
	private func openHealthHub() {
		guard windowStack.find(HealthHubModel.layerName) == nil else { return }
		let model = HealthHubModel(store: store)
		var spec = pageLayer(LayerSpec(name: HealthHubModel.layerName) { HealthHubView(model: model) })
		spec.onKey = model.handleKey
		spec.onCleanup = { [unowned self] in
			model.close()
			if health === model { health = nil }
		}
		windowStack.push(spec)
		health = model
		model.rerun()
	}

	/// Opens the Usage page, or reads the counts again on the open one, which this run has just changed.
	private func openUsage() {
		if windowStack.find(UsageModel.layerName) != nil {
			usage?.load()
			return
		}
		let model = UsageModel(store: store)
		model.confirm = { [unowned self] confirmation, action in confirm(confirmation, then: action) }
		var spec = pageLayer(LayerSpec(name: UsageModel.layerName) { UsageView(model: model) })
		spec.onKey = model.handleKey
		spec.onCleanup = { [unowned self] in if usage === model { usage = nil } }
		windowStack.push(spec)
		usage = model
		model.load()
	}

	/// Opens the guide above any window surface, without stacking duplicates.
	private func openUserGuide() {
		guard windowStack.find(UserGuideModel.layerName) == nil else { return }
		let model = UserGuideModel(store: store)
		userGuide = model
		var spec = pageLayer(LayerSpec(name: UserGuideModel.layerName) { UserGuideView(model: model) })
		spec.onKey = model.handleKey
		spec.onCleanup = { [unowned self] in userGuide = nil }
		windowStack.push(spec)
	}

	/// The hub's shortcuts on a page of their own; `?` closes it as it opened it, and the hub's keys reach nothing meanwhile.
	private func openCheatsheet() {
		guard windowStack.find(Cheatsheet.layerName) == nil else { return }
		let scroll = VimScroll()
		var spec = pageLayer(LayerSpec(name: Cheatsheet.layerName) { Cheatsheet(scroll: scroll) })
		var handle: LayerHandle?
		spec.onKey = { [unowned self] key in
			if key.characters == "?", key.modifiers.isDisjoint(with: [.control, .option, .command]) {
				if let handle { windowStack.remove(handle) }
				return true
			}
			return scroll.handle(key) || key.isUnusedOnAPage
		}
		spec.onCleanup = { [unowned self] in
			if cheatsheet === scroll { cheatsheet = nil }
		}
		handle = windowStack.push(spec)
		cheatsheet = scroll
	}

	static let terminalLayerName = "terminal"

	/// Puts a tab's terminal at the bottom of its stack, as soon as the tab has one, so that it takes the keys before it runs; a tab that created its workspace gets it under its progress page, which `retireProgressPages` then removes.
	func pushTerminal(_ session: TerminalSession, tab: UInt64, onExit: @escaping () -> Void) {
		guard let stack = tabStacks[tab], stack.find(Self.terminalLayerName) == nil else { return }
		var spec = terminalLayer(LayerSpec(name: Self.terminalLayerName) { TerminalPane(session: session) })
		spec.focus = { session.focus() }
		// The tab closes once its process exits, as Ember does; followed for as long as the layer is there.
		let exit = Following({ session.exitCode != nil || session.isClosed }) { ended in if ended { onExit() } }
		spec.onCleanup = { exit.cancel() }
		stack.insertAtBottom(spec)
	}
}

/// Hands the window to the key router once the view is in it, so that the router sees the window's key-downs.
struct KeyRouterInstaller: NSViewRepresentable {
	let router: LayerRouter
	let shortcuts: AppShortcuts

	func makeNSView(context: Context) -> InstallerView {
		InstallerView(router: router, shortcuts: shortcuts)
	}

	func updateNSView(_ view: InstallerView, context: Context) {}

	final class InstallerView: NSView {
		private let router: LayerRouter
		private let shortcuts: AppShortcuts

		init(router: LayerRouter, shortcuts: AppShortcuts) {
			self.router = router
			self.shortcuts = shortcuts
			super.init(frame: .zero)
		}

		@available(*, unavailable)
		required init?(coder: NSCoder) { fatalError() }

		override func viewDidMoveToWindow() {
			super.viewDidMoveToWindow()
			if let window {
				router.install(in: window)
				shortcuts.install(in: window)
				BusyClick.install()
				InputTrace.traceEvents()
			} else {
				router.uninstall()
				shortcuts.uninstall()
			}
		}
	}
}

/// What a modal dialog's model gives the layer `Surfaces.pushModal` pushes it on.
@MainActor
protocol ModalDialogModel: AnyObject {
	static var layerName: String { get }
	func handleKey(_ key: Layers.KeyPress) -> Bool
	func cycleFocus(backward: Bool)
}

extension RepurposeDialogModel: ModalDialogModel {}
extension NewAgentDialogModel: ModalDialogModel {}
extension ConfirmationDialogModel: ModalDialogModel {}
extension NewTaskDialogModel: ModalDialogModel {}
extension AddRepoDialogModel: ModalDialogModel {}
extension CloneRepoDialogModel: ModalDialogModel {}

/// The window's tabs and its active one, followed together (`Surfaces.follow(terminals:)`).
private struct TabsAndActive: Equatable {
	var tabs: [AppTab]
	var active: UInt64?
}
