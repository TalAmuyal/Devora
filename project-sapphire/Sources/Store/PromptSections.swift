import CoreBindings

/// The prompt-section inventories (a profile's, or the global one: `profilePath` nil) and an agent's links to them.
/// Reads that fail have their banner; a write the user can correct (a name taken, a file Devora doesn't edit) is
/// answered for the page to show instead.
extension Store {
	public func promptSectionLimits() -> PromptSectionLimits? {
		core?.promptSectionLimits()
	}

	public func promptSections(profilePath: String?) async -> [PromptSection]? {
		guard let core else { return nil }
		return try? await call("list_prompt_sections") { try core.listPromptSections(profilePath: profilePath) }
	}

	public func promptSectionContent(profilePath: String?, name: String) async -> String? {
		guard let core else { return nil }
		return try? await call("read_prompt_section") { try core.readPromptSection(profilePath: profilePath, name: name) }
	}

	/// What linking the file at `path` would show, read by the core's rules (its size, text, a regular file): its
	/// content, or why it can't be used.
	public func promptSectionFile(path: String) async -> Result<String, PromptSectionRefusal> {
		guard let core else { return .failure(PromptSectionRefusal(message: "the core isn't running")) }
		return await Task.detached {
			do {
				return .success(try core.readPromptSectionFile(path: path))
			} catch {
				return .failure(PromptSectionRefusal(message: Self.describe(error)))
			}
		}.value
	}

	/// What two names are compared by, the core's way; the name itself when the core isn't running.
	public func promptSectionKey(_ name: String) -> String {
		(try? core?.promptSectionKey(name: name)) ?? name
	}

	/// Why `name` can't name the entry (a new one, or the one named `previous`), by the core's rules; nil when it can.
	public func checkPromptSectionName(profilePath: String?, name: String, previous: String?) -> String? {
		guard let core else { return nil }
		return (try? core.checkPromptSectionName(profilePath: profilePath, name: name, previous: previous)) ?? nil
	}

	/// Saves a stored entry; why it was refused, or nil once written.
	public func savePromptSection(profilePath: String?, name: String, content: String) async -> String? {
		await refusal { core in try core.savePromptSection(profilePath: profilePath, name: name, content: content) }
	}

	/// Links an entry to a file; why it was refused, or nil once written.
	public func linkPromptSection(profilePath: String?, name: String, target: String) async -> String? {
		await refusal { core in try core.linkPromptSection(profilePath: profilePath, name: name, target: target) }
	}

	public func removePromptSection(profilePath: String?, name: String) async -> String? {
		await refusal { core in try core.removePromptSection(profilePath: profilePath, name: name) }
	}

	/// Renames an entry and every link to it: the refusal, or the agents the rename couldn't reach.
	public func renamePromptSection(profilePath: String?, from: String, to: String) async -> Result<[String], PromptSectionRefusal> {
		guard let core else { return .failure(PromptSectionRefusal(message: "the core isn't running")) }
		do {
			return .success(try await core.renamePromptSection(profilePath: profilePath, from: from, to: to))
		} catch {
			return .failure(PromptSectionRefusal(message: Self.describe(error)))
		}
	}

	public func agentSections(profilePath: String, name: String) async -> AgentSections? {
		guard let core else { return nil }
		return try? await call("agent_sections") { try core.agentSections(profilePath: profilePath, name: name) }
	}

	/// The instructions the agent would have with `sections` set, as setting them would make them; the failure as text.
	public func agentSectionsPreview(profilePath: String, name: String, sections: AgentSections) async -> AgentPreview? {
		guard let core else { return nil }
		return await Task.detached {
			do {
				return .text(try core.agentSectionsPreview(profilePath: profilePath, name: name, sections: sections))
			} catch {
				return .failure(Self.describe(error))
			}
		}.value
	}

	/// Sets an agent's role, intro and sections; false when the core refused, which has its banner.
	public func setAgentSections(profilePath: String, name: String, sections: AgentSections) async -> Bool {
		guard let core else { return false }
		do {
			try await core.setAgentSections(profilePath: profilePath, name: name, sections: sections)
			return true
		} catch {
			_ = shown(error, of: "set_agent_sections")
			return false
		}
	}

	private func refusal(_ write: @escaping @Sendable (DevoraCore) throws -> Void) async -> String? {
		guard let core else { return "the core isn't running" }
		return await Task.detached {
			do {
				try write(core)
				return nil
			} catch {
				return Self.describe(error)
			}
		}.value
	}
}

public struct PromptSectionRefusal: Error, Equatable {
	public let message: String
}

extension Store {
	/// The sections Devora ships, in name order.
	public func builtinPromptSections() -> [BuiltinSection]? {
		core?.builtinPromptSections()
	}

	/// A built-in section's text.
	public func builtinPromptSectionContent(name: String) async -> String? {
		guard let core else { return nil }
		return try? await call("read_builtin_prompt_section") { try core.readBuiltinPromptSection(name: name) }
	}
}
