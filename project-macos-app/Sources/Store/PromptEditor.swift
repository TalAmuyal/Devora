import CoreBindings
import Foundation

/// Which editor a composer shows (`agent.prompt-editor`): the plain one unless Neovim is chosen.
public enum PromptEditorChoice: Sendable, Equatable {
	case plain, neovim

	public init(_ settings: ConfigSettings) {
		self = if case .text("neovim")? = settings.resolved["agent.prompt-editor"] { .neovim } else { .plain }
	}
}

/// What a composer takes from the settings, read in one place for every composer (the agent chat's, the inbox's).
public struct ComposerSettings: Sendable, Equatable {
	public var editor: PromptEditorChoice
	/// Whether an unmodified Return sends (`agent.enter-sends`).
	public var enterSends: Bool
	/// The Neovim editor's word list (`agent.prompt-editor-spell-file`) as the core checked it: none is Devora's own, as
	/// it is when the setting has a problem, which Settings shows.
	public var spellFile: String?

	public static let standard = ComposerSettings(editor: .plain, enterSends: false, spellFile: nil)

	public init(editor: PromptEditorChoice, enterSends: Bool, spellFile: String?) {
		self.editor = editor
		self.enterSends = enterSends
		self.spellFile = spellFile
	}

	/// Read when a composer is made and each time it gets the focus. The spell file's check is off the main actor: it
	/// reads the file system, where a volume that stopped answering would stall it.
	public init(_ settings: ConfigSettings) async {
		editor = PromptEditorChoice(settings)
		enterSends = if case .bool(true)? = settings.resolved["agent.enter-sends"] { true } else { false }
		spellFile = if case .text(let setting)? = settings.resolved["agent.prompt-editor-spell-file"] {
			await Task.detached { (try? promptEditorSpellFile(setting: setting))?.path }.value
		} else { nil }
	}
}

/// What a prompt completes after its trigger: a slash command after `/` at its start, a path after `@`.
public enum PromptCompletionKind: Sendable {
	case command, path
}

extension Store {
	/// What `typed`, after `kind`'s trigger in the prompt of `profilePath`'s agent `agent`, completes to (the core's
	/// `agent_command_completions` and `agent_path_completions`); none when it can't be answered, which is logged, not
	/// shown: a menu that doesn't open says enough.
	///
	/// A test run that names no fake CLI completes no command: the lookup would launch the user's own `claude`.
	public func promptCompletions(
		profilePath: String, agent: String, kind: PromptCompletionKind, typed: String,
		environment: [String: String] = ProcessInfo.processInfo.environment
	) async -> [AgentCompletion] {
		guard let core else { return [] }
		do {
			switch kind {
			case .path:
				return try await core.agentPathCompletions(profilePath: profilePath, name: agent, typed: typed)
			case .command:
				guard Self.mayLookUpModels(environment) else { return [] }
				return try await core.agentCommandCompletions(
					profilePath: profilePath, name: agent, typed: typed, launch: try await completionLaunch(core))
			}
		} catch {
			logWarning("No completions for \(agent)'s prompt: \(error)")
			return []
		}
	}

	/// The agent launch the commands are looked up with, resolved at most once a minute: resolving it reads the login
	/// shell, too slow for every key of a completion.
	private func completionLaunch(_ core: DevoraCore) async throws -> AgentLaunch {
		if let cached = completionLaunchCache, cached.at.timeIntervalSinceNow > -60 { return cached.launch }
		let launch = try await core.resolveAgentLaunch(resourcesDir: Bundle.main.resourcePath)
		completionLaunchCache = (launch, Date())
		return launch
	}
}
