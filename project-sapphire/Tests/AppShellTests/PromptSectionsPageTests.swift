@testable import AppShell
import CoreBindings
import Foundation
import Store
import TestSupport
import Testing

/// The Prompt Sections page over a real core and a real inventory.
@MainActor
struct PromptSectionsPageTests {
	private func page() throws -> (model: PromptSectionsModel, root: URL) {
		let root = FileManager.default.temporaryDirectory.appending(path: "prompt-sections-page-\(UUID())")
		try FileManager.default.createDirectory(at: root.appending(path: "sections"), withIntermediateDirectories: true)
		try "{}".write(to: root.appending(path: "config.json"), atomically: true, encoding: .utf8)
		let log = try AppLog.open(path: root.appending(path: "app.log").path)
		let store = Store(configPath: root.appending(path: "config.json").path, state: .inMemory, log: log)
		return (PromptSectionsModel(store: store, profilePath: nil, profileName: nil), root)
	}

	/// A built-in section is neither saved nor removed by the page's own calls, which is what keeps the user's
	/// section of the same name safe: a built-in draft names no scope, so a save would land on the global one.
	@Test func aBuiltinSectionIsNeitherSavedNorRemoved() async throws {
		let (model, root) = try page()
		let file = root.appending(path: "sections/Memory.md")
		try "The user's own text.\n".write(to: file, atomically: true, encoding: .utf8)
		await model.reload()
		#expect(!model.builtin.isEmpty)
		var confirmations = 0
		model.confirm = { _, _ in confirmations += 1 }

		model.choose(.builtin("Memory"))
		try await eventually(looks: 1_000) { model.draft?.readOnly == true }
		#expect(!model.isDirty, "nothing of a built-in section is a change")
		model.save()
		model.removeSelected()
		// Both return before they ask the store for anything; what was saved before is still the user's.
		#expect(confirmations == 0, "removing a built-in section asks nothing")
		#expect(try String(contentsOf: file, encoding: .utf8) == "The user's own text.\n")
		#expect(model.selected == .builtin("Memory"), "it stays selected")
		#expect(model.refusal == nil)
	}

	/// Discarding an edit to a stored section puts back what is stored, so the editor shows it unchanged again.
	@Test func discardingAnEditPutsBackTheStoredSection() async throws {
		let (model, root) = try page()
		try "## Style\n\nPlain words.\n".write(to: root.appending(path: "sections/Style.md"), atomically: true, encoding: .utf8)
		await model.reload()
		var asked: [() -> Void] = []
		model.confirm = { _, discard in asked.append(discard) }
		model.choose(PromptSectionsModel.Key(profilePath: nil, name: "Style"))
		try await eventually(looks: 1_000) { model.draft?.original == "Style" }

		model.draft?.content = "## Style\n\nFancy words.\n"
		model.draft?.name = "Tone"
		var left = false
		model.discardingChanges { left = true }
		#expect(asked.count == 1 && !left, "it asks first")
		asked[0]()
		#expect(left)
		#expect(model.draft?.content == "## Style\n\nPlain words.\n", "the stored text is back")
		#expect(model.draft?.name == "Style")
		#expect(!model.isDirty)
		#expect(model.selected == PromptSectionsModel.Key(profilePath: nil, name: "Style"), "and it stays selected")
	}
}
