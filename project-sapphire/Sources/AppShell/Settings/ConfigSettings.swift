import CoreBindings
import Store
import SwiftUI

/// A setting of a config card, Ember's `ConfigFieldSpec`: its key in the core's `CONFIG_FIELDS`, and the control that edits it.
struct ConfigField {
	enum Kind {
		/// [Set | Default]: Set reveals a text input, whose value's surrounding whitespace is trimmed, or kept for a `fragment`, which is concatenated verbatim onto other text.
		case text(placeholder: String, whitespace: Whitespace)
		/// [On | Off | Default].
		case bool
		/// One segment per option.
		case choice([Option])
	}

	/// An option of a `choice`: a stored value, or nil for "Default", which removes the key.
	struct Option: Hashable {
		var label: String
		var value: String?
	}

	var key: String
	var label: String
	/// A muted line under the label.
	var hint: String?
	var kind: Kind
	/// Whether "Default" shows the inherited value; off for a key with a tier the Settings Hub can't see (`pr.auto-merge`'s per-repo override).
	var showsInherited = true
	/// A caveat always shown under the control.
	var note: String?
	/// What is wrong with the setting's value as it resolves at this scope, shown under the control; nil when nothing is.
	var problem: (@Sendable (String) -> String?)?
	/// Shown only while the task tracker resolves to Asana, which a profile may inherit.
	var needsAsana = false

	static func text(_ key: String, _ label: String, hint: String? = nil, placeholder: String = "") -> ConfigField {
		ConfigField(key: key, label: label, hint: hint, kind: .text(placeholder: placeholder, whitespace: .trim))
	}
}

/// How a text input's surrounding whitespace is stored, Ember's `WhitespaceHandling`.
enum Whitespace {
	case trim
	/// For a fragment concatenated verbatim onto other text, such as a PR title prefix.
	case keep

	/// The text as it would be stored, or `""` when it is blank, whitespace-only included.
	func normalize(_ raw: String) -> String {
		if raw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return "" }
		return self == .trim ? raw.trimmingCharacters(in: .whitespacesAndNewlines) : raw
	}
}

/// A card of settings in the Settings Hub, at either scope.
struct ConfigCard {
	var title: String
	var section = SettingsSection.general
	/// The app's, not a profile's (the core's `user_defaults_only`): every profile shows and edits the User Defaults' own.
	var isAppWide = false
	/// What holds for the whole card, shown above its fields.
	var note: String?
	var fields: [ConfigField]

	static let terminal = ConfigCard(title: "Terminal & session", fields: [
		.text("terminal.default-app", "Default app", hint: "launched per session", placeholder: "e.g. nvim (blank = bare shell)"),
		ConfigField(key: "terminal.git-shortcuts", label: "Git shortcuts", hint: "gst, gd, gri…", kind: .bool),
		.text("prepare-command", "Prepare command", hint: "runs after worktree add", placeholder: "e.g. mise install"),
	])

	static let pullRequests = ConfigCard(title: "Pull requests", fields: [
		ConfigField(
			key: "pr.auto-merge", label: "Auto-merge", hint: "debi pr submit", kind: .bool, showsInherited: false,
			note: "Per-repo overrides via `debi pr auto-merge` still apply."),
		ConfigField(
			key: "pr.title-prefix", label: "Title prefix", hint: "prepended as-is",
			kind: .text(placeholder: "e.g. \"[ENG] \" (include any trailing space)", whitespace: .keep)),
		.text("feature.branch-prefix", "Branch prefix", hint: "feature-branch name", placeholder: "feature"),
	])

	static let taskTracker = ConfigCard(title: "Task tracker", fields: [
		ConfigField(key: "task-tracker.provider", label: "Provider", kind: .choice([
			.init(label: "Inherit", value: nil), .init(label: "None", value: ""), .init(label: "Asana", value: "asana"),
		])),
		asana(.text("task-tracker.asana.workspace-id", "Workspace ID")),
		asana(.text("task-tracker.asana.project-id", "Project ID")),
		asana(.text("task-tracker.asana.cli-tag", "CLI tag")),
		asana(.text("task-tracker.asana.section-id", "Section ID", hint: "optional")),
	])

	static let appearance = ConfigCard(title: "Appearance", section: .lookAndFeel, isAppWide: true, fields: [
		ConfigField(
			key: "appearance", label: "Appearance", hint: "Automatic follows the system",
			kind: .choice([.init(label: "Automatic", value: nil), .init(label: "Light", value: "light"), .init(label: "Dark", value: "dark")]),
			showsInherited: false),
		ConfigField(
			key: "terminal.palette", label: "Terminal colors", hint: "light and dark follow Appearance",
			kind: .choice([.init(label: "Selenized", value: nil), .init(label: "Catppuccin", value: "catppuccin"), .init(label: "Gruvbox", value: "gruvbox")]),
			showsInherited: false),
	])

	static let agentChat = ConfigCard(title: "Agent chat", fields: [
		ConfigField(key: "agent.enter-sends", label: "Enter sends", hint: "Shift+Enter always inserts a newline", kind: .bool),
		ConfigField(
			key: "agent.prompt-editor", label: "Prompt editor", hint: "Plain unless set",
			kind: .choice([
				.init(label: "Default", value: nil), .init(label: "Plain", value: "plain"), .init(label: "Neovim", value: "neovim"),
			]),
			note: "In Neovim, :wq, Control+Return and Command+Return send, and :q discards the draft (u brings it back)."),
		ConfigField(
			key: "agent.prompt-editor-spell-file", label: "Spell file", hint: "the Neovim editor's zg word list",
			kind: .text(placeholder: "~/.config/nvim/spell/en.utf-8.add", whitespace: .trim),
			note: "By default, Devora's own word list. Open editors take a change when they next get the focus.",
			problem: { (try? promptEditorSpellFile(setting: $0))?.problem.map { "\($0) The editor uses Devora's own list." } }),
	])

	static let claudeTools = ConfigCard(title: "Claude Code tools", section: .agentTools, note: "A change applies from an agent's next session. A tool your own Claude Code settings deny stays off, whatever is set here.", fields: [
		ConfigField(
			key: "agent.worktree-tools", label: "Worktree tools", hint: "helpers in their own git worktrees", kind: .bool,
			note: "The worktrees go in the repo's .claude/worktrees, and Devora doesn't remove them."),
		ConfigField(
			key: "agent.scheduled-prompts", label: "Scheduled prompts", hint: "CronCreate, CronDelete, CronList, ScheduleWakeup", kind: .bool,
			note: "They live in the Claude process: a relaunch, a refresh or a pause loses them. Devora's subscriptions don't."),
		ConfigField(
			key: "agent.other-sessions", label: "Other sessions", hint: "ListAgents", kind: .bool,
			note: "Lists the Claude sessions on this Mac, yours and other agents', which an agent has no use for."),
		ConfigField(
			key: "agent.remote-triggers", label: "Remote triggers", hint: "RemoteTrigger", kind: .bool,
			note: "Runs work in the cloud, off this Mac."),
		ConfigField(
			key: "agent.workflows", label: "Workflows", hint: "Workflow", kind: .bool,
			note: "Devora doesn't show a workflow's progress or results."),
		ConfigField(
			key: "agent.review-findings", label: "Review findings", hint: "ReportFindings", kind: .bool,
			note: "Devora doesn't show the findings."),
		ConfigField(
			key: "agent.plan-mode", label: "Plan mode", hint: "EnterPlanMode, ExitPlanMode", kind: .bool,
			note: "Devora can't show a plan for you to approve."),
		ConfigField(
			key: "agent.monitor", label: "Monitor", hint: "Monitor", kind: .bool,
			note: "Watches from the Claude process: a relaunch, a refresh or a pause ends it. Devora's subscriptions go on."),
		ConfigField(key: "agent.notebook-editing", label: "Notebook editing", hint: "NotebookEdit", kind: .bool),
		ConfigField(key: "agent.design-sync", label: "Design sync", hint: "DesignSync", kind: .bool),
		ConfigField(
			key: "agent.inline-widgets", label: "Inline widgets", hint: "show_widget", kind: .bool,
			note: "Devora doesn't show the widgets."),
		ConfigField(
			key: "agent.fewer-permission-prompts", label: "Fewer permission prompts", hint: "the fewer-permission-prompts skill", kind: .bool,
			note: "Adds allow rules to the project's Claude Code settings. Off, agents still see the skill listed, but can't use it."),
		ConfigField(
			key: "agent.helper-messages", label: "Messages to helpers", hint: "SendMessage", kind: .bool,
			note: "How an agent continues a helper it started."),
		ConfigField(
			key: "agent.task-tools", label: "Task tools", hint: "TaskCreate, TaskGet, TaskList, TaskOutput, TaskStop, TaskUpdate", kind: .bool,
			note: "The task list, and reading or stopping background commands and helpers."),
	])

	static let repoUpdates = ConfigCard(title: "Repository updates", section: .repos, isAppWide: true, fields: [
		ConfigField(
			key: "repo-update.enabled", label: "Periodic updates", hint: "clean, detached parent clones in every profile", kind: .bool),
		.text("repo-update.interval-minutes", "Interval", hint: "positive number of minutes", placeholder: "60"),
	])

	static let artifacts = ConfigCard(title: "Artifacts", section: .agentTools, isAppWide: true, fields: [
		ConfigField(
			key: "artifact-watch.enabled", label: "Watch artifacts", hint: "tell agents of claude.ai comments that mention them", kind: .bool),
	])

	static let all = [agentChat, claudeTools, terminal, pullRequests, taskTracker, repoUpdates, artifacts, appearance]

	private static func asana(_ field: ConfigField) -> ConfigField {
		var field = field
		field.needsAsana = true
		return field
	}
}

/// The segments of an On/Off/Default setting.
enum BoolChoice: String, CaseIterable {
	case on
	case off
	case `default`

	var label: String { rawValue.capitalized }
}

/// The segments of a text setting.
enum TextMode: String, CaseIterable {
	case set
	case `default`

	var label: String { rawValue.capitalized }
}

/// Config cards edit the same JSON file: queue writes across card types, including each write's re-read.
@MainActor
final class SettingsWriteQueue {
	private var tail: Task<Void, Never>?

	func enqueue(_ operation: @escaping @MainActor () async -> Void) {
		let previous = tail
		tail = Task {
			await previous?.value
			await operation()
		}
	}

	func settled() async { await tail?.value }
}

/// One scope's config settings in the Settings Hub, Ember's `settingsEditor`: the User Defaults (`profilePath` nil) or a profile's, with a write queue shared by all its cards.
///
/// It writes one key at a time, in order, and reads the scope again after each write, so that every inherited hint is the live resolution.
/// A text setting switched to Set but not committed stays revealed, and what is typed into it stays, across the reloads other settings' writes make.
@MainActor
@Observable
final class ConfigSettingsModel {
	let profilePath: String?
	var claude: ClaudeSettingsModel?
	var asana: AsanaTokenModel?
	var agent: AgentSettingsModel?
	var models: ModelEntriesModel?
	/// A profile's knowledge bases; User Defaults has none.
	var bases: KnowledgeBasesModel?
	/// Nil until the first read.
	private(set) var settings: ConfigSettings?
	/// The text settings switched to Set and not committed yet.
	private(set) var pendingEntries: Set<String> = []
	/// What each revealed input holds, by key, kept when the input collapses, so re-entering Set brings it back.
	private(set) var drafts: [String: String] = [:]
	/// The text setting whose input should have the keyboard focus; the cards keep it in step with the field's focus.
	var focusedKey: String?

	@ObservationIgnored private let read: () async -> ConfigSettings?
	@ObservationIgnored private let write: (_ key: String, _ value: String?) async -> Bool
	@ObservationIgnored let writeQueue: SettingsWriteQueue

	/// `read` and `write` are the core's calls, nil and false when they failed, with their banners.
	init(
		profilePath: String?, read: @escaping () async -> ConfigSettings?,
		write: @escaping (_ key: String, _ value: String?) async -> Bool,
		writeQueue: SettingsWriteQueue = SettingsWriteQueue()
	) {
		self.profilePath = profilePath
		self.read = read
		self.write = write
		self.writeQueue = writeQueue
	}

	/// Reads the scope's settings; a failed read keeps the ones it has.
	func reload() async {
		guard let settings = await read() else { return }
		self.settings = settings
		await claude?.reload()
		await agent?.reload()
		await models?.reload()
		await bases?.reload()
		if usesAsana { await asana?.reload() }
	}

	/// Waits for the writes queued so far, and their reloads.
	func settled() async {
		await writeQueue.settled()
	}

	func stored(_ key: String) -> ConfigValue? { settings?.stored[key] }

	func resolved(_ key: String) -> ConfigValue? { settings?.resolved[key] ?? nil }

	var usesAsana: Bool { resolved("task-tracker.provider") == .text(value: "asana") }

	func isVisible(_ field: ConfigField) -> Bool { !field.needsAsana || usesAsana }

	// MARK: Text settings

	func storedText(_ key: String) -> String? {
		if case .text(let value) = stored(key) { value } else { nil }
	}

	func textMode(_ key: String) -> TextMode {
		pendingEntries.contains(key) || storedText(key) != nil ? .set : .default
	}

	/// What the revealed input shows: its draft, otherwise the stored value.
	func inputText(_ key: String) -> String { drafts[key] ?? storedText(key) ?? "" }

	func edit(_ key: String, to text: String) { drafts[key] = text }

	/// Set reveals the input, seeded from the stored value, and focuses it; it writes nothing until a value is committed.
	/// Default collapses it, keeping its draft (or the value it removes) for a later Set, and removes the key.
	func selectTextMode(_ mode: TextMode, for key: String) {
		if drafts[key] == nil, let stored = storedText(key) { drafts[key] = stored }
		switch mode {
		case .set:
			pendingEntries.insert(key)
			focusedKey = key
		case .default:
			pendingEntries.remove(key)
			if focusedKey == key { focusedKey = nil }
			persist(key, nil)
		}
	}

	/// Whether the input's Save button shows: only for a non-blank value that differs from what this scope stores, so it never stands for reverting to Default.
	func showsSave(_ key: String, whitespace: Whitespace) -> Bool {
		let value = whitespace.normalize(inputText(key))
		return !value.isEmpty && value != (storedText(key) ?? "")
	}

	/// Enter or Save: a blank value reverts to Default, dropping the draft; any other is stored as normalized, and the input keeps the focus.
	func commit(_ key: String, whitespace: Whitespace) {
		let value = whitespace.normalize(inputText(key))
		if value.isEmpty {
			pendingEntries.remove(key)
			drafts[key] = nil
			persist(key, nil)
		} else {
			drafts[key] = value
			persist(key, value)
		}
	}

	// MARK: Boolean and choice settings

	func boolChoice(_ key: String) -> BoolChoice {
		switch stored(key) {
		case .bool(true): .on
		case .bool(false): .off
		default: .default
		}
	}

	func selectBool(_ choice: BoolChoice, for key: String) {
		switch choice {
		case .on: persist(key, "true")
		case .off: persist(key, "false")
		case .default: persist(key, nil)
		}
	}

	/// The option matching what this scope stores; the first one when none does.
	func chosenOption(_ options: [ConfigField.Option], for key: String) -> ConfigField.Option? {
		let stored = storedText(key)
		return options.first { $0.value == stored } ?? options.first
	}

	func selectOption(_ option: ConfigField.Option, for key: String) {
		persist(key, option.value)
	}

	// MARK: Inheritance

	/// What "Default" inherits, shown beside it: the resolved value, or Devora's default when nothing applies; nil for a field that doesn't show it.
	func inheritedHint(_ field: ConfigField) -> String? {
		guard field.showsInherited else { return nil }
		if field.key.hasPrefix("agent."), let entry = agent?.entry(String(field.key.dropFirst("agent.".count))) {
			return agent?.hint(entry)
		}
		return Self.describe(resolved(field.key))
	}

	nonisolated static func describe(_ value: ConfigValue?) -> String {
		switch value {
		case nil: "Uses Devora default"
		case .bool(let on): "→ \(on ? "on" : "off")"
		case .text(let text) where text.isEmpty: "→ none"
		case .text(let text): "→ \(text)"
		}
	}

	/// Queues the write behind the earlier ones, then reads the scope again; a failed write, which has its banner, doesn't hold up the next.
	private func persist(_ key: String, _ value: String?) {
		writeQueue.enqueue { [weak self, write] in
			guard await write(key, value) else { return }
			await self?.reload()
		}
	}
}

extension ConfigSettingsModel {
	/// A scope over the store's calls.
	convenience init(store: Store, profilePath: String?) {
		self.init(
			profilePath: profilePath,
			read: { await store.configSettings(profilePath: profilePath) },
			write: { key, value in await store.setConfigSetting(profilePath: profilePath, key: key, value: value) })
		claude = ClaudeSettingsModel(store: store, profilePath: profilePath, writes: writeQueue)
		asana = AsanaTokenModel(store: store, writes: writeQueue)
		models = ModelEntriesModel(
			store: store, profilePath: profilePath, writes: writeQueue, offered: { [weak self] in self?.claude?.modelSuggestions },
			reloadScope: { [weak self] in await self?.reload() })
		bases = profilePath.flatMap { KnowledgeBasesModel(store: store, profilePath: $0, writes: writeQueue) }
		agent = AgentSettingsModel(
			writes: writeQueue,
			read: { await store.agentSettings(profilePath: profilePath) },
			write: { key, value in await store.setAgentSetting(profilePath: profilePath, key: key, value: value) },
			writeInput: { previous, key, value in
				await store.setAgentInput(profilePath: profilePath, previousKey: previous, key: key, value: value)
			},
			reloadScope: { [weak self] in await self?.reload() },
			readPreview: profilePath.map { profile in
				{
					let template = await store.defaultPromptTemplate(profilePath: profile)
					return await store.agentCreationPreview(
						AgentCreationForm(
							name: "", role: nil, repos: [], inputs: [:], keepCodingInstructions: true, model: nil, githubIdentity: nil,
							introEntry: nil, sections: [], template: template),
						profilePath: profile)
				}
			})
	}

	/// The app's own settings (`ConfigCard.isAppWide`): only what a config card needs, without the scope's other cards.
	static func app(store: Store) -> ConfigSettingsModel {
		ConfigSettingsModel(
			profilePath: nil,
			read: { await store.configSettings(profilePath: nil) },
			write: { key, value in await store.setConfigSetting(profilePath: nil, key: key, value: value) })
	}
}
