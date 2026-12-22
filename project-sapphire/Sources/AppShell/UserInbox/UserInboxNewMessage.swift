import AppKit
import Store
import SwiftUI

/// Who a new message's To is: the agents it suggests for what's typed, and the agent what's typed names.
enum UserInboxRecipient: Equatable {
	case agent(UserInboxAgent)
	/// Nothing typed yet, or the start of a name some agent has.
	case incomplete
	/// Why what's typed names no one agent.
	case refused(String)

	/// The agents whose name starts with `typed` (in any case), the inbox's profile's first (`profile`, its canonical
	/// path), then in the order given (by profile, then by name). None until something is typed, nor once it is the one
	/// matching agent's completion: the system's suggestions window covers the fields below To while it has rows, and
	/// macOS reports the main window disabled meanwhile.
	static func suggestions(_ agents: [UserInboxAgent], typed: String, profile: String?) -> [UserInboxAgent] {
		let typed = typed.trimmingCharacters(in: .whitespaces).lowercased()
		guard !typed.isEmpty else { return [] }
		let matching = agents.filter { $0.name.lowercased().hasPrefix(typed) }
		if matching.count == 1, completion(matching[0], among: agents).lowercased() == typed { return [] }
		return matching.filter { $0.inboxProfile == profile } + matching.filter { $0.inboxProfile != profile }
	}

	/// What choosing `agent` puts in the field: its name, or its name and its profile's when another profile has an agent
	/// of the same name.
	static func completion(_ agent: UserInboxAgent, among agents: [UserInboxAgent]) -> String {
		let shared = agents.contains { $0.id != agent.id && $0.name.lowercased() == agent.name.lowercased() }
		return shared ? "\(agent.name) (\(agent.profileName))" : agent.name
	}

	/// What Tab in To fills in: the top suggestion's completion, as clicking it does; nothing when none shows, or once an
	/// arrow key moved through them since To's last edit, since the app can't see which row the arrows highlighted
	/// (Return takes that one).
	static func tabCompletion(_ agents: [UserInboxAgent], typed: String, profile: String?, arrowed: Bool) -> String? {
		guard !arrowed, let top = suggestions(agents, typed: typed, profile: profile).first else { return nil }
		return completion(top, among: agents)
	}

	/// The agent `typed` names: a completion, or a name (in any case); a name two profiles' agents share is the inbox's
	/// profile's when it has one of them.
	static func resolve(_ typed: String, among agents: [UserInboxAgent], profile: String?) -> UserInboxRecipient {
		let typed = typed.trimmingCharacters(in: .whitespaces)
		guard !typed.isEmpty else { return .incomplete }
		if let agent = agents.first(where: { completion($0, among: agents).lowercased() == typed.lowercased() }) {
			return .agent(agent)
		}
		let named = agents.filter { $0.name.lowercased() == typed.lowercased() }
		if named.count == 1 { return .agent(named[0]) }
		if named.count > 1 {
			let here = named.filter { $0.inboxProfile == profile }
			if here.count == 1 { return .agent(here[0]) }
			return .refused("More than one profile has an agent named \(named[0].name): choose one from the list.")
		}
		if !suggestions(agents, typed: typed, profile: profile).isEmpty { return .incomplete }
		return .refused("No agent is named \(typed). Choose one from the list.")
	}
}

/// The empty pane's card for writing to an agent: New Message…, which opens the new message in the right pane.
struct UserInboxNewMessageCard: View {
	let model: UserInboxModel

	var body: some View {
		HStack(alignment: .top, spacing: 14) {
			Image(systemName: "square.and.pencil").font(.system(size: 22)).foregroundStyle(.secondary)
				.frame(width: 30).accessibilityHidden(true)
			VStack(alignment: .leading, spacing: 4) {
				Text("Message an agent").font(.headline)
				Text("Start a conversation with one of your agents.")
					.font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
			}
			Spacer(minLength: 12)
			Button("New Message…") { Task { await model.compose() } }
				.controlSize(.large)
				.accessibilityIdentifier("user-inbox-new-message")
		}
		.padding(16)
		.frame(maxWidth: 520)
		.background(.quaternary.opacity(0.35), in: .rect(cornerRadius: 10))
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier("user-inbox-new-message-card")
	}
}

/// The right pane while the user writes a new message: To (suggesting every profile's agents), an optional Subject,
/// the message (the shared composer), and Send and Cancel.
struct UserInboxNewMessagePane: View {
	@Bindable var model: UserInboxModel
	@FocusState private var field: Field?

	private enum Field { case to, subject }

	var body: some View {
		let recipient = model.recipient
		VStack(spacing: 0) {
			HStack(spacing: 8) {
				Text("New Message").font(.headline)
				Spacer()
				Button("Cancel") { model.cancelCompose() }
					.accessibilityIdentifier("user-inbox-new-message-cancel")
				Button("Send") { Task { await model.start() } }
					.buttonStyle(.borderedProminent)
					.disabled(!model.canStart)
					.accessibilityIdentifier("user-inbox-new-message-send")
			}
			.padding(.horizontal, 12).frame(height: 40)
			Divider()
			row("To:") {
				HStack(spacing: 6) {
					TextField("An agent's name", text: Binding(get: { model.newMessage.to }, set: { model.editTo($0) }))
						.textFieldStyle(.plain)
						.focused($field, equals: .to)
						.textInputSuggestions {
							ForEach(model.toSuggestions) { agent in
								HStack(spacing: 8) {
									Text(agent.name)
									if !agent.running { Image(systemName: "moon.zzz").foregroundStyle(.secondary) }
									Spacer(minLength: 20)
									Text(agent.profileName).foregroundStyle(.secondary)
								}
								.textInputCompletion(UserInboxRecipient.completion(agent, among: model.agents))
							}
						}
						.accessibilityIdentifier("user-inbox-new-message-to")
						.onKeyPress(keys: [.upArrow, .downArrow]) { _ in
							model.arrowedInTo()
							return .ignored
						}
						.onKeyPress(.tab) {
							guard !Self.inputMethodComposing, model.tabInTo() else { return .ignored }
							return .handled
						}
					if case .agent(let agent) = recipient {
						Text(agent.profileName).font(.caption).foregroundStyle(.secondary)
							.padding(.horizontal, 5).padding(.vertical, 1).overlay(Capsule().stroke(.separator))
							.accessibilityIdentifier("user-inbox-new-message-profile")
					}
				}
			}
			switch recipient {
			case .refused(let reason):
				note(reason, symbol: "exclamationmark.circle", style: AnyShapeStyle(.red), id: "user-inbox-new-message-to-refusal")
			case .agent(let agent) where !agent.running:
				note("\(agent.name) isn't running: it reads your message when it next starts.", symbol: "moon.zzz",
					style: AnyShapeStyle(.secondary), id: "user-inbox-new-message-not-running")
			default:
				EmptyView()
			}
			Divider()
			row("Subject:") {
				TextField("[no subject]", text: Binding(get: { model.newMessage.subject }, set: { model.newMessage.subject = $0 }))
					.textFieldStyle(.plain)
					.focused($field, equals: .subject)
					.accessibilityIdentifier("user-inbox-new-message-subject")
					// The message is an AppKit editor, which SwiftUI's Tab order doesn't reach.
					.onKeyPress(.tab) {
						guard !Self.inputMethodComposing else { return .ignored }
						model.newMessageComposer.focus()
						return .handled
					}
					// Down into Neovim's editor, as Control+k at its top comes up here; with the plain one, the key stays a no-op.
					.onKeyPress(keys: ["j"]) { press in
						guard press.modifiers == .control, !Self.inputMethodComposing, model.newMessageComposer.enter(from: .up)
						else { return .ignored }
						return .handled
					}
			}
			Divider()
			MessageComposer(
				text: ComposerText(get: { model.newMessage.body }, set: { model.newMessage.body = $0 }),
				draftKey: { "inbox-new-message" }, completion: { model.newMessageCompletion }, settings: { model.composerSettings }, onSend: { Task { await model.start() } },
				identifier: "user-inbox-new-message-body", label: "Your message", focus: model.newMessageComposer)
				.padding(8)
			if let refusal = model.startRefusal {
				Text(refusal).font(.callout).foregroundStyle(.red)
					.frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 12).padding(.vertical, 6)
					.accessibilityIdentifier("user-inbox-new-message-refusal")
			}
		}
		.onAppear { if model.newMessage.to.isEmpty { field = .to } }
		.onChange(of: model.subjectFocusRequests) { field = .subject }
		.alert("Keep this message as a draft?", isPresented: $model.confirmingCancel) {
			Button("Keep as Draft") { model.keepDraft() }.keyboardShortcut(.defaultAction)
			Button("Discard", role: .destructive) { model.discardDraft() }
			Button("Cancel", role: .cancel) {}
		} message: {
			Text("Your draft is kept until you send or discard it.")
		}
	}

	/// Whether an input method is composing in the focused field, which owns Tab until it ends.
	private static var inputMethodComposing: Bool {
		(NSApp.keyWindow?.firstResponder as? NSTextView)?.hasMarkedText() == true
	}

	private func row<Content: View>(_ label: String, @ViewBuilder _ content: () -> Content) -> some View {
		HStack(spacing: 8) {
			Text(label).foregroundStyle(.secondary).frame(width: 60, alignment: .trailing)
			content()
		}
		.padding(.horizontal, 10).padding(.vertical, 8)
	}

	private func note(_ text: String, symbol: String, style: AnyShapeStyle, id: String) -> some View {
		Label(text, systemImage: symbol).font(.callout).foregroundStyle(style)
			.frame(maxWidth: .infinity, alignment: .leading)
			.padding(.leading, 78).padding(.bottom, 6)
			.accessibilityIdentifier(id)
	}
}
