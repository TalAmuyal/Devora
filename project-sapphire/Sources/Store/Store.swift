import CoreBindings
import Foundation
import Observation
import Synchronization

public enum Command: Sendable {
	case setGlobalPaused(Bool)
	/// Loads the profiles, then the workspaces of the selected profile: the one restored from the app state while it is registered, otherwise the first.
	case load
	/// Selects a profile (`SetActiveProfile`, so that a launch restores it) and lists its workspaces.
	case selectProfile(path: String)
	/// Loads the status of each workspace that has none yet, a few workspaces at a time, each kept as it arrives; `fresh` drops the statuses already loaded first.
	case loadWorkspaceStatuses(fresh: Bool)
	/// Opens a tab with a login shell, outside any profile.
	case openShell
	/// Activates the user inbox's tab, opening it when there is none.
	case openUserInbox
	/// Opens a tab on a workspace, with the workspace's own profile: the selection may have moved on from the profile it was listed for.
	case openWorkspace(Workspace)
	case activateTab(id: UInt64)
	/// Activates the tab after the active one, wrapping around to the first; `activatePreviousTab` goes the other way.
	case activateNextTab
	case activatePreviousTab
	/// Moves the active tab one place towards the end of the tab bar, without wrapping; `moveActiveTabBackward` goes the other way.
	case moveActiveTabForward
	case moveActiveTabBackward
	case closePreview(tab: UInt64, pane: UInt64)
	case resizePreview(tab: UInt64, pane: UInt64, width: UInt32)
	case closeTab(id: UInt64)
	case setTabTitle(id: UInt64, title: String)
	/// Opens a tab named `title` and creates a workspace for it in the selected profile, with these repos; `sourceWorkspacePath` duplicates that workspace's task.
	case createTask(title: String, repoPaths: [String], sourceWorkspacePath: String?)
	/// Cancels the workspace creation running in a tab; a cancel asked for before the creation has started is held until it has.
	case cancelCreation(tab: UInt64)
	/// Answers `StartupProblem.stateUnreadable`: moves the unreadable app state aside, keeping it, and opens a fresh one in its place.
	case startFresh
	/// Removes an error banner.
	case dismissError(id: UInt64)
}

/// Where the app state (the tabs) is kept.
public enum StateStorage: Sendable {
	/// Forgotten when the store goes.
	case inMemory
	case file(path: String)
	/// The app's own, from `sapphireStatePath`: per install suffix, or in `DEVORA_STATE_DIR`.
	case app
}

/// Why the store couldn't open the app state; it has no core until the problem is resolved.
public enum StartupProblem: Equatable, Sendable {
	/// Another process (another Devora Sapphire) holds the state; this one can only quit.
	case stateInUse(path: String)
	/// The state couldn't be opened; the user either starts fresh (`Command.startFresh`) or quits.
	case stateUnreadable(path: String, reason: String)
}

/// The single app store: views read its state and dispatch `Command`s; only the store calls the core.
@MainActor
@Observable
public final class Store {
	/// The window title, from the app bundle: Ember's format, with the install suffix of a side-by-side install.
	public private(set) var windowTitle = "Devora Sapphire"
	/// Core-owned minimum widths and resize bounds, available before tab events fold.
	public private(set) var previewLayoutRules: PreviewLayoutRules?
	public private(set) var profiles: [Profile] = []
	/// Whether the profiles have been listed once: with none, Ember's first-run welcome shows only after a listing that succeeded.
	public private(set) var profilesListed = false
	/// The core-owned active profile, which a launch restores: it decides what the hub lists and where new tasks go, not which profile a workspace opens with.
	public var selectedProfilePath: String? { app.activeProfile }
	public private(set) var workspaces: [Workspace] = []
	/// The statuses loaded so far, by workspace path; a workspace without one is still loading.
	public private(set) var workspaceStatuses: [String: WorkspaceStatus] = [:]
	/// The core-owned app state (tabs and their sessions), folded from the core's events.
	public private(set) var app = AppState.empty
	public private(set) var startupProblem: StartupProblem?
	public private(set) var errorBanners = ErrorBanners()
	/// The latest listing's latencies, with each status's as it arrives; nil without a selected profile.
	public private(set) var loadingLatencies: LoadingLatencies?
	/// The progress of the workspace creations started in this run, by the tab each runs in, until the tab closes or has its workspace.
	public var creations: [UInt64: CreationProgress] { creationRuns.mapValues(\.progress) }
	/// The workspace creations, by tab; one whose tab closed before `create_workspace` returned its id holds the cancel the close asked for until it has.
	private(set) var creationRuns: [UInt64: CreationRun] = [:]
	/// The selected profile's Agent Spaces, as last listed (`AgentSpaces.swift`).
	public internal(set) var agentSpaces: [AgentSpace] = []
	/// Each open agent's status at a glance, by its tab.
	public internal(set) var agentStatuses: [UInt64: AgentStatus] = [:]
	/// The agents whose runtime is still live, from the core, including those whose tab was closed mid-turn; a global hold has stopped everyone once it is empty.
	public internal(set) var runningAgents = RunningAgents(total: 0, running: [])
	/// Called each time `runningAgents` changes, once it holds the new value, so app logic waiting on agents to stop (a held quit) hears of every change, the last one included. A view's `onChange` only runs when SwiftUI next updates that view, coalesced, and may miss the last change.
	@ObservationIgnored public var runningAgentsChanged: (@MainActor () -> Void)?
	/// What each agent's subscriptions and queue come to, as the core last published (`ChatEvent::Inbox`), by its canonical profile and name (`AgentInboxes.swift`).
	public internal(set) var agentInboxes: [AgentInboxKey: InboxSummary] = [:]
	/// Each profile path an inbox was looked up by, resolved once to the core's canonical one (`AgentInboxes.swift`).
	@ObservationIgnored var canonicalProfiles: [String: String] = [:]
	/// What the Mac's state was last told to the core (`watchSystem`); nil before.
	public internal(set) var systemState: SystemState?
	@ObservationIgnored var systemMonitor: SystemMonitor?
	@ObservationIgnored var agentModels: [UInt64: WeakAgentChat] = [:]
	@ObservationIgnored var agentChats: Task<Void, Never>?
	/// The user inbox's counts, or why there's none this run (`UserInbox.swift`).
	public internal(set) var userInboxStatus: UserInboxStatus = .loading
	/// Bumped by every change to the user inbox, whoever made it, so that an open inbox reads what's new.
	public internal(set) var userInboxRevision = 0
	@ObservationIgnored var userInboxEvents: Task<Void, Never>?
	/// The user's own subscriptions' summary, as the core last said (`UserSubscriptions.swift`); nil before it has, or without
	/// an inbox.
	public internal(set) var userSubscriptionsSummary: InboxSummary?
	/// Bumped by every change to the user's subscriptions or their health, so that an open list reads them again.
	public internal(set) var userSubscriptionsRevision = 0
	@ObservationIgnored var userSubscriptionsEvents: Task<Void, Never>?
	/// The replies being written in the inbox, by conversation, kept in the inbox's file (`UserInboxDrafts.swift`).
	public internal(set) var userInboxDrafts: [Int64: String] = [:]
	/// The new message being written in the inbox (to an agent, its subject and text), kept as the drafts are; nil
	/// with none.
	public internal(set) var userInboxNewMessage: UserInboxNewMessage?
	/// What changed in this run and isn't written yet: a quit writes only these, so drafts never read in this run stay.
	@ObservationIgnored var unsavedUserInboxDrafts: Set<Int64> = []
	@ObservationIgnored var unsavedUserInboxNewMessage = false
	@ObservationIgnored var userInboxDraftSave: Task<Void, Never>?
	@ObservationIgnored var userInboxDraftsRead = false

	/// Asks the window's display link to call `foldPending()` on its next frame; without one, events fold on the main actor's next turn.
	@ObservationIgnored public var requestFrame: (@MainActor () -> Void)?

	/// The User Defaults' Appearance, which the app applies (ADR-010); read when the core opens, and again after it's written.
	public private(set) var appearance: Appearance = .automatic
	/// The User Defaults' terminal palette, which the terminals draw in; read as `appearance` is.
	public private(set) var terminalPalette: TerminalPaletteName = .selenized

	@ObservationIgnored public let log: AppLog
	@ObservationIgnored private let configPath: String?
	@ObservationIgnored var core: DevoraCore?
	/// The agent launch prompt completions last resolved, and when (`completionLaunch`).
	@ObservationIgnored var completionLaunchCache: (launch: AgentLaunch, at: Date)?
	@ObservationIgnored private let inbox = Inbox()
	@ObservationIgnored private var stateEvents: Task<Void, Never>?
	/// Whether `app` has folded the subscription's first event, the core's snapshot; an early fold must come after it, or the snapshot would undo it.
	@ObservationIgnored private(set) var hasFoldedInitialState = false
	@ObservationIgnored private var initialStateWaiters: [CheckedContinuation<Void, Never>] = []
	/// Whether the state's events stopped (the subscription closed or failed); no snapshot can come after that.
	@ObservationIgnored private var stateEventsStopped = false
	@ObservationIgnored private var reportedErrors: Task<Void, Never>?
	/// Bumped by each selection, so that a later selection wins over a slower, earlier one.
	@ObservationIgnored private var selectionGeneration = 0
	/// Bumped whenever the statuses are dropped, so that the loads started before can't store theirs.
	@ObservationIgnored private var statusGeneration = 0
	@ObservationIgnored private var statusesLoading: Set<String> = []
	/// When the listing `loadingLatencies` describes started; its times count from here.
	@ObservationIgnored private var latencyOrigin = ContinuousClock.now
	/// Every error shown since the last `scrapeErrors()`, for the acceptance tests, as Ember records them.
	@ObservationIgnored private var recordedErrors: [String] = []

	/// `configPath` overrides the global config file (`nil`: `DEVORA_CONFIG_PATH`, then `~/.config/devora/config.json`).
	/// `log` is where the store and the core write, and where the core reports its errors from.
	public init(configPath: String?, state: StateStorage, log: AppLog) {
		self.configPath = configPath
		self.log = log
		reportedErrors = pullReportedErrors()
		if let title = try? call("sapphire_window_title", { try sapphireWindowTitle(resourcesDir: Bundle.main.resourcePath) }) {
			windowTitle = title
		}
		open(state)
	}

	private func open(_ state: StateStorage) {
		do {
			let statePath: String? = switch state {
			case .inMemory: nil
			case .file(let path): path
			case .app: try sapphireStatePath(resourcesDir: Bundle.main.resourcePath)
			}
			let core = try DevoraCore(configPath: configPath, statePath: statePath, log: log)
			previewLayoutRules = try core.previewLayoutRules()
			self.core = core
			readLook(core)
			stateEvents = pullStateEvents(from: try core.subscribe())
			agentChats = pullAgentStatuses(from: try core.subscribeAgentChats())
			userInboxEvents = pullUserInbox(core)
			userSubscriptionsEvents = pullUserSubscriptions(core)
		} catch CoreError.StateInUse(let path, _) {
			startupProblem = .stateInUse(path: path)
		} catch CoreError.StateUnreadable(let path, let message) {
			startupProblem = .stateUnreadable(path: path, reason: message)
		} catch {
			showError("the core failed to start: \(Self.describe(error))")
		}
	}

	isolated deinit {
		stateEvents?.cancel()
		reportedErrors?.cancel()
		agentChats?.cancel()
		userInboxEvents?.cancel()
		userSubscriptionsEvents?.cancel()
	}

	@discardableResult
	public func dispatch(_ command: Command) -> Task<Void, Never> {
		switch command {
		case .setGlobalPaused(let paused):
			apply(.setGlobalPaused(paused: paused))
		case .load:
			return Task { await load() }
		case .selectProfile(let path):
			return Task {
				guard let core else { return }
				await select(path, core: core)
			}
		case .loadWorkspaceStatuses(let fresh):
			loadWorkspaceStatuses(fresh: fresh)
		case .openShell:
			apply(Self.openShell)
		case .openUserInbox:
			apply(.openUserInbox)
		case .startFresh:
			startFresh()
		case .openWorkspace(let workspace):
			apply(.openSession(
				title: workspace.title.isEmpty ? workspace.id : workspace.title,
				kind: .workspace(path: workspace.path),
				profilePath: workspace.profilePath))
		case .activateTab(let id):
			apply(.activateTab(tab: id))
		case .activateNextTab:
			apply(.activateNext)
		case .activatePreviousTab:
			apply(.activatePrevious)
		case .moveActiveTabForward:
			apply(.moveActiveTabForward)
		case .moveActiveTabBackward:
			apply(.moveActiveTabBackward)
		case .resizePreview(let tab, let pane, let width):
			apply(.resizePreview(tab: tab, pane: pane, width: width))
		case .closePreview(let tab, let pane):
			apply(.closePreview(tab: tab, pane: pane))
		case .closeTab(let id):
			if agentModels[id]?.value?.flushDraft() != false { apply(.closeSession(tab: id)) }
		case .setTabTitle(let id, let title):
			apply(.setTitle(tab: id, title: title))
		case .createTask(let title, let repoPaths, let source):
			return Task { await createTask(title: title, repoPaths: repoPaths, sourceWorkspacePath: source) }
		case .cancelCreation(let tab):
			creationRun(tab: tab).cancel()
		case .dismissError(let id):
			errorBanners.dismiss(id: id)
		}
		return Task {}
	}

	/// Whether core events are waiting to be folded (`foldPending`).
	public var hasPendingEvents: Bool { !inbox.isEmpty }

	/// Folds the events that arrived since the last fold into `app`, as one change.
	public func foldPending() {
		let events = inbox.drain()
		guard !events.isEmpty else { return }
		var app = self.app
		for event in events {
			followCreation(event, in: app)
			app.apply(event)
			if case .agentDraftCleared(let profile, let name, let text) = event {
				for reference in agentModels.values {
					if let model = reference.value, model.profile == profile, model.name == name { model.draftCleared(text) }
				}
			}
		}
		self.app = app
		if !hasFoldedInitialState, events.contains(where: { if case .snapshot = $0 { true } else { false } }) {
			hasFoldedInitialState = true
			resumeInitialStateWaiters()
		}
	}

	private func resumeInitialStateWaiters() {
		for waiter in initialStateWaiters { waiter.resume() }
		initialStateWaiters = []
	}

	/// Returns once `app` has folded the core's initial snapshot, folding at once rather than on the next frame, so that a hidden window's stopped display link can't hold it up.
	private func untilInitialState() async {
		guard stateEvents != nil, !hasFoldedInitialState, !stateEventsStopped else { return }
		foldPending()
		guard !hasFoldedInitialState else { return }
		await withCheckedContinuation { initialStateWaiters.append($0) }
	}

	/// The launch spec of the terminal with this id, from its tab's session.
	public func terminalSpec(id: UInt64) async throws -> TerminalSpec {
		guard let core else { throw CoreError.Failed(message: "the core isn't running") }
		let resources = Bundle.main.resourcePath
		return try await call("terminal_spec") { try core.terminalSpec(pane: id, resourcesDir: resources) }
	}

	/// Whether the core's app state has no tabs, as after a launch that restored none; read from the core, since its events fold on a later frame.
	public func hasNoTabs() -> Bool {
		guard let core, let snapshot = try? call("snapshot", { try core.snapshot() }) else { return false }
		return snapshot.window.tabs.isEmpty
	}

	/// The repos a task in the selected profile can use; nil when the call failed.
	public func registeredRepos() async -> [RepoInfo]? {
		guard let profile = selectedProfilePath else { return nil }
		return await registeredRepos(inProfile: profile)
	}

	/// The repos of the profile, those its config lists, then those under its `repos/`; nil when the call failed.
	public func registeredRepos(inProfile profile: String) async -> [RepoInfo]? {
		guard let core else { return nil }
		return try? await call("get_registered_repos") { try core.getRegisteredRepos(profilePath: profile) }
	}

	/// What Add Repo adds to from the active tab: its session's workspace, with the session's profile; nil, with a banner, when the active tab has no workspace, as Ember's palette command refuses.
	public func addRepoTargetOfActiveTab() -> AddRepoTarget? {
		let window = app.window
		guard let tab = window.tabs.first(where: { $0.id == window.activeTab }),
		      case .workspace(let path) = tab.session.kind, let profile = tab.session.profilePath
		else {
			showError("Cannot add a repo: the current session has no associated workspace")
			return nil
		}
		return AddRepoTarget(workspacePath: path, profilePath: profile)
	}

	/// Where cloning `url` into the profile would put the repo, for the Clone Repo dialog's hint; nil when `url` isn't one it can clone.
	public func cloneDestination(profilePath: String, url: String) -> String? {
		guard let core else { return nil }
		return (try? call("clone_destination") { try core.cloneDestination(profilePath: profilePath, url: url) }) ?? nil
	}

	/// Starts an add-repo or a clone: the run it returns has its progress, then its outcome, which `onEnd` gets once the store has followed it.
	/// A repo added to a workspace lists the workspaces again first, so that a status loaded after `onEnd` reads the new worktree too.
	public func startRepoOperation(
		_ request: RepoOperationRequest, onEnd: @escaping @MainActor (CreationOutcome) -> Void
	) -> CreationRun {
		let run = CreationRun { [weak self] id in self?.cancelWorkspaceOperation(id: id) }
		Task {
			await drive(run, request)
			guard let outcome = run.outcome else { return }
			if case .addRepo(let path, _, _) = request, case .done = outcome, let core {
				await workspaceChanged(path, core: core)
			}
			onEnd(outcome)
		}
		return run
	}

	/// Ends a workspace's task (`remove_task`: its repos' changes are discarded and their HEADs detached; the worktrees stay), then lists the workspaces again; returns whether the task was removed.
	@discardableResult
	public func removeTask(_ workspace: Workspace) async -> Bool {
		guard let core else { return false }
		let path = workspace.path
		guard (try? await call("remove_task", { try core.removeTask(workspacePath: path) })) != nil else { return false }
		await workspaceChanged(path, core: core)
		return true
	}

	/// Checks worktrees before showing the repurpose prompt; the core checks again on commit.
	public func prepareRepurpose(workspacePath: String) async -> String? {
		guard let core else { return nil }
		return try? await call("prepare_repurpose_task") { try core.prepareRepurposeTask(workspacePath: workspacePath) }
	}

	public func repurpose(workspacePath: String, title: String, tab: UInt64) async {
		guard let core else { return }
		guard (try? await call("repurpose_task", { try core.repurposeTask(workspacePath: workspacePath, newTitle: title) })) != nil else { return }
		if app.window.tabs.contains(where: { $0.id == tab }) { dispatch(.setTabTitle(id: tab, title: title)) }
		await workspaceChanged(workspacePath, core: core)
	}

	/// Deletes a workspace (`delete_workspace`: its worktrees, then its directory), then lists the workspaces again; returns whether it was deleted.
	@discardableResult
	public func deleteWorkspace(_ workspace: Workspace) async -> Bool {
		guard let core else { return false }
		let path = workspace.path
		guard (try? await call("delete_workspace", { try core.deleteWorkspace(workspacePath: path) })) != nil else { return false }
		await workspaceChanged(path, core: core)
		return true
	}

	/// What the profile form's root path would be (`validate_profile_path`); nil when the call failed.
	public func validateProfilePath(_ path: String) async -> ProfilePathValidation? {
		guard let core else { return nil }
		return try? await call("validate_profile_path") { try core.validateProfilePath(path: path) }
	}

	/// Registers the profile at `path` (`register_profile`): an existing profile as it is, or a new one, created there with `name`; nil when the call failed.
	public func registerProfile(path: String, name: String) async -> RegisteredProfile? {
		guard let core else { return nil }
		return try? await call("register_profile") { try core.registerProfile(path: path, name: name) }
	}

	/// Removes a profile from the registry (`unregister_profile`), leaving its directory on disk, then loads again, which selects the first profile if it was the selected one; returns whether it was removed.
	/// Ember refuses while tabs use the profile (`tabs(usingProfile:)`), which is the caller's to check.
	@discardableResult
	public func unregisterProfile(path: String) async -> Bool {
		guard let core, (try? await call("unregister_profile", { try core.unregisterProfile(path: path) })) != nil else { return false }
		await load()
		return true
	}

	/// The open tabs whose session belongs to the profile.
	public func tabs(usingProfile path: String) -> [AppTab] {
		app.window.tabs.filter { $0.session.profilePath == path }
	}

	/// Lists the profiles again, leaving the selection and the workspaces as they are; returns whether the call succeeded.
	@discardableResult
	public func listProfiles() async -> Bool {
		guard let core, let profiles = try? await call("list_profiles", { try core.listProfiles() }) else { return false }
		self.profiles = profiles
		profilesListed = true
		return true
	}

	/// Makes a profile the active one at once, as the Settings Hub does before it closes; the listing that follows (the Workspace Hub's reload) lists its workspaces.
	public func activateProfile(_ path: String) {
		guard path != selectedProfilePath else { return }
		setActiveProfile(path)
	}

	/// The workspaces of any profile, for the Settings Hub's counts; nil when the call failed.
	public func workspaces(inProfile profile: String) async -> [Workspace]? {
		guard let core else { return nil }
		return try? await call("list_workspaces") { try core.listWorkspaces(profilePath: profile) }
	}

	/// The config settings of a profile, or of the User Defaults without one (`get_config_settings`); nil when the call failed.
	public func configSettings(profilePath: String?) async -> ConfigSettings? {
		guard let core else { return nil }
		return try? await call("get_config_settings") { try core.getConfigSettings(profilePath: profilePath) }
	}

	/// Stores a config setting in a profile, or in the User Defaults without one; a nil `value` removes the key, so the scope inherits it (`set_config_setting`).
	/// Returns whether it was stored.
	@discardableResult
	public func setConfigSetting(profilePath: String?, key: String, value: String?) async -> Bool {
		guard let core else { return false }
		let stored = (try? await call("set_config_setting") { try core.setConfigSetting(profilePath: profilePath, key: key, value: value) }) != nil
		if stored, key == "appearance" || key == "terminal.palette" { readLook(core) }
		return stored
	}

	/// A config that can't be read keeps the appearance and the terminal palette as they are, without a banner of its own:
	/// listing the profiles reports it.
	private func readLook(_ core: DevoraCore) {
		if let appearance = try? core.appearance() { self.appearance = appearance }
		if let palette = try? core.terminalPalette() { terminalPalette = palette }
	}

	/// Reads Claude settings against this store's user config; errors follow the normal banner path.
	public func claudeSettings(profilePath: String?) async -> ClaudeSettings? {
		guard let core else { return nil }
		return try? await call("get_claude_settings") { try core.getClaudeSettings(profilePath: profilePath) }
	}

	public func claudeSettingChoices() async -> ClaudeSettingChoices? {
		guard let core else { return nil }
		return try? await call("get_claude_setting_choices") { try core.getClaudeSettingChoices() }
	}

	public func setClaudeSetting(profilePath: String?, key: String, value: ClaudeValue?) async -> Bool {
		guard let core else { return false }
		return (try? await call("set_claude_setting") { try core.setClaudeSetting(profilePath: profilePath, key: key, value: value) }) != nil
	}

	/// The models the scope's config describes, each with where it is written; or why the list can't be read, which
	/// the Models card shows in the list's place, so there's no banner.
	public func modelEntries(profilePath: String?) async -> Result<[ModelEntry], ModelEntriesFailure> {
		guard let core else { return .failure(ModelEntriesFailure(message: "the core isn't running")) }
		return await Task.detached {
			Result { try core.getModelEntries(profilePath: profilePath) }.mapError { ModelEntriesFailure(message: Self.describe($0)) }
		}.value
	}

	/// What stops `draft` from being saved at the scope, by the core's rules, as it is typed. On the main actor, and the
	/// core reads the scope's config file each time: the file is small, and the answer stays true if it changes under the
	/// sheet.
	public func checkModelEntry(profilePath: String?, previousID: String?, draft: ModelEntryDraft) -> ModelEntryProblem? {
		guard let core else { return nil }
		return (try? core.checkModelEntry(profilePath: profilePath, previousId: previousID, draft: draft)) ?? nil
	}

	/// Saves `draft` at the scope; answers why it was refused, which the sheet shows, or nil once written.
	public func setModelEntry(profilePath: String?, previousID: String?, draft: ModelEntryDraft) async -> String? {
		guard let core else { return "the core isn't running" }
		return await Task.detached {
			do {
				try core.setModelEntry(profilePath: profilePath, previousId: previousID, draft: draft)
				return nil
			} catch {
				return Self.describe(error)
			}
		}.value
	}

	public func removeModelEntry(profilePath: String?, id: String) async -> Bool {
		guard let core else { return false }
		return (try? await call("remove_model_entry") { try core.removeModelEntry(profilePath: profilePath, id: id) }) != nil
	}

	/// The profile's knowledge bases, each with whether it still resolves; nil when the read failed, with its banner.
	public func knowledgeBases(profilePath: String) async -> [ListedKnowledgeBase]? {
		guard let core else { return nil }
		return try? await call("list_knowledge_bases") { try core.listKnowledgeBases(profilePath: profilePath) }
	}

	/// What stops `base` from replacing the base at `previous` (or being added), by the core's rules, as it is typed.
	public func checkKnowledgeBase(profilePath: String, previous: KnowledgeBaseLocation?, base: KnowledgeBase) -> KnowledgeBaseRefusal? {
		guard let core else { return nil }
		return (try? core.checkKnowledgeBase(profilePath: profilePath, previous: previous, base: base)) ?? nil
	}

	/// Adds `base`, replaces the base at `previous` with it, or removes that base (no `base`); answers why it was refused, which the sheet shows, or nil once written.
	public func writeKnowledgeBase(profilePath: String, previous: KnowledgeBaseLocation?, base: KnowledgeBase?) async -> String? {
		guard let core else { return "the core isn't running" }
		return await Task.detached {
			do {
				try core.writeKnowledgeBase(profilePath: profilePath, previous: previous, base: base)
				return nil
			} catch {
				return Self.describe(error)
			}
		}.value
	}

	/// How to contribute, as the sheet offers it for each kind of base.
	public func knowledgeBaseDefaults() -> KnowledgeBaseDefaults? {
		try? core?.knowledgeBaseDefaults()
	}

	public func asanaTokenStatus() async -> Bool? {
		guard let core else { return nil }
		return try? await call("get_asana_token_status") { try core.getAsanaTokenStatus() }
	}

	public func setAsanaToken(_ token: String) async -> Bool {
		guard let core else { return false }
		return (try? await call("set_asana_token") { try core.setAsanaToken(token: token) }) != nil
	}

	public func clearAsanaToken() async -> Bool {
		guard let core else { return false }
		return (try? await call("clear_asana_token") { try core.clearAsanaToken() }) != nil
	}

	/// Writes the latest load's latencies to `<profile>/diagnostics/hub-profile-<timestamp>.json` and returns the file's path; nil when there is nothing to write or the write failed.
	public func saveLoadingLatencies() async -> String? {
		guard let core, let latencies = loadingLatencies else { return nil }
		let encoder = JSONEncoder()
		encoder.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
		guard let data = try? encoder.encode(latencies) else { return nil }
		let json = String(decoding: data, as: UTF8.self)
		let profile = latencies.profilePath
		return try? await call("save_profiling_report") { try core.saveProfilingReport(profilePath: profile, reportJson: json) }
	}

	/// THE way to surface an error, as Ember's `showError`: recorded for the tests, written to the log, and shown on a banner.
	public func showError(_ message: String) {
		try? log.write(level: .error, message: message)
		banner(message)
	}

	/// Writes a problem that degrades rather than fails to the log, with no banner.
	public func logWarning(_ message: String) {
		try? log.write(level: .warn, message: message)
	}

	/// Writes what the app did to the log, for a reader who wasn't watching (a held quit's steps).
	public func logInfo(_ message: String) {
		try? log.write(level: .info, message: message)
	}

	/// The errors shown since the last call, which it clears.
	public func scrapeErrors() -> [String] {
		defer { recordedErrors.removeAll() }
		return recordedErrors
	}

	private func banner(_ message: String) {
		recordedErrors.append(message)
		errorBanners.show(message)
	}

	private static let openShell = StateCommand.openSession(title: "Shell", kind: .shell, profilePath: nil)

	/// The core opens the creation's tab and records its outcome in the app state; the store follows its progress for the progress page.
	private func createTask(title: String, repoPaths: [String], sourceWorkspacePath: String?) async {
		guard let core, let profile = selectedProfilePath,
		      let creation = try? await call("create_workspace", {
		      	try core.createWorkspace(profilePath: profile, repoPaths: repoPaths, taskName: title, sourceWorkspacePath: sourceWorkspacePath)
		      })
		else { return }
		let tab = creation.tab
		creationRun(tab: tab).started(id: creation.id)
		let events = creation.events
		Task.detached { [weak self] in
			do {
				for try await batch in Batches(events) {
					await self?.creationProgressed(tab: tab, batch)
					if batch.contains(where: \.isLast) { break }
				}
			} catch {
				await self?.showError("the progress of task creation stopped: \(Self.describe(error))")
			}
			try? events.close()
		}
	}

	/// Creation events are a handful per second at most (the prepare-command's output aside, which comes in batches), so each batch hops to the main actor as it comes.
	private func creationProgressed(tab: UInt64, _ events: [CreationEvent]) {
		guard let run = creationRuns[tab] else { return }
		run.progressed(events)
		// The core closes a cancelled creation's tab, and its run goes with it (`followCreation`). It goes now only when
		// the tab is gone already (a cancel held until the creation started): going before the tab's close folds would
		// make that fold take the tab for one whose creation hasn't returned its id yet, and hold a run that never ends.
		if run.outcome == .cancelled, !app.window.tabs.contains(where: { $0.id == tab }) { creationRuns[tab] = nil }
	}

	/// The tab's creation run, made by whichever comes first: `create_workspace` returning, or the tab closing.
	private func creationRun(tab: UInt64) -> CreationRun {
		if let run = creationRuns[tab] { return run }
		let run = CreationRun { [weak self] id in self?.cancelWorkspaceOperation(id: id) }
		creationRuns[tab] = run
		return run
	}

	/// Runs a repo operation until it ends; its events are a handful per second at most, so each batch comes to the main actor as it arrives.
	private func drive(_ run: CreationRun, _ request: RepoOperationRequest) async {
		let name = switch request {
		case .addRepo: "add_repo_to_workspace"
		case .cloneRepo: "clone_repo_into_profile"
		}
		guard let core, let operation = try? await call(name, {
			switch request {
			case .addRepo(let workspace, let source, let dirName):
				try core.addRepoToWorkspace(workspacePath: workspace, sourceRepoPath: source, worktreeDirName: dirName)
			case .cloneRepo(let profile, let url):
				try core.cloneRepoIntoProfile(profilePath: profile, url: url)
			}
		}) else {
			run.end(.notStarted)
			return
		}
		run.started(id: operation.id)
		let events = operation.events
		do {
			for try await batch in Batches(events) {
				run.progressed(batch)
				if !run.isRunning { break }
			}
		} catch {
			showError("the progress of \(name) stopped: \(Self.describe(error))")
		}
		try? events.close()
		run.end(.failed("the progress stopped before the end"))
	}

	private func cancelWorkspaceOperation(id: UInt32) {
		guard let core else { return }
		try? call("cancel_workspace_creation") { try core.cancelWorkspaceCreation(id: id) }
	}

	/// A creation's progress goes once its tab has its workspace or is closed; closing the tab of a creation that is running, or has yet to return its id, cancels it.
	/// `app` is the state before the event, where a closed tab still is.
	private func followCreation(_ event: StateEvent, in app: AppState) {
		switch event {
		case .sessionChanged(let tab, let session):
			if case .workspace = session.kind { creationRuns[tab] = nil }
		case .sessionClosed(let tab):
			guard app.window.tabs.first(where: { $0.id == tab })?.session.kind == .creatingWorkspace else {
				creationRuns[tab] = nil
				return
			}
			let run = creationRun(tab: tab)
			run.cancel()
			// One without its id yet stays until `create_workspace` returns it, and goes once cancelled.
			if run.hasStarted { creationRuns[tab] = nil }
		default:
			break
		}
	}

	private func startFresh() {
		guard case .stateUnreadable(let path, _) = startupProblem,
		      let aside = try? call("set_aside_state", { try setAsideState(path: path) })
		else { return }
		logWarning("Moved the unreadable app state aside to \(aside)")
		startupProblem = nil
		open(.file(path: path))
	}

	/// State commands apply in order and quickly (a reducer and one small SQLite transaction), so they run synchronously; their changes arrive through the subscription.
	@discardableResult
	private func apply(_ command: StateCommand) -> Bool {
		guard let core else { return false }
		return (try? call("dispatch") { try core.dispatch(command: command) }) != nil
	}

	/// Resolve the weak store only on the main actor. Retaining it across the hop delays teardown and keeps its database locked.
	private func pullStateEvents(from subscription: StateSubscription) -> Task<Void, Never> {
		let inbox = inbox
		return Task.detached { [weak self] in
			do {
				for try await batch in Batches(subscription) {
					if inbox.append(batch) {
						await MainActor.run { [weak self] in self?.eventsArrived() }
					}
				}
			} catch {
				await MainActor.run { [weak self] in
					self?.showError("the app state's events stopped: \(Self.describe(error))")
				}
			}
			// Ended or failed, possibly before its snapshot: what waits for that snapshot goes on without it.
			await MainActor.run { [weak self] in
				self?.stateEventsStopped = true
				self?.resumeInitialStateWaiters()
			}
		}
	}

	private func eventsArrived() {
		if let requestFrame, initialStateWaiters.isEmpty { requestFrame() } else { foldPending() }
	}

	/// The core already wrote the errors it reports to the log, so they only need their banners; they are rare, so each batch hops to the main actor as it comes.
	private func pullReportedErrors() -> Task<Void, Never>? {
		guard let subscription = try? call("errors", { try log.errors() }) else { return nil }
		return Task.detached { [weak self] in
			do {
				for try await batch in Batches(subscription) {
					await MainActor.run { [weak self] in self?.bannerAll(batch) }
				}
			} catch {
				await MainActor.run { [weak self] in
					self?.showError("the core's error reports stopped: \(Self.describe(error))")
				}
			}
		}
	}

	private func bannerAll(_ messages: [String]) {
		for message in messages { banner(message) }
	}

	/// Loads the profiles, then the workspaces of the selected profile; returns whether every call succeeded.
	/// The selection is `selecting` when it is listed, otherwise the core's active profile (read from the core, since its events fold on a later frame) while it is registered, otherwise the first profile, or none.
	@discardableResult
	public func load(selecting preferred: String? = nil) async -> Bool {
		guard let core else { return false }
		let started = ContinuousClock.now
		guard let profiles = try? await call("list_profiles", { try core.listProfiles() }) else { return false }
		let listProfiles = LoadingLatencies.Phase(from: started, to: .now, origin: started)
		self.profiles = profiles
		profilesListed = true
		let active = try? await call("snapshot", { try core.snapshot().activeProfile })
		let selected = profiles.first { $0.path == preferred } ?? profiles.first { $0.path == active } ?? profiles.first
		return await select(selected?.path, core: core, started: started, listProfiles: listProfiles)
	}

	/// The profiles and the selected one, as `load` makes them, without listing the workspaces: what the Workspace Hub's agents need.
	public func loadProfiles(selecting preferred: String? = nil) async -> Bool {
		guard let core, let profiles = try? await call("list_profiles", { try core.listProfiles() }) else { return false }
		self.profiles = profiles
		profilesListed = true
		let active = try? await call("snapshot", { try core.snapshot().activeProfile })
		let selected = (profiles.first { $0.path == preferred } ?? profiles.first { $0.path == active } ?? profiles.first)?.path
		await untilInitialState()
		if selected != selectedProfilePath { setActiveProfile(selected) }
		return true
	}

	@discardableResult
	private func select(
		_ path: String?, core: DevoraCore, started: ContinuousClock.Instant = .now,
		listProfiles: LoadingLatencies.Phase = .zero
	) async -> Bool {
		await untilInitialState()
		setActiveProfile(path)
		let generation = selectionGeneration
		guard let path else {
			workspaces = []
			loadingLatencies = nil
			return true
		}
		let listStarted = ContinuousClock.now
		let list = try? await call("list_workspaces") { try core.listWorkspaces(profilePath: path) }
		guard generation == selectionGeneration else { return false }
		workspaces = list ?? []
		let listed = ContinuousClock.now
		latencyOrigin = started
		loadingLatencies = LoadingLatencies(
			timestamp: Date.now.ISO8601Format(),
			profileName: profiles.first { $0.path == path }?.name ?? "",
			profilePath: path,
			workspaceCount: workspaces.count,
			phases: .init(
				listProfiles: listProfiles,
				listWorkspaces: .init(from: listStarted, to: listed, origin: started),
				totalLoad: .init(from: started, to: listed, origin: started)),
			workspaceStatuses: [])
		return list != nil
	}

	/// Makes `path` the core's active profile, dropping another profile's statuses and superseding a slower, earlier selection.
	private func setActiveProfile(_ path: String?) {
		if path != selectedProfilePath { dropWorkspaceStatuses() }
		// Folded at once, so that whatever reads the selection once the workspaces are listed sees it; its event, folded later, sets it again.
		if apply(.setActiveProfile(profilePath: path)) { app.apply(.activeProfileChanged(profilePath: path)) }
		selectionGeneration += 1
	}

	/// After a workspace's task was removed or the workspace deleted: its status is stale and the list may have changed.
	private func workspaceChanged(_ path: String, core: DevoraCore) async {
		workspaceStatuses[path] = nil
		guard let profile = selectedProfilePath,
		      let list = try? await call("list_workspaces", { try core.listWorkspaces(profilePath: profile) }),
		      selectedProfilePath == profile
		else { return }
		workspaces = list
	}

	private func dropWorkspaceStatuses() {
		workspaceStatuses = [:]
		statusesLoading = []
		statusGeneration += 1
	}

	private nonisolated static let concurrentStatusLoads = 4

	/// Each workspace's repos are read in parallel, so taking a few workspaces at a time bounds the processes, as Ember's single batch does.
	private func loadWorkspaceStatuses(fresh: Bool) {
		guard let core else { return }
		if fresh { dropWorkspaceStatuses() }
		// The active ones first, since the hub opens on them.
		let pending = (workspaces.filter(\.active) + workspaces.filter { !$0.active })
			.filter { workspaceStatuses[$0.path] == nil && !statusesLoading.contains($0.path) }
		guard !pending.isEmpty else { return }
		statusesLoading.formUnion(pending.map(\.path))
		let generation = statusGeneration
		let requests = pending.map { StatusRequest(path: $0.path, repos: $0.repos) }
		Task.detached { [weak self] in
			await withTaskGroup(of: StatusLoad.self) { group in
				var next = requests.makeIterator()
				func start(_ request: StatusRequest) {
					group.addTask {
						let started = ContinuousClock.now
						let result = Result { try core.workspaceStatus(workspacePath: request.path, repoNames: request.repos) }
						return StatusLoad(request: request, result: result, started: started, finished: .now)
					}
				}
				for _ in 0..<Self.concurrentStatusLoads {
					guard let request = next.next() else { break }
					start(request)
				}
				for await load in group {
					guard let self, await self.statusArrived(load, generation: generation) else { return }
					if let request = next.next() { start(request) }
				}
			}
		}
	}

	/// Keeps a workspace's status, and its latency; returns false once its load was superseded, so that it starts no more.
	private func statusArrived(_ load: StatusLoad, generation: Int) -> Bool {
		guard generation == statusGeneration else { return false }
		let path = load.request.path
		statusesLoading.remove(path)
		let status: WorkspaceStatus
		switch load.result {
		case .success(let loaded):
			status = loaded
		case .failure(let error):
			showError("workspace_status failed: \(Self.describe(error))")
			status = WorkspaceStatus(repos: [], error: Self.describe(error))
		}
		workspaceStatuses[path] = status
		if let id = workspaces.first(where: { $0.path == path })?.id {
			let phase = LoadingLatencies.Phase(from: load.started, to: load.finished, origin: latencyOrigin)
			loadingLatencies?.workspaceStatuses.append(.init(
				wsId: id, repoCount: load.request.repos.count, startMs: phase.startMs, durationMs: phase.durationMs, error: status.error))
		}
		return true
	}

	/// A core call, whose failure is shown as `<name> failed: <error>` (by the core call's Rust name, as Ember's `invoke` does), then rethrown for the caller's flow.
	/// There is no log-only variant, as Ember's `invokeLogOnly` is for its frequent calls: a call that mustn't banner calls the core directly and handles its failure itself.
	func call<T>(_ name: String, _ body: () throws -> T) throws -> T {
		do {
			return try body()
		} catch {
			throw shown(error, of: name)
		}
	}

	/// Like the synchronous `call`, but off the main actor, since most core calls do file I/O.
	func call<T: Sendable>(_ name: String, _ body: @escaping @Sendable () throws -> T) async throws -> T {
		do {
			return try await Task.detached(operation: body).value
		} catch {
			throw shown(error, of: name)
		}
	}

	func shown(_ error: any Error, of call: String) -> any Error {
		showError("\(call) failed: \(Self.describe(error))")
		return error
	}

	/// An untrusted HTML read uses the same core file/error path as Markdown.
	public func htmlPreviewContent(path: String) throws -> String {
		guard let core else { throw CoreError.Failed(message: "the core isn't running") }
		return try core.readPreview(path: path)
	}

	/// A preview read reports its error in the pane, rather than as a global banner.
	public func previewContent(path: String) throws -> String {
		guard let core else { throw CoreError.Failed(message: "the core isn't running") }
		return try core.readPreview(path: path)
	}

	/// Resolve the guide through the shared core.
	public func userGuideContent(resourceDir: String) throws -> String {
		guard let core else { throw CoreError.Failed(message: "the core isn't running") }
		// The core prefers bundled USER_GUIDE.md; plain dev builds retain its checkout fallback.
		let guide = try core.userGuidePath(resourceDir: resourceDir)
		return try String(contentsOfFile: guide, encoding: .utf8)
	}

	/// Creates a cancellable health run; its blocking work belongs on a detached task.
	public func newHealthRun() throws -> HealthRun {
		guard let core else { throw CoreError.Failed(message: "the core isn't running") }
		return try core.newHealthRun()
	}

	public nonisolated static func describe(_ error: any Error) -> String {
		switch error as? CoreError {
		case .Failed(let message), .StateInUse(_, let message), .StateUnreadable(_, let message): message
		case nil: String(describing: error)
		}
	}
}

/// Why a scope's model entries can't be read: the core's message, naming the file and the entry.
public struct ModelEntriesFailure: Error, Equatable, Sendable {
	public let message: String

	public init(message: String) { self.message = message }
}

private struct StatusRequest: Sendable {
	let path: String
	let repos: [String]
}

private struct StatusLoad: Sendable {
	let request: StatusRequest
	let result: Result<WorkspaceStatus, any Error>
	let started: ContinuousClock.Instant
	let finished: ContinuousClock.Instant
}

/// Events buffered off the main actor until the next fold.
private final class Inbox: Sendable {
	private let events = Mutex<[StateEvent]>([])

	/// Returns whether the inbox was empty, that is, whether a fold needs to be requested.
	func append(_ batch: [StateEvent]) -> Bool {
		events.withLock { events in
			defer { events.append(contentsOf: batch) }
			return events.isEmpty
		}
	}

	var isEmpty: Bool { events.withLock { $0.isEmpty } }

	func drain() -> [StateEvent] {
		events.withLock { events in
			defer { events.removeAll(keepingCapacity: true) }
			return events
		}
	}
}
