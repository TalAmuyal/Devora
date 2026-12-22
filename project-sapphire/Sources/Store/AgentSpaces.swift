import CoreBindings
import Foundation
import Observation

extension ChatSubscription: BatchSubscription {}
extension AgentCreationSubscription: BatchSubscription {}

/// An open agent's status at a glance, as its tab shows it (ADR-012).
public enum AgentStatus: Equatable, Sendable {
	case working
	/// A permission question waits for the user.
	case waiting
	case idle
	case pausing
	case paused
	case failed

	/// What a chat's lifecycle says about its agent; a pending question outranks a running turn.
	init(phase: ChatPhase, turnRunning: Bool, questions: Int) {
		switch phase {
		case .opening: self = .working
		case .running: self = questions > 0 ? .waiting : turnRunning ? .working : .idle
		case .pausing: self = .pausing
		case .paused: self = .paused
		case .failed: self = .failed
		}
	}
}

/// The New Agent dialog's preview: the instructions creation would render, or why it would fail.
public enum AgentPreview: Equatable, Sendable {
	case text(String)
	case failure(String)
}

/// The calls for the Workspace Hub's agents (ADR-012): listing, creating, deleting and opening the selected profile's Agent Spaces.
extension Store {
	/// Lists the selected profile's Agent Spaces into `agentSpaces`.
	@discardableResult
	public func listAgentSpaces() async -> Bool {
		guard let core, let profile = selectedProfilePath else {
			agentSpaces = []
			return selectedProfilePath == nil
		}
		guard let spaces = try? await call("list_agent_spaces", { try core.listAgentSpaces(profilePath: profile) }) else { return false }
		if profile == selectedProfilePath { agentSpaces = spaces }
		return true
	}

	/// The template's fields for the creation form, as `form` would render them.
	public func agentCreationFields(_ form: AgentCreationForm) async -> [AgentField]? {
		guard let core, let profile = selectedProfilePath else { return nil }
		return try? await call("agent_creation_fields", {
			try core.agentCreationFields(profilePath: profile, form: form)
		})
	}

	/// What the New Agent form's model and effort start with, and the efforts it offers.
	public func agentModelDefaults() async -> AgentModelDefaults? {
		guard let core, let profile = selectedProfilePath else { return nil }
		return try? await call("agent_model_defaults", { try core.agentModelDefaults(profilePath: profile) })
	}

	/// The instructions `form` would create, or why creation would fail; a failure is the form's to show, not a banner.
	public func agentCreationPreview(_ form: AgentCreationForm, profilePath: String? = nil) async -> AgentPreview? {
		guard let core, let profile = profilePath ?? selectedProfilePath else { return nil }
		do {
			return .text(try await Task.detached { try core.agentCreationPreview(profilePath: profile, form: form) }.value)
		} catch {
			return .failure(Self.describe(error))
		}
	}

	/// Saves a creation-form value to the global or the profile config, as the Settings Hub would.
	public func saveAgentField(scope: AgentConfigScope, key: String, value: String) async -> Bool {
		guard let core, let profile = selectedProfilePath else { return false }
		return (try? await call("save_agent_field", {
			try core.saveAgentField(profilePath: profile, scope: scope, key: key, value: value)
		})) != nil
	}

	/// Creates an Agent Space in the selected profile: the run it returns has its progress, then its outcome, which `onEnd` gets.
	public func startAgentCreation(
		_ form: AgentCreationForm, onEnd: @escaping @MainActor (AgentCreationOutcome) -> Void
	) -> AgentCreationRun {
		let run = AgentCreationRun { [weak self] id in self?.cancelAgentCreation(id: id) }
		Task {
			await drive(run, form)
			if let outcome = run.outcome { onEnd(outcome) }
		}
		return run
	}

	private func drive(_ run: AgentCreationRun, _ form: AgentCreationForm) async {
		guard let core, let profile = selectedProfilePath,
		      let creation = try? await call("create_agent_space", {
		      	try core.createAgentSpace(profilePath: profile, form: form)
		      })
		else {
			run.end(.failed("the creation didn't start"))
			return
		}
		run.started(id: creation.id)
		let events = creation.events
		do {
			for try await batch in Batches(events) {
				run.progressed(batch)
				if !run.isRunning { break }
			}
		} catch {
			showError("the progress of create_agent_space stopped: \(Self.describe(error))")
		}
		try? events.close()
		run.end(.failed("the progress stopped before the end"))
	}

	private func cancelAgentCreation(id: UInt64) {
		guard let core else { return }
		try? call("cancel_agent_creation") { try core.cancelAgentCreation(id: id) }
	}

	/// The open tabs of the selected profile's agents, by name, each path resolved once per call, so a list reads it once rather than per row.
	/// The core records the profile's canonical path, which may differ from the configured one (/var and /private/var).
	public func openAgentTabs() -> [String: AppTab] {
		guard let profile = selectedProfilePath else { return [:] }
		let canonical = { (path: String) in URL(fileURLWithPath: path).resolvingSymlinksInPath().path }
		let selected = canonical(profile)
		var tabs: [String: AppTab] = [:]
		for tab in app.window.tabs {
			guard case let .agentSpace(name) = tab.session.kind, tabs[name] == nil, tab.session.profilePath.map(canonical) == selected else { continue }
			tabs[name] = tab
		}
		return tabs
	}

	/// Deletes an agent's space, its draft kept first; the core pauses an open agent at once and closes its tab before deleting.
	public func deleteAgentSpace(_ name: String) async -> Bool {
		guard let core, let profile = selectedProfilePath else { return false }
		do {
			if let tab = openAgentTabs()[name] {
				guard agentModels[tab.id]?.value?.flushDraft() != false else { return false }
			}
			try await core.deleteAgentSpace(profilePath: profile, name: name)
		} catch {
			_ = shown(error, of: "delete_agent_space")
			return false
		}
		await listAgentSpaces()
		return true
	}

	/// Queues a notification for the selected profile's agent `name` (the core's `notify_agent`); false, with the error
	/// shown, when the core refuses it. What sends notifications lives in the core, so in the app only the test bridge
	/// calls this, standing in for a source.
	public func notifyAgent(_ name: String, subject: String, line: String, pointer: String?) async -> Bool {
		guard let core, let profile = selectedProfilePath else { return false }
		do {
			try await core.notifyAgent(profilePath: profile, name: name, subject: subject, line: line, pointer: pointer)
			return true
		} catch {
			_ = shown(error, of: "notify_agent")
			return false
		}
	}

	/// Opens an agent in its tab, or activates the tab it already has; the launch comes from the user's login shell.
	public func openAgentSpace(_ name: String) async {
		guard let core, let profile = selectedProfilePath, let launch = await agentLaunch(core) else { return }
		do {
			_ = try await core.openAgentSpace(profilePath: profile, name: name, launch: launch)
		} catch {
			_ = shown(error, of: "open_agent_space")
		}
	}

	/// Resumes the agents of the tabs a launch restored; each failure shows on its own tab.
	public func restoreAgentSpaces() async {
		guard let core, hasAgentTabs(core), let launch = await agentLaunch(core)
		else { return }
		do {
			try await core.restoreAgentSpaces(launch: launch)
		} catch {
			_ = shown(error, of: "restore_agent_spaces")
		}
	}

	/// The toolbar's hint while Devora is held: "Pausing… (n of m)" until every agent has stopped, then "Paused"; nil while it isn't held.
	public var pauseIndicator: String? {
		guard app.globalPaused else { return nil }
		let running = UInt32(runningAgents.running.count)
		guard running > 0 else { return "Paused" }
		let total = max(runningAgents.total, running)
		return "Pausing… (\(total - running) of \(total))"
	}

	/// Whether a quit has to wait for agents to stop cleanly: one is running a turn or waiting for an answer, or a global hold is still stopping someone.
	public var quitMustWait: Bool {
		runningAgents.running.contains { $0.activity == .turn || $0.activity == .question }
			|| (app.globalPaused && !runningAgents.running.isEmpty)
	}

	/// Cancels the task creations, add-repos and clones in flight and waits for them to undo their work, then stops the repo updates, the artifact watch and every agent, interrupting live turns, and returns what went wrong; it calls the core directly, so it can run while the main actor is busy, as it is during a quit.
	public func agentShutdown() -> (@Sendable () async -> [String])? {
		guard let core else { return nil }
		return {
			var problems: [String] = []
			do { try core.shutdownWorkspaceOperations() } catch { problems.append(Store.describe(error)) }
			do { try core.shutdownRepoUpdates() } catch { problems.append(Store.describe(error)) }
			do { try core.shutdownArtifactWatch() } catch { problems.append(Store.describe(error)) }
			do { try await core.shutdownAgents() } catch { problems.append(Store.describe(error)) }
			return problems
		}
	}

	/// The restored tabs fold on a later frame, so the launch reads them from the core.
	private func hasAgentTabs(_ core: DevoraCore) -> Bool {
		guard let snapshot = try? core.snapshot() else { return false }
		return snapshot.window.tabs.contains { if case .agentSpace = $0.session.kind { true } else { false } }
	}

	private func agentLaunch(_ core: DevoraCore) async -> AgentLaunch? {
		do {
			return try await core.resolveAgentLaunch(resourcesDir: Bundle.main.resourcePath)
		} catch {
			_ = shown(error, of: "resolve_agent_launch")
			return nil
		}
	}

	private func receivedRunningAgents(_ agents: RunningAgents) {
		guard runningAgents != agents else { return }
		runningAgents = agents
		runningAgentsChanged?()
	}

	/// Folds the chats' lifecycle into `agentStatuses` off the main actor, hopping to it only when a status changes, since the chats also carry every streamed token.
	func pullAgentStatuses<Chats: BatchSubscription>(from subscription: Chats) -> Task<Void, Never> where Chats.Item == ChatEvent {
		let log = log
		return Task.detached { [weak self] in
			var chats: [UInt64: (phase: ChatPhase, turn: Bool, agentTurn: Bool, questions: Set<String>, pause: AgentPause)] = [:]
			var published: [UInt64: AgentStatus] = [:]
			var running: RunningAgents?
			var runningNames: [String] = []
			do {
				for try await batch in Batches(subscription) {
					for event in batch {
						switch event {
						case .snapshot(let all, let agents, let inboxes):
							await MainActor.run { [weak self] in inboxes.forEach { self?.receivedInbox($0) } }
							chats = Dictionary(uniqueKeysWithValues: all.map {
								($0.tab, ($0.phase, $0.turnRunning, $0.agentTurn, Set($0.questions.map(\.requestId)), $0.pause))
							})
							running = agents
						case .running(let agents):
							running = agents
						case .inbox(let inbox):
							await MainActor.run { [weak self] in self?.receivedInbox(inbox) }
						case .started(let chat):
							chats[chat.tab] = (chat.phase, chat.turnRunning, chat.agentTurn, [], chat.pause)
						case .closed(let tab):
							chats[tab] = nil
						case .updated(let tab, _, let update):
							guard var chat = chats[tab] else { continue }
							switch update {
							case .turn(let running, let byAgent):
								foldTurn(running: &chat.turn, agentTurn: &chat.agentTurn, started: running, byAgent: byAgent)
							case .pause(let pause): chat.pause = pause
							case .generation: chat.questions = []
							case .phase(let phase):
								chat.phase = phase
								if phase != .running { chat.questions = []; chat.turn = false; chat.agentTurn = false }
							case .ready:
								chat.phase = .running
								chat.turn = false; chat.agentTurn = false
								chat.questions = []
							case .permissionRequested(let question): chat.questions.insert(question.requestId)
							case .permissionRemoved(let id): chat.questions.remove(id)
							case .failure:
								chat.phase = .failed
								chat.turn = false; chat.agentTurn = false
								chat.questions = []
							case .restore, .transcript, .usage, .context, .plan, .model, .effort, .claudeCommand, .instructions, .step: continue
							}
							chats[tab] = chat
						}
					}
					if let agents = running {
						running = nil
						// Logged as the core logs what it publishes, so a quit left waiting shows which side the change didn't reach.
						let names = agents.running.map(\.name)
						if names != runningNames {
							runningNames = names
							try? log.write(level: .info, message: "Running agents received: \(names.isEmpty ? "none" : names.joined(separator: ", "))")
						}
						await MainActor.run { [weak self] in self?.receivedRunningAgents(agents) }
					}
					let statuses = chats.mapValues { pauseView(pause: $0.pause, phase: $0.phase).pauseRequested ? .pausing : AgentStatus(phase: $0.phase, turnRunning: $0.turn, questions: $0.questions.count) }
					guard statuses != published else { continue }
					// Logged as each tab's status changes, so a tab's emoji seen flickering can be told from its status flickering.
					for (tab, status) in statuses.sorted(by: { $0.key < $1.key }) where published[tab] != status {
						try? log.write(level: .info, message: "Agent status of tab \(tab): \(status)")
					}
					published = statuses
					await MainActor.run { [weak self] in self?.agentStatuses = statuses }
				}
			} catch {
				await MainActor.run { [weak self] in
					self?.showError("the agents' events stopped: \(Self.describe(error))")
				}
			}
		}
	}
}
