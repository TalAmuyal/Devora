import CoreBindings
import Store
import SwiftUI

/// The user's subscriptions' card on the empty pane: how many there are, how many need attention, and Manage…; with
/// none, what they're for and Subscribe….
struct UserSubscriptionsCard: View {
	let model: UserSubscriptionsModel
	/// The inbox's profile filter, the subscribe form's first choice.
	let profile: String?

	var body: some View {
		let summary = model.summary
		let count = summary?.subscriptions ?? 0
		HStack(alignment: .top, spacing: 14) {
			Image(systemName: "dot.radiowaves.up.forward").font(.system(size: 22)).foregroundStyle(.secondary)
				.frame(width: 30).accessibilityHidden(true)
			VStack(alignment: .leading, spacing: 4) {
				Text("Your subscriptions").font(.headline)
				Text(count == 0
					? "Get pull request, command and timer updates in your inbox."
					: "\(count == 1 ? "1 subscription" : "\(count) subscriptions"): pull requests, commands and timers that report here.")
					.font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
				if let summary, let attention = try? inboxAttentionLabel(summary: summary) {
					Label(attention, systemImage: "exclamationmark.triangle.fill").font(.callout).foregroundStyle(.orange)
				}
			}
			Spacer(minLength: 12)
			Button(count == 0 ? "Subscribe…" : "Manage…") { Task { await model.manage(profile: profile) } }
				.controlSize(.large)
				.disabled(summary == nil)
				.accessibilityIdentifier("user-subscriptions-manage")
		}
		.padding(16)
		.frame(maxWidth: 520)
		.background(.quaternary.opacity(0.35), in: .rect(cornerRadius: 10))
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier("user-subscriptions-card")
	}
}

/// The Manage sheet: the subscriptions, as the agent popover lists an agent's, or the subscribe form in their place.
struct UserSubscriptionsSheet: View {
	@Bindable var model: UserSubscriptionsModel
	@State private var now = AgentInboxModel.wallClock()

	var body: some View {
		Group {
			if model.subscribing {
				UserSubscribeForm(model: model)
			} else {
				list
			}
		}
		.frame(width: 560)
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier("user-subscriptions-sheet")
		.alert(removalTitle, isPresented: Binding(get: { model.removing != nil }, set: { if !$0 { model.removing = nil } })) {
			Button("Remove", role: .destructive) {
				if let subscription = model.removing { Task { await model.confirmRemoval(of: subscription) } }
			}
			Button("Cancel", role: .cancel) { model.removing = nil }
		} message: {
			Text("Nothing more arrives from it. What it already sent stays in your inbox.")
		}
	}

	private var removalTitle: String {
		guard let subscription = model.removing else { return "" }
		return "Remove subscription #\(subscription.id), “\(subscription.subject)”?"
	}

	private var list: some View {
		VStack(alignment: .leading, spacing: 0) {
			HStack(spacing: 8) {
				Text("Your Subscriptions").font(.title2.bold())
				Text("\(model.inbox?.subscriptions.count ?? 0)").font(.title2).foregroundStyle(.secondary)
				Spacer()
				Button { model.startSubscribing() } label: { Label("Subscribe…", systemImage: "plus") }
					.accessibilityIdentifier("user-subscriptions-subscribe")
				Button("Done") { model.done() }.keyboardShortcut(.defaultAction)
					.accessibilityIdentifier("user-subscriptions-done")
			}
			.padding(.horizontal, 20).padding(.top, 18).padding(.bottom, 6)
			Text("What they report arrives in your inbox, one conversation each.")
				.font(.callout).foregroundStyle(.secondary).padding(.horizontal, 20).padding(.bottom, 10)
			Divider()
			ScrollView {
				VStack(spacing: 0) {
					let inbox = model.inbox
					let statuses = inbox.flatMap { try? userSubscriptionsWording(inbox: $0, nowMs: now) }?.statuses ?? []
					ForEach(Array((inbox?.subscriptions ?? []).enumerated()), id: \.element.id) { index, subscription in
						SubscriptionRow(
							subscription: subscription, status: statuses[safe: index] ?? "", onCopied: { _ in },
							onRemove: { model.removing = subscription }, identifier: "user-subscription")
							.padding(.horizontal, 20).padding(.vertical, 6)
						Divider().padding(.leading, 20)
					}
				}
			}
			.frame(height: 340)
		}
		// Worded again each second while it shows; the list itself is read on its changes.
		.task {
			while !Task.isCancelled {
				try? await Task.sleep(for: .seconds(1))
				now = AgentInboxModel.wallClock()
			}
		}
	}
}

/// The subscribe form: what to watch, under what subject, in which profile; a refusal stays in it.
private struct UserSubscribeForm: View {
	@Bindable var model: UserSubscriptionsModel

	var body: some View {
		VStack(alignment: .leading, spacing: 14) {
			Text("Subscribe").font(.headline)
			Picker("Kind", selection: $model.form.kind) {
				ForEach(UserSubscriptionsModel.Kind.allCases, id: \.self) { Text($0.rawValue).tag($0) }
			}
			.pickerStyle(.segmented).labelsHidden()
			.disabled(model.busy)
			.accessibilityIdentifier("user-subscribe-kind")
			Form {
				TextField("Subject", text: $model.form.subject, prompt: Text("What its messages are about"))
					.accessibilityIdentifier("user-subscribe-subject")
				switch model.form.kind {
				case .pullRequest:
					TextField("Pull request", text: $model.form.pullRequest, prompt: Text("owner/name#123 or its URL"))
						.accessibilityIdentifier("user-subscribe-pull-request")
					note("Its comments, reviews, pushes, CI and its merge or close, as your own gh sees them. It ends when the pull request is merged or closed.")
				case .command:
					TextField("Command", text: $model.form.command, prompt: Text("/absolute/path/to/program, then its arguments"))
						.font(.system(.body, design: .monospaced))
						.accessibilityIdentifier("user-subscribe-command")
					HStack {
						TextField("Run again after", text: $model.form.everySeconds).frame(width: 190)
							.accessibilityIdentifier("user-subscribe-every")
						Text("seconds").foregroundStyle(.secondary)
					}
					Toggle("End after its first run that succeeds", isOn: $model.form.once)
						.accessibilityIdentifier("user-subscribe-once")
					note("It starts with the absolute path of what it runs, and runs in your home directory while Devora is open. Each line it prints is one message.")
					Toggle("Structured output", isOn: $model.form.structured)
						.accessibilityIdentifier("user-subscribe-structured")
					note("Each line the command prints is one JSON object: {\"key\", \"body\"} and an optional \"title\". Lines with the same key go to the same conversation.")
				case .timer:
					DatePicker("At", selection: $model.form.at)
						.accessibilityIdentifier("user-subscribe-at")
					note("One message at that time; if Devora is closed then, when it next opens.")
				}
				Picker("Profile", selection: $model.form.profile) {
					ForEach(model.store.profiles, id: \.path) { profile in
						Text(profile.name).tag(Optional(model.store.userInboxProfilePath(profile)))
					}
				}
				.accessibilityIdentifier("user-subscribe-profile")
			}
			.formStyle(.columns)
			.disabled(model.busy)
			if let refusal = model.refusal {
				Label(refusal, systemImage: "exclamationmark.circle.fill").foregroundStyle(.red).font(.callout)
					.fixedSize(horizontal: false, vertical: true)
					.accessibilityIdentifier("user-subscribe-refusal")
			}
			HStack {
				Spacer()
				Button("Cancel") { model.cancelForm() }.keyboardShortcut(.cancelAction)
					.disabled(model.busy)
					.accessibilityIdentifier("user-subscribe-cancel")
				Button { Task { await model.subscribe() } } label: {
					if model.busy {
						HStack(spacing: 6) {
							ProgressView().controlSize(.mini)
							Text("Subscribing…")
						}
					} else {
						Text("Subscribe")
					}
				}
				.keyboardShortcut(.defaultAction)
				.disabled(!model.canSubscribe)
				.accessibilityIdentifier("user-subscribe-confirm")
			}
		}
		.padding(20)
	}

	private func note(_ text: String) -> some View {
		Text(text).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
	}
}

/// In place of the reply bar, in a subscription's conversation while it runs (a structured one's own, and each of its
/// keys'): its status, that it is structured, and Remove Subscription….
struct UserSubscriptionFooter: View {
	/// What the footer says of a structured subscription.
	static let structuredNote = "Structured: one conversation per key"

	let model: UserSubscriptionsModel
	let subscription: InboxSubscription
	@State private var now = AgentInboxModel.wallClock()

	var body: some View {
		let status = model.inbox.flatMap { inbox in
			(try? userSubscriptionsWording(inbox: inbox, nowMs: now))?.statuses[safe: inbox.subscriptions.firstIndex { $0.id == subscription.id } ?? -1]
		} ?? ""
		HStack(spacing: 8) {
			Text(status).font(.callout).foregroundStyle(.secondary).lineLimit(1)
			if subscription.structured {
				Text(Self.structuredNote).font(.callout).foregroundStyle(.secondary).lineLimit(1)
					.accessibilityIdentifier("user-subscription-structured")
			}
			Spacer()
			Button("Remove Subscription…") { model.removing = subscription }
				.accessibilityIdentifier("user-subscription-remove")
		}
		.padding(.horizontal, 12).frame(height: 40)
		.task {
			while !Task.isCancelled {
				try? await Task.sleep(for: .seconds(1))
				now = AgentInboxModel.wallClock()
			}
		}
	}
}
