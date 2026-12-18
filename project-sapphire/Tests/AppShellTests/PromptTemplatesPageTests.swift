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
}
