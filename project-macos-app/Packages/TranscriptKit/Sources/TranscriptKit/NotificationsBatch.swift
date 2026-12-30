import SwiftUI

/// A batch of notifications Devora delivered to the agent, as its row's detail carries it (`SystemKind.notifications`):
/// the events in the order they came, whether some may repeat an earlier batch, and how many more the batch left in the
/// queue, having reached its limit. An event's text is whatever its source wrote, so it is drawn as it is, never as
/// Markdown, and a pointer is no link.
///
/// The row's text for the bridge and for Copy is the core's, the whole batch, whichever way the row shows; a batch
/// whose detail doesn't say what it held shows as that text, like any system row.
struct NotificationsBatch: Equatable {
	struct Event: Equatable {
		let subject: String
		let line: String
		/// Where the full text is (a command, a URL), if anywhere.
		let pointer: String?
	}

	let events: [Event]
	let resent: Bool
	let waiting: Int

	/// None for another kind of row, and for a batch whose detail doesn't say what it held, which then shows as its text.
	init?(_ content: TranscriptContent) {
		guard case .system(.notifications, _, let detailJson) = content,
			let detail = try? JSONSerialization.jsonObject(with: Data(detailJson.utf8)) as? [String: Any],
			let listed = detail["events"] as? [[String: Any]]
		else { return nil }
		let events = listed.compactMap { event -> Event? in
			guard let subject = event["subject"] as? String, let line = event["line"] as? String else { return nil }
			return Event(subject: subject, line: line, pointer: event["pointer"] as? String)
		}
		guard !events.isEmpty, events.count == listed.count else { return nil }
		self.events = events
		resent = detail["resent"] as? Bool == true
		waiting = detail["waiting"] as? Int ?? 0
	}

	/// "3 notifications", and that they were sent before, when they may have been.
	var title: String {
		(events.count == 1 ? "1 notification" : "\(events.count) notifications") + (resent ? ", resent" : "")
	}

	/// The events under what each is about, subjects in the order they first appear.
	var groups: [(subject: String, events: [Event])] {
		var groups: [(subject: String, events: [Event])] = []
		for event in events {
			if let index = groups.firstIndex(where: { $0.subject == event.subject }) {
				groups[index].events.append(event)
			} else {
				groups.append((event.subject, [event]))
			}
		}
		return groups
	}

	/// What the collapsed row says the batch is about: its subjects, each with how many events it has when more than one.
	var subjects: String {
		groups.map { $0.events.count == 1 ? $0.subject : "\($0.subject) (\($0.events.count))" }.joined(separator: ", ")
	}

	/// What a batch at its limit left behind.
	var waitingNote: String? {
		switch waiting {
		case ...0: nil
		case 1: "1 more waits in the queue"
		default: "\(waiting) more wait in the queue"
		}
	}

	/// The open row's text, for VoiceOver: each subject, then its events.
	var spoken: String {
		(groups.map { group in ([group.subject] + group.events.map(\.line)).joined(separator: "\n") } + [waitingNote].compactMap { $0 })
			.joined(separator: "\n\n")
	}
}

/// The open batch: each subject over its events, an event's pointer small under its line.
struct NotificationsListing: View {
	let batch: NotificationsBatch
	@Environment(\.transcriptTheme) private var theme

	var body: some View {
		VStack(alignment: .leading, spacing: 8) {
			ForEach(Array(batch.groups.enumerated()), id: \.offset) { _, group in
				VStack(alignment: .leading, spacing: 3) {
					Text(verbatim: group.subject).font(.callout.weight(.semibold)).foregroundStyle(theme.text)
					ForEach(Array(group.events.enumerated()), id: \.offset) { _, event in
						HStack(alignment: .firstTextBaseline, spacing: 6) {
							Text(verbatim: "•").foregroundStyle(theme.secondary)
							VStack(alignment: .leading, spacing: 1) {
								Text(verbatim: event.line).font(.callout).foregroundStyle(theme.text)
								if let pointer = event.pointer {
									Text(verbatim: pointer).font(.system(.caption, design: .monospaced)).foregroundStyle(theme.secondary)
								}
							}
						}
					}
				}
			}
			if let note = batch.waitingNote { Text(note).font(.caption).foregroundStyle(theme.secondary) }
		}
		.fixedSize(horizontal: false, vertical: true)
	}
}
