import AppKit
import CoreBindings
import Layers
import Observation
import Store
import SwiftUI
import TranscriptKit

@MainActor
@Observable
final class AgentPanelModel {
	let chat: AgentChat
	/// Whether the history is ready to show: the older pages down to the saved top row are loaded (`prepareHistory`).
	private(set) var prepared = false
	@ObservationIgnored private var preparing: Following?
	@ObservationIgnored private var startedPreparing = false
	@ObservationIgnored let composer = ComposerFocus()
	@ObservationIgnored weak var transcript: TranscriptScrollView?
	/// Whether the chat is what the user sees: its tab is the active one, with no page over it or over the window. The
	/// transcript counts a permission card's click delay from then.
	@ObservationIgnored var isOnScreen: () -> Bool = { true }

	/// Who the agent acts as on GitHub, as last read; nil also before it's read.
	private(set) var githubIdentity: AgentGitHubIdentity?
	/// The GitHub identity sheet, while it's open.
	var identitySheet: GitHubIdentitySheetModel?
	/// The sheet switching the agent to a command with a model it offers, while it's open.
	var commandSwitch: AgentCommandSwitchModel?
	/// The agent's subscriptions and queue, for the inbox widget and its popover.
	let inbox: AgentInboxModel?
	/// The agent's instructions sheet, while it's open.
	var instructionsSheet: AgentInstructionsSheetModel?

	init(chat: AgentChat) {
		self.chat = chat
		inbox = chat.store.map { AgentInboxModel(store: $0, profile: chat.profile, name: chat.name) }
		// Once the chat is past opening, already or later: followed here, since the panel waits on `prepared` to show
		// anything, and a missed phase change would leave it empty.
		preparing = Following({ [chat] in chat.chat.map { $0.phase != .opening } ?? false }) { [weak self] ready in
			guard ready, let self, !startedPreparing else { return }
			startedPreparing = true
			Task {
				await chat.prepareHistory()
				self.prepared = true
			}
		}
		if startedPreparing { preparing?.cancel() }
	}

	/// Opens the sheet that edits the agent's role, intro and prompt sections.
	func editInstructions() {
		guard let store = chat.store else { return }
		let sheet = AgentInstructionsSheetModel(store: store, profilePath: chat.profile, name: chat.name)
		sheet.close = { [weak self] in self?.instructionsSheet = nil }
		instructionsSheet = sheet
	}

	func loadGitHubIdentity() async {
		githubIdentity = await chat.store?.agentGitHubIdentity(profile: chat.profile, name: chat.name)
	}

	/// Opens the GitHub identity sheet for this agent, whatever it is doing. A secret pasted in it goes to an item of its
	/// own, so the agent's identity in force stays until Save; whatever was pasted and not saved goes when the sheet does
	/// (`identitySheetDismissed`).
	func editGitHubIdentity() {
		guard let store = chat.store else { return }
		let (profile, name) = (chat.profile, chat.name)
		let pasted = PastedGitHubSecrets(store: store)
		let sheet = GitHubIdentitySheetModel(
			agent: name, running: chat.chat?.phase == .running, current: githubIdentity, store: store, pasted: pasted
		) { [weak self] identity in
			if let refused = await store.setAgentGitHubIdentity(profile: profile, name: name, identity) { return refused }
			pasted.keep(identity)
			self?.githubIdentity = identity
			return nil
		}
		sheet.close = { [weak self] in
			pasted.release()
			self?.identitySheet = nil
		}
		identitySheet = sheet
	}

	/// Opens the sheet that switches the agent to a command that doesn't offer its model, with one the command does.
	func offerCommandSwitch(_ offer: AgentCommandSwitch) {
		let chat = chat
		let sheet = AgentCommandSwitchModel(
			offer: offer, running: { chat.chat?.phase == .running },
			switchWith: { await chat.switchCommand($0, model: $1) },
			report: { chat.store?.showError($0) })
		sheet.dismiss = { [weak self] in self?.commandSwitch = nil }
		commandSwitch = sheet
	}

	/// The sheet is gone, however it went: closed by its buttons, or with its panel torn down.
	func identitySheetDismissed(_ sheet: GitHubIdentitySheetModel) {
		sheet.pasted.release()
	}

	var pausePresentation: AgentPausePresentation {
		AgentPausePresentation(
			phase: chat.chat?.phase, pauseRequested: chat.pauseState?.pauseRequested == true,
			globallyPaused: chat.globallyPaused, globallyHeld: chat.pauseState?.globallyHeld == true,
			keepPausedSelected: chat.pauseState?.keepPaused == true)
	}

	var modelPresentation: AgentModelPresentation {
		AgentModelPresentation(model: chat.chat?.model, paused: chat.chat?.phase == .paused)
	}

	var effortPresentation: AgentEffortPresentation {
		AgentEffortPresentation(
			effort: chat.chat?.effort, phase: chat.chat?.phase, turnRunning: chat.chat?.turnRunning == true,
			globallyPaused: chat.globallyPaused)
	}

	var modelPicker: AgentModelPickerPresentation {
		AgentModelPickerPresentation(
			model: chat.chat?.model, phase: chat.chat?.phase, globallyPaused: chat.globallyPaused,
			turnRunning: chat.chat?.turnRunning == true, suggestions: chat.modelSuggestions,
			lookupFailed: chat.modelSuggestionsFailed)
	}

	var contextPresentation: AgentContextPresentation {
		AgentContextPresentation(
			context: chat.chat?.context, phase: chat.chat?.phase, pauseRequested: chat.pauseState?.pauseRequested == true,
			globallyPaused: chat.globallyPaused, turnRunning: chat.chat?.turnRunning == true,
			instructionsPending: chat.chat?.instructions.pending == true)
	}

	/// Focuses the editor, refreshing the settings first, so a change to `agent.enter-sends` (resolved against the
	/// agent's owning profile) applies when the editor regains focus.
	func focus() {
		Task { await chat.refreshSettings() }
		composer.focus()
	}

	func handle(_ key: Layers.KeyPress) -> Bool {
		if composer.handle(key) { return true }
		guard key.modifiers == .command || key.modifiers == [.command, .shift] else { return false }
		guard let current = chat.chat, let question = current.questions.first else { return false }
		let action: String
		switch key.keyCode {
		case 0x10: action = key.modifiers.contains(.shift) ? "always" : "allow"  // Y
		case 0x2D where key.modifiers == .command: action = "deny"  // N
		default: return false
		}
		Task { await chat.answer(question.requestId, action: action, generation: current.generation) }
		return true
	}
}

struct AgentChatPanel: View {
	static let layerName = "agent-chat"
	@Bindable var model: AgentPanelModel

	var body: some View {
		VStack(spacing: 0) {
			if model.prepared {
				TranscriptView(
					items: model.chat.items.map { TranscriptKit.TranscriptItem($0, name: { model.chat.modelSuggestions?.name(of: $0) }) },
					questions: (model.chat.chat?.questions ?? []).map(TranscriptKit.PermissionQuestion.init),
					generation: model.chat.chat?.generation ?? 0, hasOlder: model.chat.hasOlder,
					anchor: model.chat.anchor.map(TranscriptKit.ChatScrollAnchor.init),
					showsSystem: model.chat.showsSystem,
					onScroll: { model.chat.saveScroll($0.map(CoreBindings.ChatScrollAnchor.init)) },
					onNeedsOlder: { Task { await model.chat.older() } },
					onAnswer: { id, action, generation in Task { await model.chat.answer(id, action: action, generation: generation) } },
					onView: { model.transcript = $0 }, isOnScreen: model.isOnScreen())
				if let step = model.chat.chat?.step { AgentTurnStatus(step: step) }
			} else {
				ProgressView("Opening agent…").frame(maxWidth: .infinity, maxHeight: .infinity)
			}
			// What failed, with its Retry: the one place a failed launch is shown, so it gets no error banner. Above the
			// prompt, where a banner for something else doesn't cover it.
			if let error = model.chat.chat?.error ?? model.chat.error {
				AgentFailureLine(
					error: error,
					previousCommand: model.chat.chat?.phase == .failed ? model.chat.chat?.command?.resumeFailedFrom : nil,
					retryDisabled: model.chat.globallyPaused,
					onRetry: { Task { await model.chat.retry() } },
					onRevert: { Task { await model.chat.revertCommand() } },
					onClear: { Task { await model.chat.clearConversation() } })
			} else if let command = model.chat.chat?.command, command.runs != nil, model.chat.chat?.phase == .running {
				AgentCommandRestartLine(command: command.setTo) { Task { await model.chat.restart() } }
			} else if let instructions = model.chat.chat?.instructions, instructions.pending || instructions.failure != nil || !instructions.missing.isEmpty {
				AgentInstructionsLine(
					instructions: instructions, canAsk: model.contextPresentation.unavailableReason == nil
				) { Task { await model.chat.askSessionRefresh() } }
			}
			MessageComposer(
				text: ComposerText(get: { model.chat.draft }, set: { model.chat.draft = $0 }),
				draftKey: { "agent:\(model.chat.profile)/\(model.chat.name)" },
				completion: { model.chat.store.map { ComposerCompletion(profilePath: model.chat.profile, agent: model.chat.name, store: $0) } },
				settings: { model.chat.composerSettings }, onSend: { Task { await model.chat.send() } },
				identifier: "agent-prompt", focus: model.composer, editorHeight: .init(min: 85, ideal: 110, max: 180)
			)
			.padding(8)
			AgentWidgetBar(
				command: AgentCommandPresentation(model.chat.chat?.command),
				onCommand: AgentCommandActions(set: { await model.chat.setCommand($0) }, offerSwitch: model.offerCommandSwitch),
				context: model.chat.chat?.context,
				plan: model.chat.chat?.plan,
				model: model.modelPresentation,
				modelNames: model.chat.modelSuggestions?.rows(for: .agentModel).map(\.name) ?? [],
				modelPicker: model.modelPicker,
				onModelOpen: { Task { await model.chat.loadModelSuggestions() } },
				onModel: { picked in Task { await model.chat.setModel(picked) } },
				effort: model.effortPresentation,
				onEffort: { picked in Task { await model.chat.setEffort(picked) } },
				enterSends: model.chat.composerSettings.enterSends,
				showsSystem: model.chat.showsSystem, onShowsSystem: { model.chat.setShowsSystem($0) },
				pause: model.pausePresentation,
				compaction: model.contextPresentation,
				turnRunning: model.chat.chat?.turnRunning == true,
				agentTurn: model.chat.chat?.agentTurn == true,
				canSend: model.chat.canSend, onSend: { Task { await model.chat.send() } },
				onStop: { Task { await model.chat.stop() } },
				onPause: { model.chat.pause() }, onResume: { Task { await model.chat.retry() } },
				onKeepPaused: { keep in Task { await model.chat.setKeepPaused(keep) } },
				onThreshold: { percent in Task { await model.chat.setCompactThreshold(percent) } },
				onCompactNow: { Task { await model.chat.compactNow() } },
				onAskRefresh: { Task { await model.chat.askSessionRefresh() } },
				githubIdentity: GitHubIdentitySummary.text(model.githubIdentity),
				onGitHubIdentity: { model.editGitHubIdentity() },
				onInstructions: { model.editInstructions() },
				inbox: model.inbox,
				paused: model.chat.chat?.phase == .paused
			)
			.padding(.horizontal, 12).padding(.bottom, 10)
			.task { await model.chat.loadModelSuggestions() }
			.task { await model.loadGitHubIdentity() }
			// Its first read also publishes what it comes to, which the widget shows.
			.task { await model.inbox?.load() }
		}
		.background(.windowBackground)
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier(Self.layerName)
		.sheet(item: $model.identitySheet) { sheet in
			GitHubIdentitySheet(model: sheet)
				.onDisappear { model.identitySheetDismissed(sheet) }
		}
		.sheet(item: $model.commandSwitch) { AgentCommandSwitchSheet(model: $0) }
		.sheet(item: $model.instructionsSheet) { AgentInstructionsSheet(model: $0) }
	}
}

/// The row below the prompt, with content-sized widgets and the current turn action on the right.
struct AgentWidgetBar: View {
	let command: AgentCommandPresentation?
	let onCommand: AgentCommandActions
	let context: ChatContext?
	let plan: ChatPlan?
	let model: AgentModelPresentation
	let modelNames: [String]
	let modelPicker: AgentModelPickerPresentation
	let onModelOpen: () -> Void
	let onModel: (String) -> Void
	let effort: AgentEffortPresentation
	let onEffort: (String?) -> Void
	let enterSends: Bool
	let showsSystem: Bool
	let onShowsSystem: (Bool) -> Void
	let pause: AgentPausePresentation
	let compaction: AgentContextPresentation
	let turnRunning: Bool
	/// The running turn is one the agent started itself: the user can still send, and the prompt joins it.
	let agentTurn: Bool
	let canSend: Bool
	let onSend: () -> Void
	let onStop: () -> Void
	let onPause: () -> Void
	let onResume: () -> Void
	let onKeepPaused: (Bool) -> Void
	let onThreshold: (UInt8?) -> Void
	let onCompactNow: () -> Void
	let onAskRefresh: () -> Void
	/// Who the agent acts as on GitHub, in a line, for the More menu.
	let githubIdentity: String
	let onGitHubIdentity: () -> Void
	let onInstructions: () -> Void
	/// The agent's subscriptions and queue, for the inbox widget; nil without a store.
	let inbox: AgentInboxModel?
	let paused: Bool

	/// The turn actions the bar shows: Stop while a turn runs, Send while none does, and both during a turn the agent
	/// started itself (a prompt joins it). Stop comes first, so Send keeps its place at the end; during a turn the user
	/// sent, Stop replaces it.
	static func actions(turnRunning: Bool, agentTurn: Bool) -> (stop: Bool, send: Bool) {
		(stop: turnRunning, send: !turnRunning || agentTurn)
	}

	var sendHint: String {
		enterSends ? "Enter sends · Shift+Enter newline" : "⌘Enter / Ctrl+Enter sends · Enter newline"
	}

	var body: some View {
		HStack(spacing: 12) {
			// The widgets give way, never the turn actions: the first form that fits is drawn, giving up the spend's text
			// first (the widest and least acted on), then the model's and effort's; when even that doesn't fit, the
			// widgets' end is clipped.
			ViewThatFits(in: .horizontal) {
				widgets.environment(\.compactWidgets, [])
				widgets.environment(\.compactWidgets, [.plan])
				widgets.environment(\.compactWidgets, [.plan, .model, .effort])
			}
			.frame(maxWidth: .infinity, alignment: .leading)
			.clipped()
			let actions = Self.actions(turnRunning: turnRunning, agentTurn: agentTurn)
			HStack(spacing: 12) {
				if actions.stop {
					Button("■ Stop", action: onStop)
						.help(agentTurn ? "Interrupt the turn the agent started itself" : "Interrupt the current turn")
						.accessibilityIdentifier("agent-stop")
				}
				if actions.send {
					Button("Send", action: onSend).disabled(!canSend)
						.help(agentTurn ? "\(sendHint) · Joins the turn the agent is running" : sendHint)
						.accessibilityHint(sendHint)
				}
			}
			.fixedSize()
		}
	}

	private var widgets: some View {
		HStack(spacing: 12) {
			// The agent's settings and its context in one capsule, styled as the Messages-only one; still two controls.
			HStack(spacing: 6) {
				AgentMoreWidget(
					command: command, onCommand: onCommand, githubIdentity: githubIdentity, onGitHubIdentity: onGitHubIdentity,
					onInstructions: onInstructions
				).fixedSize()
				AgentContextWidget(context: context)
					.popover(compaction, onThreshold: onThreshold, onCompactNow: onCompactNow, onAskRefresh: onAskRefresh)
			}
			.widgetCapsule()
			if let plan, AgentPlanPresentation(plan: plan, now: .now).shown {
				AgentPlanWidget(plan: plan)
			}
			AgentModelWidget(presentation: model, names: modelNames)
				.popover(modelPicker, onOpen: onModelOpen, onPick: onModel)
			AgentEffortWidget(presentation: effort, onPick: onEffort)
			if let inbox {
				AgentInboxWidget(summary: inbox.summary).popover(inbox, paused: paused)
			}
			AgentMessagesOnlyToggle(showsSystem: showsSystem, onShowsSystem: onShowsSystem)
			AgentPauseWidget(presentation: pause, onPause: onPause, onResume: onResume, onKeepPaused: onKeepPaused)
		}
		.padding(.trailing, 12)
	}
}

/// The Widget Bar's widgets that show only their glyph, their text staying in the tooltip, the accessibility value and
/// the popover: so a narrow window (its minimum width, a region's wider numbers, a long model name) keeps the bar whole.
struct CompactWidgets: OptionSet {
	let rawValue: Int
	static let plan = CompactWidgets(rawValue: 1 << 0)
	static let model = CompactWidgets(rawValue: 1 << 1)
	static let effort = CompactWidgets(rawValue: 1 << 2)
}

extension EnvironmentValues {
	@Entry var compactWidgets: CompactWidgets = []
}

/// The chat's "Messages only" switch: on hides the system messages (tool calls, thinking, the session's notes), off
/// shows them. Its glyph and a native switch are held together in a capsule, with what it does in the tooltip. What
/// needs the user (errors, permission requests) shows either way.
///
/// What is stored is the inverse, whether the chat shows its system messages: the agent's choice (`AgentChat.showsSystem`,
/// the core's `agent_views.show_system` through `SetAgentShowSystem`), which can be changed on a paused agent;
/// `messagesOnly` is the one place that inverts it.
struct AgentMessagesOnlyToggle: View {
	/// The agent's stored choice, which the switch shows inverted.
	let showsSystem: Bool
	let onShowsSystem: (Bool) -> Void

	var messagesOnly: Binding<Bool> {
		Binding(get: { !showsSystem }, set: { onShowsSystem(!$0) })
	}

	static func help(messagesOnly: Bool) -> String {
		messagesOnly
			? "Messages only: on. Turn off to show tool calls, thinking, and the session's notes"
			: "Messages only: off. Turn on to hide tool calls, thinking, and the session's notes"
	}

	var body: some View {
		HStack(spacing: 6) {
			Image(systemName: "text.bubble").foregroundStyle(.secondary).accessibilityHidden(true)
			Toggle("Messages only", isOn: messagesOnly)
				.toggleStyle(.switch)
				.controlSize(.mini)
				.labelsHidden()
				// The switch itself is what accessibility sees, which reads its own state as on or off.
				.accessibilityIdentifier("agent-messages-only")
		}
		.widgetCapsule()
		.help(Self.help(messagesOnly: !showsSystem))
	}
}

extension View {
	/// The Widget Bar's capsule, holding widgets that belong together.
	func widgetCapsule() -> some View {
		padding(.horizontal, 8).padding(.vertical, 3)
			.background(.quaternary, in: Capsule())
			.overlay(Capsule().strokeBorder(Color(nsColor: .separatorColor), lineWidth: 1))
	}
}

/// The context usage and the compaction threshold reported by the space actor, as a percentage and a ring, with the full numbers in the tooltip.
struct AgentContextWidget: View {
	let context: ChatContext?
	/// Formats the percentage and the token counts alike; the user's, following changes to their settings.
	var locale: Locale = .autoupdatingCurrent

	/// The used share of the window, at most 1; nil while the usage or the window size is unknown.
	var fraction: Double? {
		guard let context, context.windowTokens > 0 else { return nil }
		return min(1, Double(context.usedTokens) / Double(context.windowTokens))
	}

	/// How far the usage has come to the compaction threshold, which fills the ring; 0 while it is unknown.
	var ringFraction: Double {
		guard let fraction, let context, context.thresholdPercent > 0 else { return fraction ?? 0 }
		return min(1, fraction * 100 / Double(context.thresholdPercent))
	}

	/// The share in the user's format, with the % sign right after it, as in "15.1%" (some locales put a space before it).
	func percent(_ fraction: Double) -> String {
		"\((fraction * 100).formatted(.number.precision(.fractionLength(1)).locale(locale)))%"
	}

	/// The share alone, or "TBD" while it's unknown; the tooltip and the accessibility label say what it is.
	var text: String {
		guard let fraction else { return "TBD" }
		return percent(fraction)
	}

	/// The usage, and the window once it's known.
	var tokens: String {
		guard let context else { return "Waiting for context usage" }
		let used = context.usedTokens.formatted(.number.locale(locale))
		guard context.windowTokens > 0 else { return "\(used) tokens · window size not known yet" }
		return "\(used) / \(context.windowTokens.formatted(.number.locale(locale))) tokens"
	}

	/// What VoiceOver reads after "Agent context": the share in words ("unknown" for the screen's "TBD"), then the tooltip.
	var accessibilityValue: String {
		"\(fraction == nil ? "unknown" : text), \(tooltip)"
	}

	/// Whether this agent has a compaction threshold of its own stored, over its profile's, even an equal one.
	var overridden: Bool { context?.ownThresholdPercent != nil }

	var tooltip: String {
		guard let context else { return tokens }
		guard context.windowTokens > 0 else { return tokens }
		let threshold = overridden
			? "compaction at \(context.thresholdPercent)% for this agent (profile: \(context.defaultThresholdPercent)%)"
			: "compaction at \(context.thresholdPercent)%"
		return "\(tokens) · \(threshold)"
	}

	var body: some View {
		// A steady width, so a change of the share (Compact Now in the popover) or the threshold's badge appearing moves neither
		// the context popover anchored to it (a moved anchor presents it again) nor the widgets after it: the share is
		// right-aligned in the width of "99.9%", so the ring follows it closely, and only a full window widens it.
		HStack(spacing: 6) {
			ZStack(alignment: .trailing) {
				Text(percent(0.999)).hidden()
				Text(text)
			}
			.monospacedDigit()
			ContextRing(fraction: ringFraction).frame(width: 20, height: 20)
				// A badge on the ring, taking no room, for an agent's own threshold. Always there and only faded in: inserting it
				// into the label while the popover is open (as the slider sets the threshold) could close the popover.
				.overlay(alignment: .bottomTrailing) {
					Image(systemName: "slider.horizontal.2.square").font(.system(size: 9))
						.foregroundStyle(.secondary).background(.background, in: .rect(cornerRadius: 2))
						.offset(x: 4, y: 3).opacity(overridden ? 1 : 0).accessibilityHidden(true)
				}
		}
		// A plain button takes clicks only where its label draws: the gaps beside the share would ignore them.
		.contentShape(.rect)
		.font(.callout)
		.foregroundStyle(fraction == nil ? .secondary : .primary)
		.fixedSize()
		.help(tooltip)
		.accessibilityElement(children: .combine)
		.accessibilityLabel("Agent context")
		.accessibilityValue(accessibilityValue)
		.accessibilityIdentifier("agent-context")
	}
}

extension AgentContextWidget {
	/// Opens the context popover on a click, as a plain button around the widget.
	func popover(
		_ presentation: AgentContextPresentation, onThreshold: @escaping (UInt8?) -> Void,
		onCompactNow: @escaping () -> Void, onAskRefresh: @escaping () -> Void
	) -> some View {
		ContextButton(
			widget: self, presentation: presentation, onThreshold: onThreshold, onCompactNow: onCompactNow,
			onAskRefresh: onAskRefresh)
	}
}

extension AgentModelWidget {
	/// Opens the model popover on a click, as a plain button around the widget; a pick closes it.
	func popover(
		_ presentation: AgentModelPickerPresentation, onOpen: @escaping () -> Void, onPick: @escaping (String) -> Void
	) -> some View {
		ModelButton(widget: self, presentation: presentation, onOpen: onOpen, onPick: onPick)
	}
}

private struct ModelButton: View {
	let widget: AgentModelWidget
	let presentation: AgentModelPickerPresentation
	let onOpen: () -> Void
	let onPick: (String) -> Void
	@State private var shown = false

	var body: some View {
		Button {
			shown.toggle()
			if shown { onOpen() }
		} label: {
			widget
		}
		.buttonStyle(.plain)
		.popover(isPresented: $shown, arrowEdge: .top) {
			AgentModelPopover(presentation: presentation, typed: "") { picked in
				shown = false
				onPick(picked)
			}
		}
	}
}

private struct ContextButton: View {
	let widget: AgentContextWidget
	let presentation: AgentContextPresentation
	let onThreshold: (UInt8?) -> Void
	let onCompactNow: () -> Void
	let onAskRefresh: () -> Void
	@State private var shown = false

	var body: some View {
		Button { shown.toggle() } label: { widget }
			.buttonStyle(.plain)
			.popover(isPresented: $shown, arrowEdge: .top) {
				AgentContextPopover(
					widget: widget, presentation: presentation, onThreshold: onThreshold, onCompactNow: onCompactNow,
					onAskRefresh: onAskRefresh)
			}
	}
}

/// A ring filling clockwise from 9 o'clock (a circle's trim starts at 3 o'clock, hence the half turn).
struct ContextRing: View {
	let fraction: Double
	var lineWidth: CGFloat = 3

	var body: some View {
		ZStack {
			Circle().stroke(.quaternary, lineWidth: lineWidth)
			Circle().trim(from: 0, to: fraction).stroke(.tint, lineWidth: lineWidth)
		}
		.rotationEffect(.degrees(180))
		.padding(lineWidth / 2)
	}
}
