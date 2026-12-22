import CoreBindings
import Store
import SwiftUI

/// The Workspace Hub's page: the header, the list of the shown kind beside its focused row's details, and the key hints.
///
/// The header, the filter and the hints draw at once; the list shows a placeholder until its kind is listed, and each workspace status as it arrives.
struct WorkspaceHubView: View {
	@Bindable var model: WorkspaceHubModel
	nonisolated static let coordinateSpace = "workspace-hub"

	var body: some View {
		page
			.overlay {
				if let menu = model.openMenu, let trigger = model.menuTriggers[menu] {
					ZStack(alignment: .topLeading) {
						// A click anywhere outside the panel closes it, as Ember's outside click does.
						Color.clear
							.contentShape(.rect)
							.onClick { model.closeMenu() }
						// Right-aligned with its trigger, just below it.
						DropdownPanel(items: model.menuItems(menu), close: model.closeMenu)
							.accessibilityElement(children: .contain)
							.accessibilityIdentifier("hub-dropdown-\(menu.rawValue)")
							.frame(width: trigger.maxX, alignment: .trailing)
							.padding(.top, trigger.maxY + 6)
					}
				}
			}
			.coordinateSpace(.named(Self.coordinateSpace))
	}

	private var page: some View {
		VStack(spacing: 0) {
			HubHeader(model: model)
			Divider()
			if let welcome = model.welcome {
				WelcomeCard(form: welcome)
				Divider()
				KeyHintBar(hints: [("Tab", "next field"), ("Enter", "create profile")])
					.accessibilityIdentifier("hub-hint-bar")
			} else {
				HSplitView {
					HubListPanel(model: model)
						.frame(minWidth: 280, idealWidth: 340, maxWidth: 480)
					Group {
						switch model.kind {
						case .agents: AgentDetailPanel(section: model.agents)
						case .workspaces: WorkspaceDetailPanel(section: model.workspaces)
						}
					}
					.frame(minWidth: 360, maxWidth: .infinity)
				}
				Divider()
				KeyHintBar(hints: model.hints)
					.accessibilityIdentifier("hub-hint-bar")
			}
		}
		.background(.windowBackground)
		.overlay(alignment: .bottom) {
			if let toast = model.toast {
				ToastCapsule(text: toast, identifier: "hub-toast")
			}
		}
		.animation(.easeInOut(duration: 0.2), value: model.toast)
	}
}

private struct HubHeader: View {
	let model: WorkspaceHubModel

	var body: some View {
		let store = model.store
		HStack {
			Text("Devora").font(.title2.weight(.semibold))
			Spacer()
			if !store.profiles.isEmpty {
				MenuTrigger(menu: .profiles, model: model) {
					HStack(spacing: 6) {
						Text(store.profiles.first { $0.path == store.selectedProfilePath }?.name ?? "Profiles")
						Image(systemName: "chevron.down").font(.caption2.weight(.semibold))
					}
				}
				.help("Profile")
				.accessibilityIdentifier("hub-profile-dropdown")
				// Shown with the profiles only, so the first-run welcome can't skip creating one.
				Button { model.openSettings(.list) } label: {
					Image(systemName: "gearshape").frame(minHeight: headerButtonHeight)
				}
				.buttonStyle(.bordered)
				.fixedSize()
				.help("Settings")
				.accessibilityLabel("Settings")
				.accessibilityIdentifier("hub-settings")
			}
		}
		.padding(.horizontal, 16)
		.padding(.vertical, 10)
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier("hub-header")
	}
}

/// The header's buttons share one height, so they line up.
private let headerButtonHeight: CGFloat = 18

/// A header button that toggles its dropdown, and reports where it is drawn so the panel opens under it.
private struct MenuTrigger<Label: View>: View {
	let menu: HubMenu
	let model: WorkspaceHubModel
	@ViewBuilder let label: Label

	var body: some View {
		Button { model.toggleMenu(menu) } label: {
			label.frame(minHeight: headerButtonHeight)
		}
		.buttonStyle(.bordered)
		.fixedSize()
		.onGeometryChange(for: CGRect.self) { $0.frame(in: .named(WorkspaceHubView.coordinateSpace)) } action: {
			model.menuTriggers[menu] = $0
		}
	}
}

/// The filter, the kind (the agents set apart from the workspace categories, which are no status of theirs), the "New" button, and the shown kind's list.
private struct HubListPanel: View {
	@Bindable var model: WorkspaceHubModel
	@FocusState private var filterFocused: Bool

	var body: some View {
		VStack(spacing: 0) {
			VStack(spacing: 8) {
				TextField("Filter…", text: $model.filter)
					.textFieldStyle(.roundedBorder)
					.focused($filterFocused)
					.accessibilityIdentifier("hub-filter")
				HStack {
					Toggle("Agents", isOn: Binding(get: { model.kind == .agents }, set: { model.show($0 ? .agents : .workspaces) }))
						.toggleStyle(.button)
						.accessibilityIdentifier("hub-agents")
					// Toggles rather than a segmented picker, so that none is on while the agents are shown: a picker's selection must be one of its tags.
					ControlGroup {
						ForEach(HubCategory.allCases, id: \.self) { category in
							Toggle(category.label, isOn: Binding(
								get: { model.kind == .workspaces && model.workspaces.category == category },
								set: { if $0 { model.show(category) } }
							))
						}
					}
					.toggleStyle(.button)
					.fixedSize()
					.accessibilityIdentifier("hub-category")
					switch model.kind {
					case .agents:
						Button("+ New Agent", action: model.agents.create)
							.accessibilityIdentifier("hub-new-agent")
					case .workspaces:
						Button("+ New Task", action: model.workspaces.create)
							.accessibilityIdentifier("hub-new-task")
					}
				}
			}
			.padding(12)
			Divider()
			switch model.kind {
			case .agents: AgentList(section: model.agents)
			case .workspaces: WorkspaceList(section: model.workspaces)
			}
		}
		.syncedFocus(Bindable(model).filterFocused, $filterFocused)
	}
}

private struct WorkspaceList: View {
	let section: WorkspacesSection

	var body: some View {
		let items = section.items
		if !section.loaded {
			HubPlaceholder(text: "Loading workspaces...")
		} else if items.isEmpty {
			HubPlaceholder(text: "No workspaces found")
		} else {
			let focusedPath = section.focused?.path
			CursorScrollView(focused: focusedPath) {
				LazyVStack(spacing: 2) {
					ForEach(items, id: \.path) { workspace in
						WorkspaceRow(
							workspace: workspace, dot: workspace.dot(status: section.status(of: workspace)),
							isDeleting: section.isDeleting(workspace), isFocused: workspace.path == focusedPath
						)
						.id(workspace.path)
						.onPress { section.select(workspace) }
					}
				}
				.padding(6)
			}
		}
	}

}

/// What a list shows while it loads, or when nothing matches.
struct HubPlaceholder: View {
	let text: String

	var body: some View {
		Text(text)
			.foregroundStyle(.secondary)
			.frame(maxWidth: .infinity, maxHeight: .infinity)
	}
}

private struct WorkspaceRow: View {
	let workspace: Workspace
	let dot: StatusDot
	let isDeleting: Bool
	let isFocused: Bool

	var body: some View {
		HStack(spacing: 8) {
			if isDeleting {
				ProgressView().controlSize(.mini).frame(width: 8, height: 8)
			} else {
				StatusDotView(dot: dot)
			}
			Text(workspace.hasTask ? workspace.title : "(inactive)")
				.foregroundStyle(workspace.hasTask && !isDeleting ? .primary : .secondary)
				.lineLimit(1)
			Spacer(minLength: 8)
			if isDeleting {
				Text("Deleting…").foregroundStyle(.secondary)
			}
			Text(workspace.id)
				.font(.caption.monospaced())
				.foregroundStyle(.secondary)
		}
		.padding(.horizontal, 10)
		.padding(.vertical, 6)
		.background(isFocused ? AnyShapeStyle(.selection) : AnyShapeStyle(.clear), in: .rect(cornerRadius: 6))
		.contentShape(.rect)
	}
}

struct StatusDotView: View {
	let dot: StatusDot

	var body: some View {
		Circle()
			.fill(color)
			.frame(width: 8, height: 8)
			.help(dot.rawValue)
	}

	private var color: Color {
		switch dot {
		case .clean: .green
		case .modified: .orange
		case .pending: .secondary.opacity(0.5)
		case .error: .red
		}
	}
}

private struct WorkspaceDetailPanel: View {
	let section: WorkspacesSection

	var body: some View {
		if section.loaded, let workspace = section.focused {
			ScrollView {
				WorkspaceDetail(workspace: workspace, status: section.status(of: workspace), section: section)
				.padding(20)
				.frame(maxWidth: .infinity, alignment: .leading)
			}
		} else {
			Color.clear
		}
	}
}

private struct WorkspaceDetail: View {
	let workspace: Workspace
	let status: WorkspaceStatus?
	let section: WorkspacesSection

	var body: some View {
		VStack(alignment: .leading, spacing: 14) {
			Text(workspace.hasTask ? workspace.title : workspace.id)
				.font(.title2.weight(.semibold))
				.foregroundStyle(workspace.hasTask ? .primary : .secondary)
				.textSelection(.enabled)
			HStack(spacing: 10) {
				Text(workspace.id).font(.callout.monospaced()).foregroundStyle(.secondary)
				Text(workspace.repos.count == 1 ? "1 repo" : "\(workspace.repos.count) repos").foregroundStyle(.secondary)
				summary
			}
			if let error = status?.error {
				Text(error)
					.font(.callout.monospaced())
					.foregroundStyle(.red)
					.textSelection(.enabled)
					.padding(10)
					.frame(maxWidth: .infinity, alignment: .leading)
					.background(.red.opacity(0.08), in: .rect(cornerRadius: 6))
			}
			HStack(spacing: 8) {
				Button("Open") { section.openWorkspace(workspace) }
					.buttonStyle(.borderedProminent)
					.disabled(section.isDeleting(workspace))
				if workspace.active {
					Button("Duplicate") { section.newTask(workspace) }
					Button("Add Repo") { section.addRepo(workspace) }
					Button("Remove Task") { section.removeTask(workspace) }
				} else if section.isDeleting(workspace) {
					ProgressView().controlSize(.small)
					Text("Deleting…").foregroundStyle(.secondary)
				} else {
					Button("Delete") { section.deleteWorkspace(workspace) }
				}
			}
			if status?.error == nil {
				RepoTable(names: workspace.repos, statuses: status?.repos)
			}
		}
	}

	@ViewBuilder private var summary: some View {
		if status?.error != nil {
			Badge(text: "error", color: .red)
		} else if !workspace.hasTask {
			Badge(text: "inactive", color: .secondary)
		} else if let status {
			if status.hasChanges {
				Text([status.modified > 0 ? "\(status.modified) modified" : nil, status.untracked > 0 ? "\(status.untracked) untracked" : nil]
					.compactMap(\.self).joined(separator: ", "))
					.foregroundStyle(.orange)
			} else {
				Text("all clean").foregroundStyle(.green)
			}
		}
	}
}

/// The workspace's repos with their branch and changes; until the statuses arrive, each repo is pending.
private struct RepoTable: View {
	let names: [String]
	let statuses: [RepoStatus]?

	var body: some View {
		Grid(alignment: .leading, horizontalSpacing: 24, verticalSpacing: 8) {
			GridRow {
				Text("Repo")
				Text("Branch")
				Text("Status")
			}
			.font(.caption.weight(.semibold))
			.foregroundStyle(.secondary)
			Divider()
			if let statuses {
				ForEach(statuses, id: \.name) { repo in
					GridRow {
						Text(repo.name)
						Text(repo.branch)
							.font(.body.monospaced())
							.italic(repo.isDetached)
							.foregroundStyle(repo.isDetached ? .secondary : .primary)
							.help(repo.isDetached ? "Detached HEAD" : "")
						HStack(spacing: 6) {
							if repo.modified == 0 && repo.untracked == 0 {
								Badge(text: "✓ clean", color: .green)
							}
							if repo.modified > 0 { Badge(text: "~\(repo.modified) modified", color: .orange) }
							if repo.untracked > 0 { Badge(text: "+\(repo.untracked) untracked", color: .blue) }
						}
					}
				}
			} else {
				ForEach(names, id: \.self) { name in
					GridRow {
						Text(name)
						Text("—").foregroundStyle(.secondary)
						Badge(text: "pending", color: .secondary)
					}
				}
			}
		}
	}
}

struct Badge: View {
	let text: String
	let color: Color

	var body: some View {
		Text(text)
			.font(.caption)
			.padding(.horizontal, 6)
			.padding(.vertical, 2)
			.foregroundStyle(color)
			.background(color.opacity(0.12), in: .capsule)
	}
}

/// The key hints along the bottom of a page, as Ember's `KeyboardHintBar`.
struct KeyHintBar: View {
	let hints: [(keys: String, description: String)]

	var body: some View {
		HStack(spacing: 14) {
			ForEach(hints, id: \.keys) { hint in
				HStack(spacing: 4) {
					KeyCap(hint.keys)
					Text(hint.description).foregroundStyle(.secondary)
				}
			}
			Spacer(minLength: 0)
		}
		.font(.caption)
		.padding(.horizontal, 16)
		.padding(.vertical, 8)
		.background(.bar)
	}
}

struct KeyCap: View {
	let keys: String

	init(_ keys: String) {
		self.keys = keys
	}

	var body: some View {
		Text(keys)
			.font(.caption.monospaced())
			.padding(.horizontal, 5)
			.padding(.vertical, 1)
			.background(.quaternary, in: .rect(cornerRadius: 4))
	}
}
