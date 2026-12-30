/// What the prompt asks to complete: the text typed after a trigger, `/` at the prompt's start or `@` at a word's.
public struct PromptCompletionRequest: Sendable, Equatable {
	public enum Kind: String, Sendable {
		/// A slash command.
		case command
		/// A path in the agent's space.
		case path
	}

	public let kind: Kind
	public let typed: String

	public init(kind: Kind, typed: String) {
		self.kind = kind
		self.typed = typed
	}
}

/// One completion: `word` replaces the typed text after the trigger.
public struct PromptCompletion: Sendable, Equatable {
	public let word: String
	/// What a command does; empty for a path.
	public let description: String
	/// What a command takes after its name; empty for a path.
	public let hint: String

	public init(word: String, description: String, hint: String) {
		self.word = word
		self.description = description
		self.hint = hint
	}
}

/// Where a prompt's completions come from; it answers with none when it has none, or fails (logging why itself).
public typealias PromptCompletionSource = @MainActor (PromptCompletionRequest) async -> [PromptCompletion]
