import AppKit
import CoreBindings
import Store
import SwiftUI

/// What an agent's Claude Code command control shows, from the core's `ChatClaudeCommand`: the command the agent is set
/// to, and its profile's as it is now. Nil until the core has said it.
struct AgentCommandPresentation: Equatable {
	let command: String
	/// The profile's command, which the card offers to fill in. Not a link: the agent keeps what's applied.
	let profileCommand: String

	init?(_ command: ChatClaudeCommand?) {
		guard let command else { return nil }
		self.command = command.setTo
		profileCommand = command.profile
	}
}

/// What the command card asks of the chat: to set the command, and, for one that doesn't offer the agent's model, to
/// offer the switch to it with a model it does (`AgentCommandSwitchSheet`).
struct AgentCommandActions {
	let set: (String) async -> AgentCommandOutcome
	let offerSwitch: (AgentCommandSwitch) -> Void
}

/// The card that changes an agent's Claude Code command: the field, the profile's command as a one-click fill, and
/// Apply. A refusal (not found, not Claude Code) shows under the field; applied, the card is done. A command that
/// doesn't offer the agent's model closes the menu for the sheet that switches to it with one it does
/// (`AgentCommandSwitchSheet`): a menu doesn't lay out again around a view that grows while it's open.
struct AgentCommandCard: View {
	let presentation: AgentCommandPresentation
	let actions: AgentCommandActions
	let onDone: () -> Void
	@State private var draft: String
	@State private var refused: String?
	@State private var applying = false
	@FocusState private var editing: Bool

	init(presentation: AgentCommandPresentation, actions: AgentCommandActions, onDone: @escaping () -> Void) {
		self.presentation = presentation
		self.actions = actions
		self.onDone = onDone
		_draft = State(initialValue: presentation.command)
	}

	private var trimmed: String { draft.trimmingCharacters(in: .whitespaces) }
	private var canApply: Bool { !applying && !trimmed.isEmpty && trimmed != presentation.command }

	var body: some View {
		VStack(alignment: .leading, spacing: 8) {
			Text("Claude Code command").font(.callout.weight(.medium))
			TextField("a command name or a path", text: $draft)
				.textFieldStyle(.roundedBorder)
				.font(.callout.monospaced())
				.focused($editing)
				.onSubmit(apply)
				.accessibilityIdentifier("agent-command-field")
			HStack {
				Button("Use the Profile's (\(presentation.profileCommand))") { draft = presentation.profileCommand }
					.disabled(draft == presentation.profileCommand)
					.accessibilityIdentifier("agent-command-profile")
				Spacer()
				Button("Apply", action: apply)
					.keyboardShortcut(.defaultAction)
					.disabled(!canApply)
					.accessibilityIdentifier("agent-command-apply")
			}
			if let refused {
				Label(refused, systemImage: "exclamationmark.triangle")
					.font(.callout).foregroundStyle(.orange)
					.fixedSize(horizontal: false, vertical: true)
					.accessibilityIdentifier("agent-command-refused")
			} else {
				Label("Takes effect at the agent's next launch.", systemImage: "info.circle")
					.font(.callout).foregroundStyle(.secondary)
			}
		}
		.onAppear { editing = true }
		.onChange(of: draft) { refused = nil }
	}

	private func apply() {
		guard canApply else { return }
		applying = true
		Task {
			defer { applying = false }
			switch await actions.set(trimmed) {
			case .applied: onDone()
			case .refused(let reason): refused = reason
			case .modelNotOffered(let models):
				onDone()
				actions.offerSwitch(models)
			}
		}
	}
}

/// The sheet's model: a command that doesn't offer the agent's model, the one picked of those it does, and the switch.
@MainActor
@Observable
final class AgentCommandSwitchModel: Identifiable {
	let offer: AgentCommandSwitch
	/// Whether the agent runs now, so the switch restarts it: asked as the sheet draws, since it can start or pause meanwhile.
	@ObservationIgnored private let running: () -> Bool
	var picked: String?
	private(set) var refused: String?
	private(set) var switching = false
	/// The switch waits for the agent's running turn to end, which can't be taken back once asked for: the sheet says so,
	/// and closing it leaves the switch going.
	private(set) var waitsForTurn = false
	@ObservationIgnored private var closed = false
	@ObservationIgnored private let switchWith: (_ command: String, _ model: String) async -> String?
	/// Where a refusal goes once the sheet is closed: the switch went on without it.
	@ObservationIgnored private let report: (String) -> Void
	@ObservationIgnored var dismiss: () -> Void = {}

	init(
		offer: AgentCommandSwitch, running: @escaping () -> Bool,
		switchWith: @escaping (_ command: String, _ model: String) async -> String?, report: @escaping (String) -> Void
	) {
		self.offer = offer
		self.running = running
		self.switchWith = switchWith
		self.report = report
	}

	/// Cancel, or Close once a switch waits for the turn.
	var closeTitle: String { switching ? "Close" : "Cancel" }

	func close() {
		closed = true
		dismiss()
	}

	var rows: [ModelSuggestions.Row] { offer.offered.rows(for: .agentModel) }
	var canSwitch: Bool { picked != nil && !switching }
	var switchTitle: String { running() ? "Switch and Restart" : "Switch" }

	/// The arrows' move through the list: the first row or the last when nothing is picked yet.
	func movePick(by step: Int) {
		let values = rows.map(\.completion)
		guard !values.isEmpty else { return }
		guard let picked, let at = values.firstIndex(of: picked) else {
			self.picked = step > 0 ? values.first : values.last
			return
		}
		self.picked = values[min(max(at + step, 0), values.count - 1)]
	}

	/// What the pick does to the agent's effort, when it drops it: said before the switch, not after.
	var effortNote: String? {
		guard let picked, offer.dropsEffort(picked), let effort = offer.effort else { return nil }
		let name = rows.first { $0.completion == picked }?.name ?? picked
		return "\(name) doesn't take the effort \(effort): it goes back to Claude Code's default."
	}

	func switchNow() async {
		guard let picked, canSwitch else { return }
		switching = true
		waitsForTurn = running()
		let refusal = await switchWith(offer.command, picked)
		switching = false
		waitsForTurn = false
		guard let refusal else { return close() }
		if closed { report(refusal) } else { refused = refusal }
	}
}

/// Switching an agent to a command that doesn't offer its model, with one the command does: why the agent's own won't do,
/// the models it offers in the core's two sections as every model field shows them (scrolling past a dozen or so), one to
/// pick, what the pick does to the agent's effort, and Switch, or Switch and Restart for a running agent.
struct AgentCommandSwitchSheet: View {
	@Bindable var model: AgentCommandSwitchModel
	@FocusState private var listFocused: Bool

	var body: some View {
		VStack(alignment: .leading, spacing: 12) {
			Text("Switch with another model").font(.headline)
			// One line, its middle cut for a long path, with the whole command on hover.
			Text(model.offer.command)
				.font(.body.monospaced()).lineLimit(1).truncationMode(.middle)
				.help(model.offer.command)
				.accessibilityIdentifier("agent-command-switch-command")
			Text("This command doesn't offer the agent's model \(model.offer.model). Pick one it offers. The agent then switches to this command and that model together.")
				.fixedSize(horizontal: false, vertical: true)
				.accessibilityIdentifier("agent-command-switch-why")
			ScrollViewReader { scroller in
				ScrollView {
					VStack(alignment: .leading, spacing: 2) {
						ForEach(ModelSuggestionsMenu.sections(model.rows), id: \.0) { section, rows in
							Text(section.rawValue).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
								.padding(.top, section == .modelIDs ? 8 : 0)
							ForEach(rows) { row in modelRow(row).id(row.completion) }
						}
					}
					.padding(8)
					.frame(maxWidth: .infinity, alignment: .leading)
				}
				.onChange(of: model.picked) { _, picked in
					if let picked { scroller.scrollTo(picked) }
				}
			}
			.frame(height: 280)
			.focusable()
			.focusEffectDisabled()
			.focused($listFocused)
			.onKeyPress(.downArrow) { model.movePick(by: 1); return .handled }
			.onKeyPress(.upArrow) { model.movePick(by: -1); return .handled }
			.onAppear { listFocused = true }
			.accessibilityIdentifier("agent-command-models")
			.background(.background, in: .rect(cornerRadius: 6))
			.overlay(RoundedRectangle(cornerRadius: 6).stroke(.separator))
			if let note = model.effortNote {
				Label(note, systemImage: "info.circle")
					.font(.callout).foregroundStyle(.secondary)
					.fixedSize(horizontal: false, vertical: true)
					.accessibilityIdentifier("agent-command-effort-note")
			}
			if model.waitsForTurn {
				HStack(alignment: .firstTextBaseline, spacing: 8) {
					ProgressView().controlSize(.small)
					Text("Waiting for the agent to finish its turn. It then restarts with this command and model, also if you close this.")
						.fixedSize(horizontal: false, vertical: true)
				}
				.font(.callout).foregroundStyle(.secondary)
				.accessibilityElement(children: .combine)
				.accessibilityIdentifier("agent-command-switch-waiting")
			}
			if let refused = model.refused {
				Label(refused, systemImage: "exclamationmark.triangle")
					.font(.callout).foregroundStyle(.orange)
					.fixedSize(horizontal: false, vertical: true)
					.accessibilityIdentifier("agent-command-switch-refused")
			}
			HStack {
				Spacer()
				Button(model.closeTitle) { model.close() }
					.keyboardShortcut(.cancelAction)
					.accessibilityIdentifier("agent-command-switch-cancel")
				Button(model.switchTitle) { Task { await model.switchNow() } }
					.keyboardShortcut(.defaultAction)
					.disabled(!model.canSwitch)
					.accessibilityIdentifier("agent-command-switch")
			}
		}
		.padding(20)
		.frame(width: 460)
	}

	private func modelRow(_ row: ModelSuggestions.Row) -> some View {
		let picked = model.picked == row.completion
		return Button { model.picked = row.completion } label: {
			HStack(spacing: 8) {
				Image(systemName: picked ? "largecircle.fill.circle" : "circle")
					.foregroundStyle(picked ? Color.accentColor : .secondary)
				Text(row.name).lineLimit(1)
				Spacer(minLength: 12)
				Text(row.modelID).font(.callout.monospaced()).foregroundStyle(.secondary).lineLimit(1)
			}
			.padding(.vertical, 3)
			.contentShape(Rectangle())
		}
		.buttonStyle(.plain)
		.accessibilityLabel(row.name)
		.accessibilityValue(picked ? "selected" : "")
		.accessibilityAddTraits(picked ? [.isSelected] : [])
		.accessibilityIdentifier("agent-command-model-\(row.completion)")
	}
}

/// The icon-only widget at the far left of an agent's widget bar, for what's changed rarely: a click opens a native menu,
/// whose "Claude Code command" sub-menu holds the card, and whose "GitHub identity…" opens the GitHub identity sheet,
/// with what it is now under it. More such settings join the menu as they come. An `NSMenu`
/// popped up from an `NSButton`, since a SwiftUI `Menu` can't hold a view.
struct AgentMoreWidget: NSViewRepresentable {
	static let cardWidth: CGFloat = 320

	let command: AgentCommandPresentation?
	let onCommand: AgentCommandActions
	/// Who the agent acts as on GitHub, in a line, under the menu's GitHub identity item.
	let githubIdentity: String
	let onGitHubIdentity: () -> Void
	/// Opens the agent's instructions sheet.
	let onInstructions: () -> Void

	func makeCoordinator() -> Coordinator { Coordinator(self) }

	func makeNSView(context: Context) -> NSButton {
		let button = NSButton(
			image: NSImage(systemSymbolName: "ellipsis.circle", accessibilityDescription: "More agent settings")!,
			target: context.coordinator, action: #selector(Coordinator.open(_:)))
		button.isBordered = false
		button.contentTintColor = .secondaryLabelColor
		button.toolTip = "More agent settings"
		button.setAccessibilityIdentifier("agent-more")
		return button
	}

	func updateNSView(_ button: NSButton, context: Context) { context.coordinator.widget = self }

	@MainActor
	final class Coordinator: NSObject {
		var widget: AgentMoreWidget
		init(_ widget: AgentMoreWidget) { self.widget = widget }

		@objc func open(_ button: NSButton) {
			let menu = NSMenu()
			let instructions = NSMenuItem(title: "Instructions…", action: #selector(openInstructions), keyEquivalent: "")
			instructions.target = self
			instructions.setAccessibilityIdentifier("agent-more-instructions")
			menu.addItem(instructions)
			menu.addItem(.separator())
			let command = NSMenuItem(title: "Claude Code command", action: nil, keyEquivalent: "")
			// Until the core has said the agent's command, there is nothing to edit.
			command.isEnabled = widget.command != nil
			menu.autoenablesItems = false
			if let presentation = widget.command {
				let card = NSMenuItem()
				let host = NSHostingView(
					rootView: AgentCommandCard(presentation: presentation, actions: widget.onCommand) { menu.cancelTracking() }
						.padding(12).frame(width: AgentMoreWidget.cardWidth))
				host.frame.size = host.fittingSize
				card.view = host
				let submenu = NSMenu()
				submenu.addItem(card)
				command.submenu = submenu
			}
			menu.addItem(command)
			let identity = NSMenuItem(title: "GitHub identity…", action: #selector(githubIdentity), keyEquivalent: "")
			identity.target = self
			menu.addItem(identity)
			let current = NSMenuItem(title: "Currently: \(widget.githubIdentity)", action: nil, keyEquivalent: "")
			current.isEnabled = false
			menu.addItem(current)
			menu.popUp(positioning: nil, at: NSPoint(x: 0, y: -4), in: button)
		}

		@objc func githubIdentity() { widget.onGitHubIdentity() }
		@objc func openInstructions() { widget.onInstructions() }
	}
}

/// The line above the prompt while a running agent's CLI still runs another command than the one the agent is set to:
/// the change waits for a launch, and Restart Now makes it one, once the running turn has ended.
struct AgentCommandRestartLine: View {
	let command: String
	let onRestart: () -> Void

	var body: some View {
		HStack(alignment: .firstTextBaseline, spacing: 8) {
			Image(systemName: "info.circle").accessibilityHidden(true)
			Text("Runs “\(command)” from its next launch.")
			Spacer()
			Button("Restart Now", action: onRestart).accessibilityIdentifier("agent-command-restart")
		}
		.padding(.horizontal, 12).padding(.vertical, 8).foregroundStyle(.secondary)
		// Contained, so the button keeps its own identifier under the line's.
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier("agent-command-pending")
	}
}

/// The line above the prompt about the agent's instructions: a change waiting for its next session, with Ask Session
/// Refresh, a render that failed, so it keeps the ones it has (the core's `refresh`), or prompt sections it links to
/// that couldn't be read, so they render as their last text (the core's `sections`).
struct AgentInstructionsLine: View {
	let instructions: ChatInstructions
	let canAsk: Bool
	let onAsk: () -> Void
	/// Now, for how long ago a missing section's kept text was read.
	var now = Date()

	var body: some View {
		// Each fact on a line of its own, since any of them can hold with the others.
		VStack(alignment: .leading, spacing: 6) {
			if let failure = instructions.failure {
				line("exclamationmark.triangle.fill") {
					Text("Its instructions couldn't be rendered again, so it keeps the ones it has: \(failure)")
						.textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
				}
			}
			if !instructions.missing.isEmpty {
				line("exclamationmark.triangle.fill") {
					Text(Self.missingText(instructions.missing, now: now))
						.textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
						.accessibilityIdentifier("agent-instructions-missing")
				}
			}
			if instructions.pending {
				line("arrow.triangle.2.circlepath") {
					Text("Its instructions changed. The agent was asked to refresh its session at a good stopping point.")
						.fixedSize(horizontal: false, vertical: true)
					Spacer()
					Button("Ask Session Refresh", action: onAsk).disabled(!canAsk)
						.accessibilityIdentifier("agent-instructions-ask-refresh")
				}
			}
		}
		.padding(.horizontal, 12).padding(.vertical, 8).foregroundStyle(.orange)
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier("agent-instructions")
	}

	private func line(_ symbol: String, @ViewBuilder _ content: () -> some View) -> some View {
		HStack(alignment: .firstTextBaseline, spacing: 8) {
			Image(systemName: symbol).accessibilityHidden(true)
			content()
		}
		.frame(maxWidth: .infinity, alignment: .leading)
	}

	/// Each missing section, with what it renders as: the text it last had, read so long ago, or nothing.
	static func missingText(_ missing: [ChatMissingSection], now: Date) -> String {
		let each = missing.map { section -> String in
			let kept = section.keptFrom.map { read -> String in
				let ago = UInt64(max(0, now.timeIntervalSince1970 - Double(read)))
				return "keeps the text it read \((try? formatDuration(seconds: ago)) ?? "") ago"
			} ?? "was never read, so it's left out"
			return "\"\(section.name)\" (\(section.why)) \(kept)"
		}
		return (missing.count == 1 ? "A prompt section can't be read: " : "Prompt sections can't be read: ") + each.joined(separator: "; ") + "."
	}
}

/// The chat's failure line: what failed, with Retry. When it's a launch that couldn't resume the conversation through a
/// changed command (`previousCommand`), it also offers to revert to the command that last ran, or to clear the
/// conversation, which asks first, since it's the one that can't be undone.
///
/// A failed launch (a command that isn't found or isn't Claude Code, or any other) shows only here and as ⚠️ on its tab,
/// with no error banner: the core only logs a failure the chat shows. Retry launches the agent again in the same tab,
/// looking its command up afresh; a successful launch clears the line, and a relaunch of the app tries the launch again.
struct AgentFailureLine: View {
	let error: String
	let previousCommand: String?
	let retryDisabled: Bool
	let onRetry: () -> Void
	let onRevert: () -> Void
	let onClear: () -> Void
	@State private var confirmingClear = false

	var body: some View {
		VStack(alignment: .leading, spacing: 8) {
			HStack(alignment: .firstTextBaseline, spacing: 8) {
				Image(systemName: "exclamationmark.triangle.fill").accessibilityHidden(true)
				Text(error).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
				Spacer()
				if previousCommand == nil { retry }
			}
			.foregroundStyle(.orange)
			if let previousCommand {
				HStack(spacing: 8) {
					Spacer()
					retry
					Button("Revert to “\(previousCommand)”", action: onRevert)
						.disabled(retryDisabled)
						.accessibilityIdentifier("agent-command-revert")
					Button("Clear conversation") { confirmingClear = true }
						.disabled(retryDisabled)
						.accessibilityIdentifier("agent-conversation-clear")
				}
			}
		}
		.padding(.horizontal, 12).padding(.vertical, 8)
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier("agent-chat-failure")
		.confirmationDialog("Clear this agent's conversation?", isPresented: $confirmingClear) {
			Button("Clear Conversation", role: .destructive, action: onClear)
			Button("Cancel", role: .cancel) {}
		} message: {
			Text("The agent starts a new conversation and no longer has this one. What's above stays readable here. This can't be undone.")
		}
	}

	private var retry: some View {
		Button("Retry", action: onRetry).disabled(retryDisabled)
	}
}
