import CoreBindings
import Testing

@testable import AppShell

/// The Knowledge Bases card's model, over stand-ins for the core's calls.
@MainActor
@Suite(.timeLimit(.minutes(1)))
struct KnowledgeBasesTests {
	func card(repos: [String], bases: [String]) async -> KnowledgeBasesModel {
		let listed = bases.map {
			ListedKnowledgeBase(
				base: KnowledgeBase(location: .repo(name: $0), purpose: "Rules", contribute: "Open a PR."), repoPath: "/repos/\($0)",
				missing: nil)
		}
		let model = KnowledgeBasesModel(
			profilePath: "/profile", writes: SettingsWriteQueue(),
			defaults: KnowledgeBaseDefaults(repoContribute: "PR", folderContribute: "Read only"),
			read: { listed }, readRepos: { repos },
			check: { _, base in
				if case .repo(let name) = base.location, bases.contains(name) || name.isEmpty {
					return KnowledgeBaseRefusal(field: .location, message: "refused")
				}
				return nil
			},
			write: { _, _ in nil })
		await model.reload()
		return model
	}

	@Test func addStartsOnTheFirstRepoThatIsNotABaseYet() async {
		let model = await card(repos: ["notes", "api"], bases: ["notes"])
		model.add()
		#expect(model.editor?.kind == .repo)
		#expect(model.editor?.repo == "api")
		#expect(model.editor?.contribute == "PR")
		#expect(model.editor?.refusal == nil)
	}

	@Test func addStartsOnAFolderWhenEveryRepoIsABaseOrThereIsNone() async {
		for (repos, bases) in [(["notes"], ["notes"]), ([], [])] {
			let model = await card(repos: repos, bases: bases)
			model.add()
			#expect(model.editor?.kind == .folder)
			#expect(model.editor?.contribute == "Read only")
		}
	}
}
