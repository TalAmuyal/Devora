@testable import AppShell
import CoreBindings
import Foundation
import Store
import TestSupport
import Testing

/// Settings' Prompt Templates over a real core and a real inventory, in the global scope.
@MainActor
struct PromptTemplatesPageTests {
	private func page() throws -> (model: PromptTemplatesModel, root: URL) {
		let root = FileManager.default.temporaryDirectory.appending(path: "prompt-templates-page-\(UUID())")
		try FileManager.default.createDirectory(at: root.appending(path: "sections"), withIntermediateDirectories: true)
		try "{}".write(to: root.appending(path: "config.json"), atomically: true, encoding: .utf8)
		try "## Team\n\nWe ship on Thursdays.\n".write(to: root.appending(path: "sections/Team.md"), atomically: true, encoding: .utf8)
		let log = try AppLog.open(path: root.appending(path: "app.log").path)
		let store = Store(configPath: root.appending(path: "config.json").path, state: .inMemory, log: log)
		return (PromptTemplatesModel(store: store, profilePath: nil, profileName: nil), root)
	}

	private let devora = PromptTemplateRef(scope: .builtIn, name: "Devora")

	/// An extending template shows its base's sections before its own, and is saved as its base and its own sections
	/// alone, so a later change to the base still reaches it.
	@Test func anExtendingTemplateIsSavedAsItsBaseAndItsOwnSections() async throws {
		let (model, root) = try page()
		await model.reload()
		#expect(model.builtin == ["Devora"])
		model.add(.extend(devora), in: .global)
		try await eventually(looks: 1_000) { model.draft?.base == devora && !model.baseSections.isEmpty }
		#expect(model.baseSections.first?.name == "Introduction", "the base's sections, through its bases")
		#expect(model.addable(for: model.draft!).contains { $0.0 == .global && $0.1 == ["Team"] })
		#expect(!model.addable(for: model.draft!).contains { $0.0 == .builtIn && $0.1.contains("Memory") }, "the base has it already")
		model.draft?.name = "Team rules"
		model.addSection(PromptTemplateRef(scope: .global, name: "Team"))
		model.save()
		try await eventually(looks: 1_000) { model.selected == .init(scope: .global, name: "Team rules") && !model.isDirty }
		let saved = try String(contentsOf: root.appending(path: "templates/Team rules.template"), encoding: .utf8)
		#expect(saved == "extends: built-in/Devora\nTeam\n")
		#expect(model.templates(.global)?.map(\.name) == ["Team rules"])
	}

	/// Settings keeps the editor while another section shows, so what was discarded must be gone from it.
	@Test func discardedChangesDontComeBack() async throws {
		let (model, _) = try page()
		await model.reload()
		model.confirm = { _, discard in discard() }
		model.add(.empty, in: .global)
		try await eventually(looks: 1_000) { model.draft != nil }
		model.addSection(PromptTemplateRef(scope: .global, name: "Team"))
		model.discardingChanges {}
		#expect(model.draft == nil, "a new template goes")

		model.add(.empty, in: .global)
		try await eventually(looks: 1_000) { model.draft != nil }
		model.draft?.name = "Rules"
		model.save()
		try await eventually(looks: 1_000) { model.draft?.saved?.name == "Rules" }
		model.addSection(PromptTemplateRef(scope: .global, name: "Team"))
		model.setBase(devora)
		model.discardingChanges {}
		#expect(!model.isDirty)
		#expect(model.draft?.sections.isEmpty == true && model.draft?.base == nil)
	}

	/// A copy is the template's sections as a list of its own, which a later change to the template doesn't reach.
	@Test func aCopyListsTheTemplatesSectionsAndExtendsNothing() async throws {
		let (model, _) = try page()
		await model.reload()
		model.add(.copy(devora), in: .global)
		try await eventually(looks: 1_000) { model.draft?.sections.isEmpty == false }
		#expect(model.draft?.base == nil)
		#expect(model.baseSections.isEmpty)
		#expect(model.draft?.sections.first == PromptTemplateRef(scope: .builtIn, name: "Introduction"))
		#expect(model.draft?.name == "Copy of Devora")
		model.moveSection(at: 0, by: 1)
		#expect(model.draft?.sections[1].name == "Introduction")
		model.moveSection(at: 0, by: -1)
		#expect(model.draft?.sections[1].name == "Introduction", "a move past the top does nothing")
	}

	/// A built-in template is shown as it is, and the editor's calls don't change it.
	@Test func aBuiltInTemplateIsReadOnly() async throws {
		let (model, _) = try page()
		await model.reload()
		var confirmations = 0
		model.confirm = { _, _ in confirmations += 1 }
		model.choose(.init(scope: .builtIn, name: "Devora"))
		try await eventually(looks: 1_000) { model.draft?.readOnly == true && model.draft?.sections.isEmpty == false }
		#expect(!model.isDirty)
		model.removeSelected()
		#expect(confirmations == 0, "removing a built-in template asks nothing")
		#expect(model.selected == .init(scope: .builtIn, name: "Devora"))
	}

	/// The two cards on the Agent system prompt page, linked as Settings links them.
	private func cards() throws -> (sections: PromptSectionsModel, templates: PromptTemplatesModel, root: URL) {
		let (templates, root) = try page()
		let sections = PromptSectionsModel(store: templates.store, profilePath: nil, profileName: nil)
		linkPromptCards(sections: sections, templates: templates)
		return (sections, templates, root)
	}

	/// A section written in the card above is in Add Section below at once, without reopening the page.
	@Test func aSectionWrittenOnThePageCanBeAddedToATemplate() async throws {
		let (sections, templates, _) = try cards()
		await sections.reload()
		await templates.reload()
		templates.add(.empty, in: .global)
		try await eventually(looks: 1_000) { templates.draft != nil }
		sections.add(.write, in: nil)
		sections.draft?.name = "Style"
		sections.draft?.content = "## Style\n\nPlain words.\n"
		sections.save()
		try await eventually(looks: 1_000) {
			templates.addable(for: templates.draft!).contains { $0.0 == .global && $0.1.contains("Style") }
		}
	}

	/// A section's rename reaches an open template's draft, whose changes stay unsaved but name the section as it is now.
	@Test func aSectionsRenameReachesAnOpenTemplateDraft() async throws {
		let (sections, templates, root) = try cards()
		try FileManager.default.createDirectory(at: root.appending(path: "templates"), withIntermediateDirectories: true)
		try "Team\n".write(to: root.appending(path: "templates/Rules.template"), atomically: true, encoding: .utf8)
		await sections.reload()
		await templates.reload()
		templates.choose(.init(scope: .global, name: "Rules"))
		try await eventually(looks: 1_000) { templates.draft?.sections.map(\.name) == ["Team"] }
		templates.addSection(PromptTemplateRef(scope: .builtIn, name: "Memory"))
		#expect(templates.isDirty)
		sections.choose(.init(profilePath: nil, name: "Team"))
		try await eventually(looks: 1_000) { sections.draft?.original == "Team" }
		sections.draft?.name = "Crew"
		sections.save()
		try await eventually(looks: 1_000) { templates.draft?.sections.first?.name == "Crew" }
		#expect(templates.draft?.sections.map(\.name) == ["Crew", "Memory"])
		#expect(templates.draft?.saved?.sections.map(\.name) == ["Crew"], "the rename is no change of the draft's own")
		#expect(try String(contentsOf: root.appending(path: "templates/Rules.template"), encoding: .utf8) == "Crew\n")
	}

	/// Saving a template shows on the sections card: the section names the templates that list it.
	@Test func aSavedTemplateShowsOnTheSectionsItLists() async throws {
		let (sections, templates, _) = try cards()
		await sections.reload()
		await templates.reload()
		templates.add(.empty, in: .global)
		try await eventually(looks: 1_000) { templates.draft != nil }
		templates.draft?.name = "Rules"
		templates.addSection(PromptTemplateRef(scope: .global, name: "Team"))
		templates.save()
		try await eventually(looks: 1_000) { sections.entry(.init(profilePath: nil, name: "Team"))?.inTemplates.isEmpty == false }
	}

	/// A template that can't be read opens read-only with its problem, so it can't be saved over as an empty one.
	@Test func aTemplateThatCantBeReadIsShownReadOnlyWithItsProblem() async throws {
		let (model, root) = try page()
		try FileManager.default.createDirectory(at: root.appending(path: "templates"), withIntermediateDirectories: true)
		try Data([0xff, 0xfe, 0x00]).write(to: root.appending(path: "templates/Broken.template"))
		await model.reload()
		#expect(model.template(.init(scope: .global, name: "Broken"))?.problem != nil)
		model.choose(.init(scope: .global, name: "Broken"))
		try await eventually(looks: 1_000) { model.draft?.original == "Broken" }
		#expect(model.draft?.readOnly == true)
		#expect(model.draft?.problem != nil)
		model.addSection(PromptTemplateRef(scope: .global, name: "Team"))
		#expect(!model.isDirty, "nothing to save over it")
	}

	/// The name field is checked by the core's rule as it's typed, and Save waits for a name it accepts.
	@Test func aTemplateNameTheCoreRefusesIsShownAndNotSaved() async throws {
		let (model, root) = try page()
		await model.reload()
		model.add(.empty, in: .global)
		try await eventually(looks: 1_000) { model.draft != nil }
		model.draft?.name = "a/b"
		model.addSection(PromptTemplateRef(scope: .global, name: "Team"))
		#expect(model.nameRefusal != nil)
		model.save()
		#expect(!FileManager.default.fileExists(atPath: root.appending(path: "templates").path), "nothing was written")
	}
}
