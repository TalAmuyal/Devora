import CoreBindings
import Foundation
import Observation

/// A tab's chat projection. Older pages are explicitly loaded by the reader.
/// The core owns durable drafts/anchors and validates generation-scoped controls.
@MainActor
@Observable
public final class AgentChat {
	public let tab: UInt64
	public let profile: String
	/// The models Claude Code offers this agent's profile: the model widget's width fits their names, and the transcript's
	/// model-change rows are named by them. Nil until they arrive, or when Claude Code can't be asked.
	public private(set) var modelSuggestions: ModelSuggestions?
	/// Whether the latest ask for `modelSuggestions` ended without them (no CLI, not logged in, a timeout); asking again
	/// clears it.
	public private(set) var modelSuggestionsFailed = false
	public let name: String
	public private(set) var chat: Chat?
	public private(set) var items: [TranscriptItem] = []
	public var draft: String { didSet { if !acceptingDraft { saveDraftLater() } } }
	public private(set) var anchor: ChatScrollAnchor?
	/// Whether the chat shows its system messages (tool calls, thinking, the session's notes), which it hides by default;
	/// kept with the agent's draft and position, so it holds across a relaunch and for a paused agent.
	public private(set) var showsSystem = false
	public private(set) var hasOlder = true
	public private(set) var loadingOlder = false
	public private(set) var sending = false
	public private(set) var enterSends = false
	/// The editor its composer shows, as the agent's owning profile resolves `agent.prompt-editor`.
	public private(set) var promptEditor = PromptEditorChoice.plain
	public private(set) var error: String?
	/// The store the chat belongs to, for what is set on the agent beside its chat (its GitHub identity).
	@ObservationIgnored public private(set) weak var store: Store?
	@ObservationIgnored private let core: DevoraCore
	@ObservationIgnored private var events: Task<Void, Never>?
	@ObservationIgnored private var draftSave: Task<Void, Never>?
	@ObservationIgnored private var initializing = true
	@ObservationIgnored private var acceptingDraft = false
	/// The texts this chat's own sends cleared, counted, whose echoes from the app state (`draftCleared`) are still to
	/// come: two sends of the same text into the agent's own turn give two echoes. The core echoes a clear only when the
	/// stored draft still held that text, so a count can outlive an echo that never comes; that is safe, since the only
	/// clear from elsewhere is a send that finished after its tab closed, and a reopened tab's chat remembers nothing.
	@ObservationIgnored private var ownClears: [String: Int] = [:]
	/// How many items the chat keeps while the reader follows the bottom: its 200-item tail, grown by the older pages the
	/// transcript asked for there to fill its view (with system messages hidden a page can show little), so that trimming
	/// doesn't take them back. The history bounds it.
	@ObservationIgnored private var tail = 200

	init(store: Store, core: DevoraCore, tab: AppTab, name: String) throws {
		self.store = store
		self.core = core
		self.tab = tab.id
		self.name = name
		let profile = tab.session.profilePath ?? ""
		self.profile = profile
		let saved = try core.snapshot().agentViews.first { $0.profilePath == profile && $0.name == name }
		draft = saved?.draft ?? ""
		anchor = saved?.anchor
		showsSystem = saved?.showSystem ?? false
		let subscription = try core.subscribeAgentChats()
		events = Task { [weak self] in
			do {
				for try await batch in Batches(subscription) {
					guard let self else { break }
					var changed = false
					for event in batch { if self.apply(event) { changed = true } }
					guard changed else { continue }
					if self.anchor == nil && self.items.count > self.tail {
						self.items.removeFirst(self.items.count - self.tail)
						self.hasOlder = true
					}
				}
			} catch { self?.fail(error) }
		}
		Task { [weak self] in await self?.refreshSettings() }
	}

	isolated deinit {
		events?.cancel()
		draftSave?.cancel()
	}

	public func refreshSettings() async {
		guard let settings = await store?.configSettings(profilePath: profile) else { return }
		if case .bool(let value)? = settings.resolved["agent.enter-sends"] { enterSends = value }
		promptEditor = PromptEditorChoice(settings)
	}

	public var globallyPaused: Bool { store?.app.globalPaused == true }

	/// What the pause widget reads: why the agent is paused, as of its phase (the core's `pause_view`).
	public var pauseState: PauseView? { chat.map { pauseView(pause: $0.pause, phase: $0.phase) } }

	public var canSend: Bool {
		!globallyPaused &&
		chat?.phase == .running && pauseState?.pauseRequested == false && (chat?.turnRunning == false || chat?.agentTurn == true)
			&& !sending
			&& !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
	}

	@discardableResult
	func apply(_ event: ChatEvent) -> Bool {
		switch event {
		case .snapshot(let chats, _, _):
			guard let value = chats.first(where: { $0.tab == tab }) else { return false }
			restore(value)
		case .started(let value) where value.tab == tab: restore(value)
		case .updated(let id, let generation, let update) where id == tab:
			guard var value = chat, value.generation == generation else { return false }
			switch update {
			case .pause(let pause): value.pause = pause
			case .generation(let next):
				value.generation = next
				value.questions = []
			case .turn(let running, let byAgent):
				foldTurn(running: &value.turnRunning, agentTurn: &value.agentTurn, started: running, byAgent: byAgent)
			case .phase(let phase):
				value.phase = phase
				if phase != .running {
					value.questions = []
					value.turnRunning = false
					value.agentTurn = false
				}
			case .ready(let session):
				value.phase = .running
				value.sessionId = session
				value.error = nil
				value.turnRunning = false
				value.agentTurn = false
				value.questions = []
			case .failure(let message):
				value.phase = .failed
				value.error = message
				value.questions = []
				value.turnRunning = false
				value.agentTurn = false
			case .restore(let restored): items = restored
			case .transcript(let change): apply(change)
			case .permissionRequested(let question):
				value.questions.removeAll { $0.requestId == question.requestId }
				value.questions.append(question)
			case .permissionRemoved(let id): value.questions.removeAll { $0.requestId == id }
			case .usage(let json): value.usageJson = json
			case .context(let context): value.context = context
			case .plan(let plan): value.plan = plan
			case .model(let model): value.model = model
			case .effort(let effort): value.effort = effort
			case .claudeCommand(let command): value.command = command
			case .instructions(let instructions): value.instructions = instructions
			case .step(let step): value.step = step
			}
			chat = value
		default: return false
		}
		return true
	}

	private func restore(_ value: Chat) {
		chat = value
		items = value.items
		hasOlder = true
	}

	func apply(_ change: TranscriptChange) {
		switch change {
		case .upsert(let item):
			if let index = items.firstIndex(where: { $0.sequence == item.sequence }) {
				items[index] = item
			} else {
				items.append(item)
				items.sort { $0.sequence < $1.sequence }
			}
		case .appendText(let sequence, let text):
			guard let index = items.firstIndex(where: { $0.sequence == sequence }) else { return }
			switch items[index].content {
			case .assistant(let old, let model): items[index].content = .assistant(text: old + text, model: model)
			default: break
			}
		case .appendThinking(let sequence, let text):
			guard let index = items.firstIndex(where: { $0.sequence == sequence }),
				case .thinking(let old, let signature) = items[index].content
			else { return }
			items[index].content = .thinking(text: old + text, signature: signature)
		case .appendSignature(let sequence, let signature):
			guard let index = items.firstIndex(where: { $0.sequence == sequence }),
				case .thinking(let text, let old) = items[index].content
			else { return }
			items[index].content = .thinking(text: text, signature: old + signature)
		case .appendToolInput(let sequence, let json):
			guard let index = items.firstIndex(where: { $0.sequence == sequence }),
				case .tool(let id, let name, let input, let verdict, let result) = items[index].content
			else { return }
			items[index].content = .tool(
				toolUseId: id, name: name, inputJson: (input == "{}" ? "" : input) + json,
				verdict: verdict, result: result)
		}
	}

	/// Load enough older pages to find the saved top row before first rendering.
	public func prepareHistory() async {
		guard initializing else { return }
		if let anchor {
			while let first = items.first, first.sequence > anchor.sequence && hasOlder {
				await older()
				if error != nil { break }
			}
		}
		initializing = false
	}

	public func older() async {
		guard !loadingOlder, hasOlder, let first = items.first else { return }
		loadingOlder = true
		defer {
			loadingOlder = false
		}
		do {
			let page = try await core.agentHistoryBefore(
				profilePath: profile, name: name, before: first.sequence, limit: 200)
			let existing = Set(items.map(\.sequence))
			items.insert(contentsOf: page.filter { !existing.contains($0.sequence) }, at: 0)
			hasOlder = page.count == 200
			if anchor == nil { tail = max(tail, items.count) }
		} catch { fail(error) }
	}

	public func setShowsSystem(_ show: Bool) {
		do {
			_ = try core.dispatch(command: .setAgentShowSystem(profilePath: profile, name: name, show: show))
			showsSystem = show
		} catch { fail(error) }
	}

	public func saveScroll(_ value: ChatScrollAnchor?) {
		anchor = value
		do {
			_ = try core.dispatch(command: .setAgentScroll(profilePath: profile, name: name, anchor: value))
		} catch { fail(error) }
	}

	private func saveDraftLater() {
		draftSave?.cancel()
		draftSave = Task { [weak self] in
			do { try await Task.sleep(for: .milliseconds(250)) } catch { return }
			self?.flushDraft()
		}
	}

	@discardableResult
	public func flushDraft() -> Bool {
		draftSave?.cancel()
		do {
			_ = try core.dispatch(command: .setAgentDraft(profilePath: profile, name: name, text: draft))
			return true
		} catch {
			fail(error)
			return false
		}
	}

	/// A send of `text` succeeded: the draft it came from is cleared, and the app state's word of that clear, which folds
	/// on a later frame, is this send's echo.
	func accepted(sent text: String) {
		ownClears[text, default: 0] += 1
		acceptedDraft(text)
	}

	/// The app state cleared a sent draft of `text`: the echo of this chat's own send, when it is one, which leaves alone
	/// what the user typed since (the same text again, say); else a send from elsewhere, whose text the draft loses.
	func draftCleared(_ text: String) {
		if let count = ownClears[text] {
			ownClears[text] = count > 1 ? count - 1 : nil
			return
		}
		acceptedDraft(text)
	}

	private func acceptedDraft(_ text: String) {
		guard draft == text else { return }
		draftSave?.cancel()
		acceptingDraft = true
		draft = ""
		acceptingDraft = false
	}

	public func send() async {
		guard canSend, let generation = chat?.generation, flushDraft() else { return }
		let text = draft
		sending = true
		defer { sending = false }
		do {
			try await core.sendAgentTurn(tab: tab, generation: generation, text: text)
			accepted(sent: text)
		} catch { fail(error) }
	}

	public func stop() async {
		guard let generation = chat?.generation else { return }
		do { try await core.interruptAgent(tab: tab, generation: generation) } catch { fail(error) }
	}

	public func pause() {
		guard let generation = chat?.generation else { return }
		do { try core.pauseAgentAfterTurn(tab: tab, generation: generation) } catch { fail(error) }
	}

	/// Asks once for the models the profile is offered (`modelSuggestions`); the core caches the list.
	public func loadModelSuggestions() async {
		guard modelSuggestions == nil else { return }
		modelSuggestionsFailed = false
		modelSuggestions = await store?.modelSuggestions(profilePath: profile)
		modelSuggestionsFailed = modelSuggestions == nil
	}

	/// Sets the agent's effort (nil is Claude Code's default) to a level its model takes: stored with the agent at once,
	/// and taken by its CLI between turns, or at its next launch when paused (the core's `set_agent_effort`).
	public func setEffort(_ effort: String?) async {
		guard let generation = chat?.generation else { return }
		do { try await core.setAgentEffort(tab: tab, generation: generation, effort: effort) } catch { fail(error) }
	}

	/// Sets the agent's model to one Claude Code offers it: stored with the agent at once, and taken by its CLI between
	/// turns, or at its next launch when paused (the core's `set_agent_model`).
	public func setModel(_ model: String) async {
		guard let generation = chat?.generation else { return }
		do { try await core.setAgentModel(tab: tab, generation: generation, model: model) } catch { fail(error) }
	}

	/// Sets the Claude Code command the agent runs from its next launch on (the core's `set_agent_command`). Answers
	/// whether it was applied, why the core refused it (not found, not Claude Code), or, when the command doesn't offer
	/// the agent's model, the models it does, to switch with (`switchCommand`), for the card that asked to show: a
	/// refusal there is no error of the chat's.
	public func setCommand(_ command: String) async -> AgentCommandOutcome {
		guard let generation = chat?.generation else { return .refused("This agent isn't open.") }
		do {
			switch try await core.setAgentCommand(tab: tab, generation: generation, command: command) {
			case .applied:
				return .applied
			case .modelNotOffered(let model, let effort, let offered, let keepsEffort):
				return .modelNotOffered(AgentCommandSwitch(
					command: command, model: model, effort: effort, offered: ModelSuggestions(offered),
					keepsEffort: Set(keepsEffort)))
			}
		} catch { return .refused(Store.describe(error)) }
	}

	/// Switches the agent to `command` with `model`, one the command offers (the core's `switch_agent_command`): a
	/// running agent ends its turn and launches again with both. Returns why the core refused it, for the card.
	public func switchCommand(_ command: String, model: String) async -> String? {
		guard let generation = chat?.generation else { return "This agent isn't open." }
		do {
			try await core.switchAgentCommand(tab: tab, generation: generation, command: command, model: model)
			return nil
		} catch { return Store.describe(error) }
	}

	/// Restarts the agent, once its running turn has ended, so that it runs the command it's set to.
	public func restart() async {
		guard let generation = chat?.generation else { return }
		do { try await core.restartAgent(tab: tab, generation: generation) } catch { fail(error) }
	}

	/// After a launch that couldn't resume the conversation through a changed command: back to the command that last
	/// ran, and launch.
	public func revertCommand() async {
		do {
			try await core.usePreviousAgentCommand(tab: tab)
			error = nil
		} catch { fail(error) }
	}

	/// After a launch that couldn't resume the conversation through a changed command: give the conversation up, and
	/// launch anew through that command.
	public func clearConversation() async {
		do {
			try await core.clearAgentConversation(tab: tab)
			error = nil
		} catch { fail(error) }
	}

	/// This agent's own compaction threshold, or nil to follow its profile's.
	public func setCompactThreshold(_ percent: UInt8?) async {
		guard let generation = chat?.generation else { return }
		do { try await core.setAgentCompactThreshold(tab: tab, generation: generation, percent: percent) } catch { fail(error) }
	}

	/// Compacts as reaching the threshold would: now, or when the running turn ends.
	public func compactNow() async {
		guard let generation = chat?.generation else { return }
		do { try await core.compactAgentNow(tab: tab, generation: generation) } catch { fail(error) }
	}

	/// Asks the agent to refresh its session at a good stopping point; it gets that once it's idle.
	public func askSessionRefresh() async {
		guard let generation = chat?.generation else { return }
		do { try await core.askAgentSessionRefresh(tab: tab, generation: generation) } catch { fail(error) }
	}

	/// During a global hold, whether this agent stays paused when Devora resumes; unticking it on an agent paused before the hold makes it resume with the others.
	public func setKeepPaused(_ keepPaused: Bool) async {
		guard let generation = chat?.generation else { return }
		do { try await core.setAgentKeepPaused(tab: tab, generation: generation, keepPaused: keepPaused) } catch { fail(error) }
	}

	public func retry() async {
		do {
			let launch = try await core.resolveAgentLaunch(resourcesDir: Bundle.main.resourcePath)
			_ = try await core.openAgentSpace(profilePath: profile, name: name, launch: launch)
			error = nil
		} catch { fail(error) }
	}

	public func answer(_ id: String, action: String, generation: UInt64) async {
		guard let chat, chat.generation == generation,
			let question = chat.questions.first(where: { $0.requestId == id })
		else { return }
		let answer: PermissionAnswer
		switch action {
		case "allow": answer = .allow
		case "deny": answer = .deny(message: "Denied by the user")
		case "always" where question.canAlwaysAllow: answer = .allowWithSuggestedRule
		default: return
		}
		do {
			try await core.answerAgentPermission(
				tab: tab, generation: chat.generation, requestId: id, answer: answer)
		} catch { fail(error) }
	}

	private func fail(_ error: any Error) {
		self.error = Store.describe(error)
		store?.showError("agent chat failed: \(Store.describe(error))")
	}
}

/// Store observes models without owning their view lifetime.
@MainActor
final class WeakAgentChat {
	weak var value: AgentChat?
	init(_ value: AgentChat) { self.value = value }
}

extension Store {
	public func flushAgentDrafts() -> Bool {
		var saved = true
		for model in agentModels.values { if model.value?.flushDraft() == false { saved = false } }
		return saved
	}

	public func forgetAgentChat(tab: UInt64) { agentModels[tab] = nil }

	public func agentChat(tab id: UInt64) -> AgentChat? {
		if let model = agentModels[id]?.value { return model }
		guard let core, let tab = app.window.tabs.first(where: { $0.id == id }),
			case .agentSpace(let name) = tab.session.kind
		else { return nil }
		do {
			let model = try AgentChat(store: self, core: core, tab: tab, name: name)
			agentModels[id] = WeakAgentChat(model)
			return model
		} catch {
			_ = shown(error, of: "agent_chat")
			return nil
		}
	}
}

/// What a change of an agent's Claude Code command did (`AgentChat.setCommand`).
public enum AgentCommandOutcome: Equatable, Sendable {
	case applied
	/// Why it was refused: not found, not Claude Code, or the agent can't take a change now.
	case refused(String)
	/// The command doesn't offer the agent's model: what it offers instead, to switch to with it.
	case modelNotOffered(AgentCommandSwitch)
}

/// A command that doesn't offer the agent's `model`, with the models it does (`offered`), and which of them take the
/// agent's `effort` (`keepsEffort`, by value): a switch to any other leaves the effort to Claude Code's default.
public struct AgentCommandSwitch: Equatable, Sendable {
	public let command: String
	public let model: String
	public let effort: String?
	public let offered: ModelSuggestions
	public let keepsEffort: Set<String>

	public init(command: String, model: String, effort: String?, offered: ModelSuggestions, keepsEffort: Set<String>) {
		self.command = command
		self.model = model
		self.effort = effort
		self.offered = offered
		self.keepsEffort = keepsEffort
	}

	/// Whether switching to `value` drops the agent's effort, which that model doesn't take.
	public func dropsEffort(_ value: String) -> Bool { effort != nil && !keepsEffort.contains(value) }
}
