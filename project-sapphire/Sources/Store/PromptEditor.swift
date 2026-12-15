import CoreBindings
import Foundation

/// Which editor a composer shows (`agent.prompt-editor`): the plain one unless Neovim is chosen.
public enum PromptEditorChoice: Sendable, Equatable {
	case plain, neovim

	public init(_ settings: ConfigSettings) {
		self = if case .text("neovim")? = settings.resolved["agent.prompt-editor"] { .neovim } else { .plain }
	}
}
