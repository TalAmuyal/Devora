import CoreBindings
import Store
import SwiftUI

/// The Workspace Hub's list while it shows the agents.
struct AgentList: View {
	let section: AgentsSection

	var body: some View {
		let items = section.items
		if !section.loaded {
			HubPlaceholder(text: "Loading agents...")
		} else if section.store.selectedProfilePath == nil {
			HubPlaceholder(text: "Select a profile to create agents.")
		} else if items.isEmpty {
			HubPlaceholder(text: section.filter.isEmpty ? "No agents yet — press n to create one." : "No agents found")
		} else {
			let focused = section.focused?.name
			let statuses = section.statuses()
			CursorScrollView(focused: focused) {
				LazyVStack(spacing: 2) {
					ForEach(items, id: \.name) { space in
						AgentRow(space: space, status: statuses[space.name], isFocused: space.name == focused)
							.id(space.name)
							.onPress { section.select(space) }
					}
				}
				.padding(6)
			}
			.accessibilityIdentifier("hub-agent-list")
		}
	}
}

/// An agent's row: the status its tab shows while it is open (ADR-012), in a column of its own so that the names line up, then its name and role.
private struct AgentRow: View {
	let space: AgentSpace
	let status: AgentStatus?
	let isFocused: Bool

	var body: some View {
		HStack(spacing: 8) {
			Color.clear
				.frame(width: 20, height: 1)
				.overlay { if let status { AgentStatusEmoji(status: status) } }
			Text(space.name).lineLimit(1)
			Spacer(minLength: 8)
			Text(space.error == nil ? space.role ?? "" : "invalid")
				.font(.caption)
				.foregroundStyle(space.error == nil ? Color.secondary : .red)
				.lineLimit(1)
		}
		.padding(.horizontal, 10)
		.padding(.vertical, 6)
		.background(isFocused ? AnyShapeStyle(.selection) : AnyShapeStyle(.clear), in: .rect(cornerRadius: 6))
		.contentShape(.rect)
	}
}

/// The focused agent's details, beside the list.
struct AgentDetailPanel: View {
	let section: AgentsSection

	var body: some View {
		if section.loaded, let space = section.focused {
			ScrollView {
				VStack(alignment: .leading, spacing: 14) {
					Text(space.name).font(.title2.weight(.semibold)).textSelection(.enabled)
					if let role = space.role { Text(role).foregroundStyle(.secondary) }
					Text(space.path).font(.callout.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
					if let error = space.error {
						Text(error).font(.callout.monospaced()).foregroundStyle(.red).textSelection(.enabled)
					} else if let profile = section.store.selectedProfilePath {
						AgentInboxLine(store: section.store, profile: profile, name: space.name)
					}
					HStack(spacing: 8) {
						if space.error == nil {
							Button("Open") { section.open(space) }
								.buttonStyle(.borderedProminent)
						}
						Button("Delete", role: .destructive) { section.delete(space) }
					}
				}
				.padding(20)
				.frame(maxWidth: .infinity, alignment: .leading)
			}
		} else {
			Color.clear
		}
	}
}

/// What an agent's subscriptions and queue come to, in the detail: the core's line, in orange when some ask for the
/// user. Read once when the agent is shown, which also keeps it fresh from then on (`ChatEvent::Inbox`).
private struct AgentInboxLine: View {
	let store: Store
	let profile: String
	let name: String

	var body: some View {
		Group {
			if let summary = store.inboxSummary(profile: profile, name: name), let line = try? inboxSummaryLine(summary: summary) {
				Label(line, systemImage: "tray.full")
					.foregroundStyle(summary.attention > 0 ? AnyShapeStyle(.orange) : AnyShapeStyle(.secondary))
					.accessibilityIdentifier("hub-agent-inbox")
			}
		}
		// Display only, so a view's task: a skipped change leaves the line stale until the hub shows the row again.
		.task(id: name) { _ = await store.agentInbox(profile: profile, name: name) }
	}
}
