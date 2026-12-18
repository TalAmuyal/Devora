import CoreBindings

/// The prompt templates (Template v2): a scope's (a profile's, or the global ones: `profilePath` nil), the built-in
/// ones, and the template an agent uses. Reads that fail have their banner; a write the user can correct (a loop, a
/// section twice, a template in use) is answered for the page to show instead.
extension Store {
	public func builtinPromptTemplates() -> [String]? {
		core?.builtinPromptTemplates()
	}

	public func promptTemplates(profilePath: String?) async -> [PromptTemplate]? {
		guard let core else { return nil }
		return try? await call("list_prompt_templates") { try core.listPromptTemplates(profilePath: profilePath) }
	}

	/// What a template is: its base, its own sections and every section through its bases. `profilePath` is the profile
	/// whose templates and sections a profile's template names.
	public func promptTemplateContent(profilePath: String?, template: PromptTemplateRef) async -> PromptTemplateContent? {
		guard let core else { return nil }
		return try? await call("read_prompt_template") { try core.readPromptTemplate(profilePath: profilePath, template: template) }
	}

	/// Why `name` can't name a template, by the core's rules; nil when it can.
	public func checkPromptTemplateName(_ name: String) -> String? {
		guard let core else { return nil }
		do {
			try core.checkPromptTemplateName(name: name)
			return nil
		} catch {
			return Self.describe(error)
		}
	}

	/// Saves a template; why it was refused (a loop, a section twice), or nil once written.
	public func savePromptTemplate(
		profilePath: String?, name: String, base: PromptTemplateRef?, sections: [PromptTemplateRef]
	) async -> String? {
		await templateRefusal { core in
			try core.savePromptTemplate(profilePath: profilePath, name: name, base: base, sections: sections)
		}
	}

	/// Removes a template; why it was refused (an agent uses it, another extends it), or nil once removed.
	public func removePromptTemplate(profilePath: String?, name: String) async -> String? {
		await templateRefusal { core in try core.removePromptTemplate(profilePath: profilePath, name: name) }
	}

	/// Renames a template, what extends it and the agents that use it: the refusal, or the agents it couldn't reach.
	public func renamePromptTemplate(profilePath: String?, from: String, to: String) async -> Result<[String], PromptSectionRefusal> {
		guard let core else { return .failure(PromptSectionRefusal(message: "the core isn't running")) }
		do {
			return .success(try await core.renamePromptTemplate(profilePath: profilePath, from: from, to: to))
		} catch {
			return .failure(PromptSectionRefusal(message: Self.describe(error)))
		}
	}

	/// The template a new agent of the profile starts with.
	public func defaultPromptTemplate(profilePath: String) async -> PromptTemplateRef? {
		guard let core else { return nil }
		return try? await call("default_prompt_template") { try core.defaultPromptTemplate(profilePath: profilePath) }
	}

	public func agentTemplate(profilePath: String, name: String) async -> PromptTemplateRef? {
		guard let core else { return nil }
		return (try? await call("agent_template") { try core.agentTemplate(profilePath: profilePath, name: name) }) ?? nil
	}

	/// Sets the template an agent uses; false when the core refused, which has its banner.
	public func setAgentTemplate(profilePath: String, name: String, template: PromptTemplateRef) async -> Bool {
		guard let core else { return false }
		do {
			try await core.setAgentTemplate(profilePath: profilePath, name: name, template: template)
			return true
		} catch {
			_ = shown(error, of: "set_agent_template")
			return false
		}
	}

	private func templateRefusal(_ write: @escaping @Sendable (DevoraCore) throws -> Void) async -> String? {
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
