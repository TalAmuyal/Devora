import AppKit
import CoreBindings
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

/// The card that changes an agent's Claude Code command: the field, the profile's command as a one-click fill, and
/// Apply. `onApply` returns why the core refused the command (not found, not Claude Code, or not offering the agent's
/// model), which the card shows under the field; applied, the card is done.
struct AgentCommandCard: View {
	let presentation: AgentCommandPresentation
	let onApply: (String) async -> String?
	let onDone: () -> Void
	@State private var draft: String
	@State private var refused: String?
	@State private var applying = false
	@FocusState private var editing: Bool

	init(presentation: AgentCommandPresentation, onApply: @escaping (String) async -> String?, onDone: @escaping () -> Void) {
		self.presentation = presentation
		self.onApply = onApply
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
			refused = await onApply(trimmed)
			applying = false
			if refused == nil { onDone() }
		}
	}
}

/// The icon-only widget at the far left of an agent's widget bar, for what's changed rarely: a click opens a native menu,
/// whose "Claude Code command" sub-menu holds the card, and whose "GitHub identity…" opens the GitHub identity sheet,
/// with what it is now under it. More such settings join the menu as they come. An `NSMenu`
/// popped up from an `NSButton`, since a SwiftUI `Menu` can't hold a view.
struct AgentMoreWidget: NSViewRepresentable {
	static let cardWidth: CGFloat = 320

	let command: AgentCommandPresentation?
	let onCommand: (String) async -> String?
	/// Who the agent acts as on GitHub, in a line, under the menu's GitHub identity item.
	let githubIdentity: String
	let onGitHubIdentity: () -> Void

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
			let command = NSMenuItem(title: "Claude Code command", action: nil, keyEquivalent: "")
			// Until the core has said the agent's command, there is nothing to edit.
			command.isEnabled = widget.command != nil
			menu.autoenablesItems = false
			if let presentation = widget.command {
				let card = NSMenuItem()
				let host = NSHostingView(
					rootView: AgentCommandCard(presentation: presentation, onApply: widget.onCommand) { menu.cancelTracking() }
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
