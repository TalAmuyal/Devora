import CoreBindings
import Observation
import Store
import SwiftUI

/// The agent's inbox as its popover shows it: the subscriptions and the queue, read from the core when the popover
/// opens and whenever the agent's summary changes, and worded by the core again each second (`inbox_wording`), so the
/// popover never reads the agent's space on a timer.
@MainActor
@Observable
final class AgentInboxModel {
	let store: Store
	let profile: String
	let name: String
	private(set) var inbox: Inbox?
	/// Whether its popover is open.
	var shown = false
	/// The subscription being removed, while its form is up, with the message to the agent.
	var removing: InboxSubscription?
	var message = ""
	/// What the latest copy said, while its toast shows.
	private(set) var toast: String?
	@ObservationIgnored private var toastTask: Task<Void, Never>?
	@ObservationIgnored let now: () -> UInt64
	/// How long a copy's toast shows.
	@ObservationIgnored let toastSeconds: TimeInterval

	nonisolated static let defaultToastSeconds: TimeInterval = 1.5

	init(
		store: Store, profile: String, name: String, now: @escaping () -> UInt64 = AgentInboxModel.wallClock,
		toastSeconds: TimeInterval = AgentInboxModel.toastSeconds(from: ProcessInfo.processInfo.environment)
	) {
		self.store = store
		self.profile = profile
		self.name = name
		self.now = now
		self.toastSeconds = toastSeconds
	}

	/// The time `DEVORA_TEST_TOAST_SECONDS` sets, or the default when it is unset or not a positive number.
	/// The XCUITests set a long one: on a busy machine their first look after a click can come seconds later.
	nonisolated static func toastSeconds(from environment: [String: String]) -> TimeInterval {
		guard let value = environment["DEVORA_TEST_TOAST_SECONDS"].flatMap(TimeInterval.init), value.isFinite, value > 0 else {
			return defaultToastSeconds
		}
		return value
	}

	nonisolated static func wallClock() -> UInt64 { UInt64(Date().timeIntervalSince1970 * 1000) }

	var summary: InboxSummary? { store.inboxSummary(profile: profile, name: name) }

	func load() async {
		inbox = await store.agentInbox(profile: profile, name: name)
	}

	/// The core's words for the inbox at `now`; nil before the first read.
	func wording(at now: UInt64) -> InboxWording? {
		inbox.flatMap { try? inboxWording(inbox: $0, nowMs: now) }
	}

	func startRemoving(_ subscription: InboxSubscription) {
		message = ""
		removing = subscription
	}

	/// Removes the subscription the form is for, telling the agent with the message, if any, and closes the popover, whose
	/// widget then shows the notice queued; the form stays up on a refusal, which has its banner. It closes because the
	/// form's field going away would leave the popover without the keys.
	func confirmRemoval() async {
		guard let subscription = removing else { return }
		guard await store.removeAgentSubscription(profile: profile, name: name, id: subscription.id, message: message) else {
			return
		}
		removing = nil
		shown = false
	}

	/// Drops a queued notification, unbeknown to the agent, and reads the inbox again: a drop the core refused (a batch
	/// took it meanwhile) has its banner, and the row mustn't stay to be clicked again.
	func drop(_ queued: InboxQueued) async {
		_ = await store.dropAgentQueued(profile: profile, name: name, id: queued.id)
		await load()
	}

	func copied(_ said: String) {
		toast = said
		toastTask?.cancel()
		toastTask = Task { [weak self] in
			try? await Task.sleep(for: .seconds(self?.toastSeconds ?? Self.defaultToastSeconds))
			guard !Task.isCancelled else { return }
			self?.toast = nil
		}
	}
}

/// The inbox widget in an agent's widget bar: a tray with what is queued, else what the agent is subscribed to, and an
/// orange dot when a subscription asks for the user; nothing when the agent has neither.
struct AgentInboxWidget: View {
	let summary: InboxSummary?

	var body: some View {
		if let summary, let label = try? inboxWidgetLabel(summary: summary) {
			let attention = (try? inboxAttentionLabel(summary: summary)) ?? nil
			HStack(spacing: 5) {
				Image(systemName: "tray.full").foregroundStyle(.secondary)
					.overlay(alignment: .topTrailing) {
						if attention != nil {
							Circle().fill(.orange).frame(width: 7, height: 7).offset(x: 3, y: -2)
						}
					}
				// As wide as its longest label, so a change doesn't move the anchor of an open popover (SwiftUI would present it anew).
				ZStack(alignment: .leading) {
					Text("20 subscribed").hidden()
					Text("999 queued").hidden()
					Text(label)
				}
			}
			.font(.callout)
			.fixedSize()
			.help([label, attention].compactMap { $0 }.joined(separator: " · "))
			.accessibilityElement(children: .combine)
			.accessibilityLabel("Agent notifications")
			.accessibilityValue([label, attention].compactMap { $0 }.joined(separator: ", "))
			.accessibilityIdentifier("agent-inbox")
		}
	}
}

extension AgentInboxWidget {
	/// Opens the inbox popover on a click, as a plain button around the widget.
	func popover(_ model: AgentInboxModel, paused: Bool) -> some View {
		InboxButton(widget: self, model: model, paused: paused)
	}
}

private struct InboxButton: View {
	let widget: AgentInboxWidget
	let model: AgentInboxModel
	let paused: Bool

	var body: some View {
		@Bindable var model = model
		Button { model.shown.toggle() } label: { widget }
			.buttonStyle(.plain)
			.popover(isPresented: $model.shown, arrowEdge: .top) {
				AgentInboxPopover(model: model, paused: paused)
					// Read again whenever what it comes to changes, as when a notification arrives or goes out.
					.task(id: model.summary) { await model.load() }
			}
	}
}

struct AgentInboxPopover: View {
	@Bindable var model: AgentInboxModel
	let paused: Bool
	@State private var now = AgentInboxModel.wallClock()

	var body: some View {
		content(model.wording(at: now))
			// Worded again each second while it shows; the inbox itself is read only on its changes.
			// A `.task` loop, not a `TimelineView`: a `TimelineView` here broke Escape in the popover.
			.task {
				while !Task.isCancelled {
					try? await Task.sleep(for: .seconds(1))
					now = AgentInboxModel.wallClock()
				}
			}
		.frame(width: 460)
		.animation(.easeInOut(duration: 0.2), value: model.toast)
		.accessibilityIdentifier("agent-inbox-popover")
	}

	@ViewBuilder private func content(_ wording: InboxWording?) -> some View {
		if let removing = model.removing {
			RemovalForm(model: model, subscription: removing)
		} else {
			VStack(alignment: .leading, spacing: 10) {
				HStack {
					Text("Notifications").font(.headline)
					if let toast = model.toast {
						// Beside the title, so it covers nothing; its text is also announced (`CopyAction`).
						Label(toast, systemImage: "checkmark.circle.fill")
							.font(.callout)
							.padding(.horizontal, 8).padding(.vertical, 2)
							.background(.regularMaterial, in: .capsule)
							.transition(.opacity)
							.accessibilityIdentifier("agent-inbox-toast")
					}
					Spacer()
					if let attention = wording?.attention {
						Label(attention, systemImage: "exclamationmark.triangle.fill").foregroundStyle(.orange).font(.callout)
					}
				}
				if let inbox = model.inbox, let wording {
					queued(inbox, wording)
					Divider()
					subscriptions(inbox, wording)
				} else {
					ProgressView().frame(maxWidth: .infinity)
				}
			}
			.padding(14)
		}
	}

	@ViewBuilder private func queued(_ inbox: Inbox, _ wording: InboxWording) -> some View {
		section("Queued", count: inbox.queued.count)
		if paused, !inbox.queued.isEmpty {
			Text("Paused: these go to the agent when it resumes").font(.caption).foregroundStyle(.secondary)
		}
		if inbox.queued.isEmpty {
			Text("Nothing is waiting for the agent.").font(.callout).foregroundStyle(.secondary)
		}
		ForEach(Array(inbox.queued.enumerated()), id: \.element.id) { index, queued in
			HStack(alignment: .firstTextBaseline) {
				VStack(alignment: .leading, spacing: 2) {
					Text(queued.subject).fontWeight(.medium)
					Text(queued.line).foregroundStyle(.secondary).lineLimit(2)
				}
				Spacer(minLength: 8)
				Text(wording.arrivals[safe: index] ?? "").font(.caption).foregroundStyle(.secondary)
				Button { Task { await model.drop(queued) } } label: { Image(systemName: "minus.circle") }
					.buttonStyle(.borderless)
					.help("Drop this notification: the agent won't get it, and isn't told")
					.accessibilityLabel("Drop notification \(queued.subject): \(queued.line)")
			}
			.accessibilityElement(children: .contain)
		}
	}

	@ViewBuilder private func subscriptions(_ inbox: Inbox, _ wording: InboxWording) -> some View {
		section("Subscriptions", count: inbox.subscriptions.count)
		if inbox.subscriptions.isEmpty {
			Text("The agent has no subscriptions.").font(.callout).foregroundStyle(.secondary)
		}
		ForEach(Array(inbox.subscriptions.enumerated()), id: \.element.id) { index, subscription in
			SubscriptionRow(
				subscription: subscription, status: wording.statuses[safe: index] ?? "", onCopied: model.copied,
				onRemove: { model.startRemoving(subscription) })
		}
	}

	private func section(_ title: String, count: Int) -> some View {
		HStack(spacing: 6) {
			Text(title).font(.subheadline.weight(.semibold))
			Text("\(count)").font(.subheadline).foregroundStyle(.secondary)
		}
	}
}

/// A subscription in a list of them: the agent popover's, and the user's own in the inbox's Manage sheet.
struct SubscriptionRow: View {
	let subscription: InboxSubscription
	let status: String
	let onCopied: (String) -> Void
	let onRemove: () -> Void
	/// What its accessibility identifier starts with, before the subscription's number.
	var identifier = "agent-subscription"

	var body: some View {
		HStack(alignment: .top, spacing: 8) {
			Image(systemName: icon).foregroundStyle(.secondary).frame(width: 18).accessibilityHidden(true)
			// A fixed column, wide enough for "#20" and the hover glyph, so the subjects line up.
			CopyableValue(value: "#\(subscription.id)", onCopied: onCopied).frame(width: 44, alignment: .leading)
			VStack(alignment: .leading, spacing: 2) {
				HStack(spacing: 6) {
					Text(subscription.subject).fontWeight(.medium)
					if subscription.once, subscription.kind != .timer {
						Text("once").font(.caption2).padding(.horizontal, 5).padding(.vertical, 1)
							.background(.quaternary, in: Capsule())
					}
				}
				Text(watches).font(.system(.caption, design: .monospaced)).foregroundStyle(.secondary)
					.lineLimit(1).truncationMode(.middle).help(watches)
				statusLine
			}
			Spacer(minLength: 8)
			Button(action: onRemove) { Image(systemName: "minus.circle") }
				.buttonStyle(.borderless)
				.help("Remove this subscription")
				.accessibilityLabel("Remove subscription #\(subscription.id), \(subscription.subject)")
		}
		.padding(.vertical, 4)
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier("\(identifier)-\(subscription.id)")
	}

	/// A timer's time in the user's own calendar and clock, as the system formats it; anything else as it is.
	private var watches: String {
		guard subscription.kind == .timer, let due = subscription.dueAt else { return subscription.watches }
		return Date(timeIntervalSince1970: Double(due) / 1000).formatted(date: .abbreviated, time: .shortened)
	}

	private var icon: String {
		switch subscription.kind {
		case .command: "apple.terminal"
		case .pullRequest: "arrow.triangle.pull"
		case .timer: "alarm"
		}
	}

	@ViewBuilder private var statusLine: some View {
		switch subscription.health {
		case .ok:
			Text(status).font(.caption).foregroundStyle(.secondary)
		case .offline:
			Label(status, systemImage: "wifi.slash").font(.caption).foregroundStyle(.secondary)
		case .failing:
			Text(status).font(.caption).foregroundStyle(.secondary).lineLimit(2)
		case .warning:
			Label(status, systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.orange).lineLimit(2)
		case .stopped:
			Label(status, systemImage: "stop.circle.fill").font(.caption).foregroundStyle(.red).lineLimit(2)
		}
	}
}

/// Removing a subscription: what the agent will be told, with the user's optional message, as plain text.
private struct RemovalForm: View {
	@Bindable var model: AgentInboxModel
	let subscription: InboxSubscription

	var body: some View {
		VStack(alignment: .leading, spacing: 10) {
			Text("Remove subscription #\(subscription.id)?").font(.headline)
			Text("The agent is told in its next batch of notifications, with your message if you write one.")
				.font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
			TextField("Message to the agent (optional)", text: $model.message)
				.accessibilityIdentifier("agent-subscription-removal-message")
			HStack {
				Spacer()
				Button("Cancel") { model.removing = nil }.keyboardShortcut(.cancelAction)
				Button("Remove", role: .destructive) { Task { await model.confirmRemoval() } }
					.keyboardShortcut(.defaultAction)
					.accessibilityIdentifier("agent-subscription-remove")
			}
		}
		.padding(14)
	}
}

extension Array {
	subscript(safe index: Int) -> Element? { indices.contains(index) ? self[index] : nil }
}
