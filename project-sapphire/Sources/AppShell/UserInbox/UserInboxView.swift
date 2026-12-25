import CoreBindings
import Foundation
import Store
import SwiftUI
import TranscriptKit

/// The inbox's symbol, on the toolbar button, the tab and the empty pane.
enum UserInboxIcon {
	static let symbol = "bubble.left.and.bubble.right"
}

/// When a message came, in the user's locale: the time today, "Yesterday", the weekday within the week, else the date.
enum UserInboxTime {
	static func text(_ ms: Int64, now: Date = .now, calendar: Calendar = .autoupdatingCurrent, locale: Locale = .autoupdatingCurrent) -> String {
		let date = Date(timeIntervalSince1970: Double(ms) / 1000)
		var calendar = calendar
		calendar.locale = locale
		if calendar.isDate(date, inSameDayAs: now) {
			return date.formatted(Date.FormatStyle(date: .omitted, time: .shortened).locale(locale))
		}
		if let yesterday = calendar.date(byAdding: .day, value: -1, to: now), calendar.isDate(date, inSameDayAs: yesterday) {
			return String(localized: "Yesterday", locale: locale)
		}
		if let week = calendar.date(byAdding: .day, value: -6, to: calendar.startOfDay(for: now)), date >= week {
			return date.formatted(Date.FormatStyle().weekday(.abbreviated).locale(locale))
		}
		return date.formatted(Date.FormatStyle(date: .numeric, time: .omitted).locale(locale))
	}

	/// A message's own time, in full: "Today at 12:41", or its date and time.
	static func full(_ ms: Int64, now: Date = .now, calendar: Calendar = .autoupdatingCurrent, locale: Locale = .autoupdatingCurrent) -> String {
		let date = Date(timeIntervalSince1970: Double(ms) / 1000)
		let time = date.formatted(Date.FormatStyle(date: .omitted, time: .shortened).locale(locale))
		if calendar.isDate(date, inSameDayAs: now) { return "Today at \(time)" }
		return date.formatted(Date.FormatStyle(date: .abbreviated, time: .shortened).locale(locale))
	}
}

/// The inbox tab: the conversations on the left, the one selected on the right.
struct UserInboxView: View {
	@Bindable var model: UserInboxModel

	var body: some View {
		Group {
			if case .unavailable(let reason) = model.store.userInboxStatus {
				UserInboxUnavailable(reason: reason)
			} else {
				HStack(spacing: 0) {
					UserInboxList(model: model).frame(width: 380)
					Divider()
					if model.composing {
						UserInboxNewMessagePane(model: model)
					} else if model.selected != nil {
						UserInboxConversationView(model: model)
					} else {
						UserInboxNothingSelected(empty: model.loaded && model.rows.isEmpty, filter: model.filter) {
							VStack(spacing: 16) {
								UserInboxNewMessageCard(model: model)
								UserSubscriptionsCard(model: model.subscriptions, profile: model.profile)
							}
						}
					}
				}
			}
		}
		.background(.windowBackground)
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier(UserInboxModel.layerName)
		.sheet(isPresented: Binding(get: { model.subscriptions.managing }, set: { if !$0 { model.subscriptions.done() } })) { UserSubscriptionsSheet(model: model.subscriptions) }
		// A conversation's Remove Subscription…; the sheet asks its own while it's up.
		.alert(
			model.subscriptions.removing.map { "Remove subscription #\($0.id), “\($0.subject)”?" } ?? "",
			isPresented: Binding(
				get: { model.subscriptions.removing != nil && !model.subscriptions.managing },
				set: { if !$0 { model.subscriptions.removing = nil } })
		) {
			Button("Remove", role: .destructive) {
				if let subscription = model.subscriptions.removing { Task { await model.subscriptions.confirmRemoval(of: subscription) } }
			}
			Button("Cancel", role: .cancel) { model.subscriptions.removing = nil }
		} message: {
			Text("Nothing more arrives from it. What it already sent stays in your inbox.")
		}
		.alert(alertTitle, isPresented: Binding(get: { model.confirming != nil }, set: { if !$0 { model.confirming = nil } })) {
			Button("Delete", role: .destructive) {
				if let deletion = model.confirming { Task { await model.delete(deletion) } }
			}
			Button("Cancel", role: .cancel) { model.confirming = nil }
		} message: {
			Text("This can't be undone.")
		}
	}

	private var alertTitle: String {
		switch model.confirming {
		case .conversation: "Delete this conversation?"
		case .archived(let count, let profile):
			Self.deleteArchivedTitle(count: count, profile: profile.map(model.store.userInboxProfileName))
		case nil: ""
		}
	}

	/// The alert's question, naming how many go when the list has them all, and the profile under a profile filter.
	static func deleteArchivedTitle(count: Int?, profile: String?) -> String {
		guard let count else {
			return profile.map { "Delete all of \($0)'s archived conversations?" } ?? "Delete all archived conversations?"
		}
		let things = count == 1 ? "archived conversation" : "archived conversations"
		if let profile { return "Delete \(profile)'s \(count) \(things)?" }
		return count == 1 ? "Delete the \(things)?" : "Delete all \(count) \(things)?"
	}
}

private struct UserInboxUnavailable: View {
	let reason: String
	var body: some View {
		VStack(spacing: 8) {
			Image(systemName: "exclamationmark.triangle").font(.system(size: 34)).foregroundStyle(.secondary)
			Text("The inbox isn't available").font(.title3)
			Text(reason).font(.callout).foregroundStyle(.secondary).multilineTextAlignment(.center).textSelection(.enabled)
		}
		.padding(40)
		.frame(maxWidth: .infinity, maxHeight: .infinity)
		.accessibilityIdentifier("user-inbox-unavailable")
	}
}

/// The right pane with no conversation open: what the list holds, and the actions under it (the user's subscriptions' card).
private struct UserInboxNothingSelected<Actions: View>: View {
	let empty: Bool
	let filter: UserInboxFilter
	@ViewBuilder let actions: Actions
	var body: some View {
		VStack(spacing: 24) {
			VStack(spacing: 6) {
				Image(systemName: UserInboxIcon.symbol).font(.system(size: 34)).foregroundStyle(.quaternary)
				Text(empty ? (filter == .archived ? "Nothing archived" : "No messages") : "No message selected")
					.font(.title3).foregroundStyle(.tertiary)
			}
			actions
		}
		.padding(30)
		.frame(maxWidth: .infinity, maxHeight: .infinity)
	}
}

// MARK: - The list

private struct UserInboxList: View {
	@Bindable var model: UserInboxModel

	var body: some View {
		VStack(spacing: 0) {
			HStack(spacing: 10) {
				Picker("Show", selection: $model.filter) {
					Text("Inbox").tag(UserInboxFilter.inbox)
					Text("All").tag(UserInboxFilter.all)
					Text("Archived").tag(UserInboxFilter.archived)
				}
				.pickerStyle(.menu).labelsHidden().fixedSize()
				.accessibilityIdentifier("user-inbox-filter")
				Spacer(minLength: 4)
				Picker("Profile", selection: $model.profile) {
					Text("All Profiles").tag(String?.none)
					Divider()
					ForEach(model.store.profiles, id: \.path) { profile in
						Text(profile.name).tag(Optional(model.store.userInboxProfilePath(profile)))
					}
				}
				.labelsHidden().fixedSize()
				.accessibilityIdentifier("user-inbox-profile")
			}
			.padding(.horizontal, 12).padding(.vertical, 8)
			HStack {
				Text(summary).font(.callout).foregroundStyle(.secondary)
				Spacer()
				if model.filter != .inbox, model.archivedCount > 0 {
					Button("Delete All Archived…") { model.confirmDeleteArchived() }
						.controlSize(.small)
						.accessibilityIdentifier("user-inbox-delete-archived")
				}
			}
			.padding(.horizontal, 12).padding(.bottom, 6)
			Divider()
			List(selection: Binding(get: { model.selected }, set: { thread in Task { await model.select(thread) } })) {
				ForEach(model.rows, id: \.thread) { row in
					UserInboxRow(row: row, profile: model.profile == nil ? model.store.userInboxProfileName(row.profile) : nil)
						.tag(row.thread)
						.onAppear { if row.thread == model.rows.last?.thread { Task { await model.more() } } }
				}
			}
			.listStyle(.plain)
			.accessibilityIdentifier("user-inbox-list")
		}
	}

	private var summary: String {
		let unread = model.rows.filter(\.unread).count
		if unread > 0 { return "\(unread) unread" }
		return model.rows.count == 1 ? "1 conversation" : "\(model.rows.count) conversations"
	}
}

/// What a sender is, as a glyph: an agent, a subscription, the user, or Devora itself.
private struct SenderGlyph: View {
	let kind: UserInboxSenderKind
	private var symbol: String {
		switch kind {
		case .agent: "bubble.left"
		case .subscription: "dot.radiowaves.up.forward"
		case .user: "person.crop.circle"
		case .devora: "info.circle"
		}
	}
	var body: some View {
		Image(systemName: symbol)
		.foregroundStyle(.secondary)
		.accessibilityHidden(true)
	}
}

/// A question's or a suggestion's tag; an FYI goes untagged.
struct UserInboxKindTag: View {
	let kind: UserInboxMessageKind?
	var compact = true

	/// What the tag says, which VoiceOver reads too; nil for an FYI or the user's own message.
	static func title(_ kind: UserInboxMessageKind?) -> String? {
		switch kind {
		case .question: "Question"
		case .suggestion: "Suggestion"
		case .fyi, nil: nil
		}
	}

	var body: some View {
		if let title = Self.title(kind) {
			let (symbol, color): (String, Color) = kind == .suggestion ? ("lightbulb.fill", .purple) : ("questionmark.bubble.fill", .orange)
			Label(title, systemImage: symbol)
				.labelStyle(.titleAndIcon)
				.font(compact ? .caption.weight(.semibold) : .callout.weight(.semibold))
				.foregroundStyle(color)
				.padding(.horizontal, compact ? 5 : 7).padding(.vertical, compact ? 1 : 3)
				.background(color.opacity(0.14), in: .capsule)
				.fixedSize()
		}
	}
}

struct UserInboxRow: View {
	let row: UserInboxConversation
	/// The profile's tag, while the list shows every profile.
	let profile: String?

	var body: some View {
		HStack(alignment: .top, spacing: 8) {
			Circle().fill(row.unread ? Color.accentColor : .clear).frame(width: 8, height: 8).padding(.top, 5)
			VStack(alignment: .leading, spacing: 2) {
				HStack(spacing: 5) {
					SenderGlyph(kind: row.senderKind).imageScale(.small)
					Text(Self.sender(row)).fontWeight(row.unread ? .bold : .regular)
					if let profile {
						Text(profile).font(.caption).foregroundStyle(.secondary)
							.padding(.horizontal, 5).padding(.vertical, 1)
							.overlay(Capsule().stroke(.separator))
					}
					if row.archived {
						Image(systemName: "archivebox").imageScale(.small).foregroundStyle(.secondary).help("Archived")
					}
					Spacer()
					Text(UserInboxTime.text(row.latestAtMs)).font(.callout).foregroundStyle(.secondary)
				}
				HStack(spacing: 6) {
					UserInboxKindTag(kind: row.kind)
					Text(row.subject).fontWeight(row.unread ? .bold : .regular).lineLimit(1)
				}
				Text(Self.preview(row)).font(.callout)
					.foregroundStyle(.secondary).lineLimit(2)
			}
		}
		.padding(.vertical, 4)
		.accessibilityElement(children: .ignore)
		.accessibilityLabel(Self.label(row))
		.accessibilityIdentifier("user-inbox-row-\(row.thread)")
	}

	/// The latest message as one line: an agent's or the user's without its Markdown, a subscription's as it came.
	static func preview(_ row: UserInboxConversation) -> String {
		let text = row.senderKind == .subscription ? row.preview : MarkdownText.plain(row.preview)
		return text.replacingOccurrences(of: "\n", with: " ")
	}

	/// Who the row is from: the latest message's sender, or, when that's the user, "You", or "To" the agent of a
	/// conversation the user started.
	static func sender(_ row: UserInboxConversation) -> String {
		guard row.senderKind == .user else { return row.sender }
		return row.recipient.map { "To \($0)" } ?? "You"
	}

	/// What VoiceOver reads for a row: who, its tag (a question or a suggestion), the subject, and whether it's unread.
	static func label(_ row: UserInboxConversation) -> String {
		[sender(row), UserInboxKindTag.title(row.kind), row.subject, row.unread ? "unread" : nil]
			.compactMap { $0 }.joined(separator: ", ")
	}
}

// MARK: - The conversation

private struct UserInboxConversationView: View {
	@Bindable var model: UserInboxModel
	/// Not a `ScrollViewReader`: a conversation is opened by a scroll asked for in the same update that brings its messages,
	/// and `scrollTo` there acts on the scroll view before it has grown to hold them, so in a tall window it was mostly
	/// lost and the conversation stayed at its start. This is state, which the scroll view applies once laid out.
	@State private var position = ScrollPosition(idType: Int64.self)

	var body: some View {
		VStack(spacing: 0) {
			HStack(spacing: 4) {
				action("trash", "Delete", id: "user-inbox-delete") { model.confirmDelete() }
				let archived = model.selectedConversation?.archived == true
				action(archived ? "tray.and.arrow.up" : "archivebox", archived ? "Move to Inbox" : "Archive", id: "user-inbox-archive") {
					Task { await model.setArchived(!archived) }
				}
				action("envelope.badge", "Mark as Unread", id: "user-inbox-mark-unread") { Task { await model.markRead(false) } }
					// A conversation the user started has nothing to mark until its agent writes.
					.disabled(!model.canMarkUnread)
				Spacer()
			}
			.padding(.horizontal, 10).frame(height: 40)
			Divider()
			ScrollView {
				VStack(alignment: .leading, spacing: 10) {
					header
					Divider()
					ForEach(model.messages, id: \.id) { message in
						if message.id == model.newFrom {
							NewDivider()
								.onGeometryChange(for: Bool.self) { proxy in
									proxy.bounds(of: .scrollView)?.intersects(CGRect(origin: .zero, size: proxy.size)) ?? false
								} action: { model.dividerVisible = $0 }
								.onDisappear { model.dividerVisible = nil }
						}
						UserInboxMessageView(
							message: message,
							markNew: model.canMarkNew(from: message.id) ? { Task { await model.markNew(from: message.id) } } : nil
						)
						.onGeometryChange(for: CGFloat.self) { $0.frame(in: .scrollView).minY } action: { top in
							if message.id == model.scrollRequest?.id { model.scrolledMessageTop = top }
						}
						.id(message.id)
					}
				}
				.scrollTargetLayout()
				.padding(20)
				.frame(maxWidth: .infinity, alignment: .leading)
			}
			.scrollPosition($position)
			.onScrollGeometryChange(for: Bool.self) { $0.contentOffset.y <= 1 - $0.contentInsets.top } action: { _, atStart in
				model.atStart = atStart
			}
			.onScrollGeometryChange(for: Bool.self) { $0.contentOffset.y + $0.containerSize.height >= $0.contentSize.height - 1 } action: {
				_, atEnd in model.atEnd = atEnd
			}
			// Initial too: the open's request can come before this view does, when the core answers before SwiftUI
			// builds it, and a change alone would never see it. One already made (an earlier open's) isn't made again.
			.onChange(of: model.scrollRequest, initial: true) { _, request in
				guard let request, model.scrolled?.request != request else { return }
				if let id = request.id {
					position.scrollTo(id: id, anchor: request.top ? .top : .bottom)
				} else {
					position.scrollTo(edge: .top)
				}
				model.didScroll(request)
			}
			if let refusal = model.replyRefusal {
				Text(refusal).font(.callout).foregroundStyle(.red)
					.frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 12).padding(.vertical, 6)
					.accessibilityIdentifier("user-inbox-reply-refusal")
			}
			if let agent = model.replyTo {
				HStack(alignment: .bottom, spacing: 8) {
					MessageComposer(
						text: Binding(get: { model.draft }, set: { model.draft = $0 }),
						draftKey: { model.selected.map { "inbox-reply:\($0)" } }, completion: { model.replyCompletion },
						settings: { model.composerSettings }, onSend: { Task { await model.send() } },
						identifier: "user-inbox-reply", label: "Reply to \(agent)", focus: model.composer,
						editorHeight: .init(min: 58, ideal: 70, max: 160))
					Button("Send") { Task { await model.send() } }
						.disabled(!model.canSend)
						.accessibilityIdentifier("user-inbox-send")
				}
				.padding(10)
			} else if let subscription = runningSubscription {
				Divider()
				UserSubscriptionFooter(model: model.subscriptions, subscription: subscription)
			}
		}
	}

	/// The subscription a subscription's conversation comes from, while it still runs.
	private var runningSubscription: InboxSubscription? {
		guard let first = model.messages.first(where: { $0.senderKind == .subscription }) else { return nil }
		return model.subscriptions.subscription(sentAs: first.sender)
	}

	/// What the header calls a sender besides its name; Devora's name says it all.
	private static let senderLabel: [UserInboxSenderKind: String] = [.agent: "agent", .subscription: "your subscription"]

	@ViewBuilder private var header: some View {
		if let conversation = model.selectedConversation {
			HStack(alignment: .firstTextBaseline, spacing: 10) {
				Text(conversation.subject).font(.title2.bold()).textSelection(.enabled)
				UserInboxKindTag(kind: conversation.kind, compact: false)
			}
			HStack(spacing: 6) {
				if let first = model.messages.first, first.senderKind == .user, let agent = first.recipient {
					// One the user started: its agent's name alone.
					SenderGlyph(kind: .agent)
					Text(agent).fontWeight(.semibold)
				} else if let first = model.messages.first(where: { $0.senderKind != .user }) {
					SenderGlyph(kind: first.senderKind)
					Text(first.sender).fontWeight(.semibold)
					if let label = Self.senderLabel[first.senderKind] { Text(label).font(.callout).foregroundStyle(.secondary) }
				}
				Spacer()
				Text(model.messages.count == 1 ? "1 message" : "\(model.messages.count) messages").font(.callout).foregroundStyle(.secondary)
			}
		}
	}

	private func action(_ symbol: String, _ label: String, id: String, _ perform: @escaping () -> Void) -> some View {
		Button(action: perform) { Label(label, systemImage: symbol) }
			.labelStyle(.titleAndIcon)
			.buttonStyle(.bordered)
			.help(label)
			.accessibilityIdentifier(id)
	}
}

/// Where the messages that came while the conversation was open begin.
private struct NewDivider: View {
	var body: some View {
		HStack(spacing: 8) {
			Rectangle().fill(Color.accentColor).frame(height: 1)
			Text("New").font(.caption.weight(.semibold)).foregroundStyle(Color.accentColor)
			Rectangle().fill(Color.accentColor).frame(height: 1)
		}
		.accessibilityElement(children: .ignore)
		.accessibilityLabel("New messages")
		.accessibilityIdentifier("user-inbox-new-divider")
	}
}

private struct UserInboxMessageView: View {
	let message: UserInboxMessage
	/// Mark "New" from Here, nil when there's nothing to mark from this message on (only the user's own messages).
	let markNew: (() -> Void)?
	@State private var hovering = false

	var body: some View {
		let mine = message.senderKind == .user
		VStack(alignment: .leading, spacing: 6) {
			HStack(spacing: 6) {
				SenderGlyph(kind: message.senderKind)
				Text(mine ? "You" : message.sender).fontWeight(.semibold)
				Spacer()
				// Only while the pointer is over the message, as macOS shows a row's actions. It is a menu button rather than a
				// context menu, so a right-click on the text keeps macOS's own text menu.
				Menu {
					Button("Mark \u{201C}New\u{201D} from Here") { markNew?() }
						.disabled(markNew == nil)
						.accessibilityIdentifier("user-inbox-mark-new")
				} label: {
					Image(systemName: "ellipsis")
				}
				.menuStyle(.button)
				.buttonStyle(.borderless)
				.menuIndicator(.hidden)
				.fixedSize()
				.help("More")
				.accessibilityLabel("More")
				.accessibilityIdentifier("user-inbox-message-more-\(message.id)")
				.opacity(hovering ? 1 : 0)
				Text(UserInboxTime.full(message.createdAtMs)).font(.callout).foregroundStyle(.secondary)
			}
			Group {
				// A subscription's lines are a program's output, drawn as they came with their web links; what an agent or the user
				// writes is Markdown.
				if message.senderKind == .subscription {
					LinkedText(message.body)
				} else {
					MarkdownText(message.body)
				}
			}
			.textSelection(.enabled)
		}
		.padding(12)
		.frame(maxWidth: .infinity, alignment: .leading)
		.background(mine ? AnyShapeStyle(Color.accentColor.opacity(0.10)) : AnyShapeStyle(.quaternary.opacity(0.35)), in: .rect(cornerRadius: 8))
		.onHover { hovering = $0 }
		// SwiftUI leaves the hidden "⋯" out of accessibility, so VoiceOver has the item as the message's own action.
		.accessibilityActions {
			if let markNew { Button("Mark \u{201C}New\u{201D} from Here", action: markNew) }
		}
	}
}

/// The toolbar's inbox button: opens or activates the inbox tab, with the unread count; disabled, saying why, when the
/// inbox couldn't be opened.
struct UserInboxButton: View {
	let status: UserInboxStatus
	let open: () -> Void

	var body: some View {
		Button(action: open) {
			Image(systemName: UserInboxIcon.symbol)
				.overlay(alignment: .topTrailing) {
					if status.unread > 0 {
						Text("\(status.unread)")
							.font(.system(size: 9, weight: .bold)).monospacedDigit()
							.foregroundStyle(.white)
							.padding(.horizontal, 4).frame(minWidth: 14, minHeight: 14)
							.background(Color.accentColor, in: .capsule)
							.fixedSize()
							.offset(x: 10, y: -7)
							.accessibilityHidden(true)
					}
				}
		}
		.disabled(isUnavailable)
		.help(Self.tooltip(status))
		.accessibilityLabel(Self.label(status))
		.accessibilityIdentifier("user-inbox-button")
	}

	private var isUnavailable: Bool { if case .unavailable = status { true } else { false } }

	static func tooltip(_ status: UserInboxStatus) -> String {
		switch status {
		case .unavailable(let reason): "The inbox isn't available: \(reason)"
		case .counts(let counts) where counts.unread > 0: "Inbox: \(counts.unread) unread"
		default: "Inbox"
		}
	}

	static func label(_ status: UserInboxStatus) -> String {
		status.unread > 0 ? "Inbox, \(status.unread) unread" : "Inbox"
	}
}
