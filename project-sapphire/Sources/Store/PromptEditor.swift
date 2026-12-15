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

	public static let standard = ComposerSettings(editor: .plain, enterSends: false)

	public init(editor: PromptEditorChoice, enterSends: Bool) {
		self.editor = editor
		self.enterSends = enterSends
	}

	public init(_ settings: ConfigSettings) {
		editor = PromptEditorChoice(settings)
		enterSends = if case .bool(true)? = settings.resolved["agent.enter-sends"] { true } else { false }
	}
}
