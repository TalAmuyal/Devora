@testable import AppShell
import CoreBindings
import Layers
import Store
import Testing
import TestSupport
import Foundation

/// One scope's config, in memory: writes land in `stored`, and a read resolves each key over `inherited`, as the core's profile → User Defaults → built-in resolution does.
@MainActor
final class FakeScope {
	var stored: [String: ConfigValue] = [:]
	var inherited: [String: ConfigValue] = [:]
	var writes: [(key: String, value: String?)] = []
	var reads = 0
	/// Holds each write until the test lets it through, to check the order they land in.
	var writeGate: (() async -> Void)?

	func model(profilePath: String? = "/work") -> ConfigSettingsModel {
		ConfigSettingsModel(
			profilePath: profilePath,
			read: { [self] in
				reads += 1
				let keys = Set(stored.keys).union(inherited.keys)
				return ConfigSettings(stored: stored, resolved: Dictionary(uniqueKeysWithValues: keys.map { ($0, stored[$0] ?? inherited[$0]) }))
			},
			write: { [self] key, value in
				await writeGate?()
				writes.append((key, value))
				switch value {
				case nil: stored[key] = nil
				case "true": stored[key] = .bool(value: true)
				case "false": stored[key] = .bool(value: false)
				case let text?: stored[key] = .text(value: text)
				}
				return true
			})
	}
}

/// The Settings Hub's commit rules for a text input, as Ember's `CommitInput` and `settingsEditor`.
@MainActor
@Suite(.timeLimit(.minutes(2)))
struct ConfigCommitTests {
	let scope = FakeScope()

	func loaded() async -> ConfigSettingsModel {
		let model = scope.model()
		await model.reload()
		return model
	}

	@Test func saveShowsOnlyForANonBlankValueThatDiffersFromTheStoredOne() async {
		scope.stored["prepare-command"] = .text(value: "mise install")
		let model = await loaded()
		model.selectTextMode(.set, for: "prepare-command")
		#expect(model.inputText("prepare-command") == "mise install", "Set seeds the input from the stored value")
		#expect(!model.showsSave("prepare-command", whitespace: .trim))

		model.edit("prepare-command", to: "  mise install  ")
		#expect(!model.showsSave("prepare-command", whitespace: .trim), "trimmed, it is the stored value")
		#expect(model.showsSave("prepare-command", whitespace: .keep), "a fragment's whitespace is part of its value")
		model.edit("prepare-command", to: "   ")
		#expect(!model.showsSave("prepare-command", whitespace: .trim), "blank never shows Save, which would revert to Default")
		model.edit("prepare-command", to: "make")
		#expect(model.showsSave("prepare-command", whitespace: .trim))
	}

	@Test func committingStoresTheNormalizedValueAndKeepsTheInputFocused() async {
		let model = await loaded()
		model.selectTextMode(.set, for: "pr.title-prefix")
		model.edit("pr.title-prefix", to: "[ENG] ")
		model.commit("pr.title-prefix", whitespace: .keep)
		model.selectTextMode(.set, for: "feature.branch-prefix")
		model.edit("feature.branch-prefix", to: "  feat  ")
		model.commit("feature.branch-prefix", whitespace: .trim)
		await model.settled()

		#expect(scope.writes.map(\.value) == ["[ENG] ", "feat"])
		#expect(model.storedText("pr.title-prefix") == "[ENG] ")
		#expect(model.textMode("feature.branch-prefix") == .set)
		#expect(model.focusedKey == "feature.branch-prefix")
	}

	@Test func committingABlankValueRevertsToDefaultAndDropsTheDraft() async {
		scope.stored["prepare-command"] = .text(value: "mise install")
		let model = await loaded()
		model.edit("prepare-command", to: " ")
		model.commit("prepare-command", whitespace: .trim)
		await model.settled()

		#expect(scope.writes.count == 1 && scope.writes[0].value == nil)
		#expect(model.textMode("prepare-command") == .default)
		#expect(model.drafts["prepare-command"] == nil)
	}

	@Test func writesLandOneAtATimeInOrderAndEachIsFollowedByAReread() async {
		var release: [CheckedContinuation<Void, Never>] = []
		scope.writeGate = { await withCheckedContinuation { release.append($0) } }
		let model = await loaded()
		model.selectBool(.off, for: "terminal.git-shortcuts")
		model.selectBool(.on, for: "terminal.git-shortcuts")
		model.selectBool(.default, for: "terminal.git-shortcuts")
		for _ in 0..<3 {
			try? await eventually { release.count == 1 }
			release.removeFirst().resume()
		}
		await model.settled()

		#expect(scope.writes.map(\.value) == ["false", "true", nil])
		#expect(scope.reads == 4, "the first read, then one after each write")
		#expect(model.boolChoice("terminal.git-shortcuts") == .default)
	}

	@Test func aSwitchToSetAndWhatIsTypedSurviveAnotherSettingsWrite() async {
		let model = await loaded()
		model.selectTextMode(.set, for: "terminal.default-app")
		model.edit("terminal.default-app", to: "nv")
		model.selectBool(.off, for: "terminal.git-shortcuts")
		await model.settled()

		#expect(model.textMode("terminal.default-app") == .set)
		#expect(model.inputText("terminal.default-app") == "nv")
		#expect(!scope.writes.contains { $0.key == "terminal.default-app" }, "Set writes nothing until a value is committed")
	}

	@Test func defaultRemovesTheKeyAndReenteringSetBringsBackTheLastValue() async {
		scope.stored["terminal.default-app"] = .text(value: "nvim")
		let model = await loaded()
		model.selectTextMode(.default, for: "terminal.default-app")
		await model.settled()
		#expect(scope.stored["terminal.default-app"] == nil)

		model.selectTextMode(.set, for: "terminal.default-app")
		#expect(model.inputText("terminal.default-app") == "nvim")
	}
}

/// What the cards show for a scope: each control's segment, the inherited hint beside Default, and the Asana settings.
@MainActor
@Suite(.timeLimit(.minutes(2)))
struct ConfigDisplayTests {
	let scope = FakeScope()

	@Test func theSegmentsFollowWhatThisScopeStores() async {
		scope.stored = ["terminal.default-app": .text(value: "hx"), "pr.auto-merge": .bool(value: false), "task-tracker.provider": .text(value: "")]
		scope.inherited = ["prepare-command": .text(value: "mise install"), "terminal.git-shortcuts": .bool(value: true)]
		let model = scope.model()
		await model.reload()
		let provider = ConfigCard.taskTracker.fields[0]
		guard case .choice(let options) = provider.kind else { Issue.record("the provider is a choice"); return }

		#expect(model.textMode("terminal.default-app") == .set)
		#expect(model.textMode("prepare-command") == .default, "an inherited value is still Default here")
		#expect(model.boolChoice("pr.auto-merge") == .off)
		#expect(model.boolChoice("terminal.git-shortcuts") == .default)
		#expect(model.chosenOption(options, for: provider.key)?.label == "None")
		#expect(model.chosenOption(options, for: "task-tracker.unset")?.label == "Inherit")
	}

	@Test func defaultShowsTheInheritedValue() async {
		scope.inherited = [
			"prepare-command": .text(value: "mise install"), "terminal.git-shortcuts": .bool(value: true),
			"pr.auto-merge": .bool(value: true), "task-tracker.provider": .text(value: ""),
		]
		let model = scope.model()
		await model.reload()
		let fields = Dictionary(uniqueKeysWithValues: ConfigCard.all.flatMap(\.fields).map { ($0.key, $0) })

		#expect(model.inheritedHint(fields["prepare-command"]!) == "→ mise install")
		#expect(model.inheritedHint(fields["terminal.git-shortcuts"]!) == "→ on")
		#expect(model.inheritedHint(fields["task-tracker.provider"]!) == "→ none")
		#expect(model.inheritedHint(fields["terminal.default-app"]!) == "Uses Devora default")
		#expect(model.inheritedHint(fields["pr.auto-merge"]!) == nil, "a per-repo override may apply, so auto-merge doesn't say")
	}

	@Test func theAsanaSettingsShowWhileTheProviderResolvesToAsanaEvenInherited() async {
		let model = scope.model()
		let projectID = ConfigCard.taskTracker.fields.first { $0.key == "task-tracker.asana.project-id" }!
		await model.reload()
		#expect(!model.isVisible(projectID))

		scope.inherited["task-tracker.provider"] = .text(value: "asana")
		await model.reload()
		#expect(model.isVisible(projectID))

		model.selectOption(.init(label: "None", value: ""), for: "task-tracker.provider")
		await model.settled()
		#expect(!model.isVisible(projectID))
	}

	/// The app's settings (Appearance, Terminal colors, Repository Updates) are the User Defaults'; Automatic removes the key and says nothing inherited.
	@Test func appearanceIsChosenInTheUserDefaultsOnly() async {
		let field = ConfigCard.appearance.fields[0]
		guard case .choice(let options) = field.kind else { Issue.record("Appearance is a choice"); return }
		let interval = ConfigCard.repoUpdates.fields[1]
		let palette = ConfigCard.terminal.fields.first { $0.key == "terminal.palette" }!
		#expect(!scope.model().isVisible(field))
		#expect(!scope.model().isVisible(interval))
		#expect(!scope.model().isVisible(palette))

		let model = scope.model(profilePath: nil)
		await model.reload()
		#expect(model.isVisible(field))
		#expect(model.isVisible(interval))
		#expect(model.isVisible(palette))
		#expect(model.chosenOption(options, for: field.key)?.label == "Automatic")
		#expect(model.inheritedHint(field) == nil)

		model.selectOption(options[2], for: field.key)
		await model.settled()
		#expect(model.chosenOption(options, for: field.key)?.label == "Dark")
		model.selectOption(options[0], for: field.key)
		await model.settled()
		#expect(scope.writes.map(\.value) == ["dark", nil])
		#expect(model.chosenOption(options, for: field.key)?.label == "Automatic")
	}
}

/// The Settings Hub's keys: the list is used with the pointer and has none of its own, and a field's typing never
/// reaches the page's.
@MainActor
@Suite(.timeLimit(.minutes(2)))
struct SettingsHubKeyTests {
	let j = KeyPress(keyCode: 0x26, characters: "j")
	let d = KeyPress(keyCode: 0x02, characters: "d")
	let n = KeyPress(keyCode: 0x2D, characters: "n")
	let down = KeyPress(keyCode: KeyCode.downArrow, characters: "")
	let enter = KeyPress(keyCode: KeyCode.returnKey, characters: "\r")
	let escape = KeyPress(keyCode: KeyCode.escape, characters: "\u{1B}")

	final class Focus {
		var editing = false
		var cleared = 0
	}

	func hub(_ focus: Focus, opening: SettingsHubModel.Opening = .list) async throws -> SettingsHubModel {
		let log = try AppLog.open(path: FileManager.default.temporaryDirectory.appending(path: "settings-\(UUID()).log").path)
		let store = Store(configPath: "/nonexistent/config.json", state: .inMemory, log: log)
		let model = SettingsHubModel(store: store, opening: opening, isEditingText: { focus.editing }, clearFocus: { focus.cleared += 1 })
		model.load()
		try await eventually { model.loaded }
		return model
	}

	@Test func theListHasNoKeysAndAFieldsTypingStaysInTheField() async throws {
		let focus = Focus()
		let model = try await hub(focus)
		#expect(model.focusedRow == .userDefaults)

		focus.editing = true
		#expect(!model.handleKey(j), "a key typed into a field goes on to the field")
		#expect(!model.handleKey(n))
		#expect(model.handleKey(escape), "Escape leaves the field")
		#expect(focus.cleared > 0)
		focus.editing = false

		// Out of a field, j, k, the arrows, Enter, d and n no longer move, activate, delete or open the form: the page
		// takes them and nothing changes.
		for key in [j, d, n, down, enter] {
			#expect(model.handleKey(key), "the page takes \(key.characters)")
			#expect(model.focusedRow == .userDefaults)
		}
		#expect(model.form == nil)

		model.select(.newProfile)
		#expect(model.form?.focus == .name, "choosing the New Profile row puts the typing in its name field")
	}

	/// The section shown is kept across a change of profile, and choosing one from the New Profile row goes back to the
	/// row selected before it, which has the settings to show.
	@Test func theSectionIsKeptAcrossRowsAndNeverShownForTheNewProfileForm() async throws {
		let model = try await hub(Focus())
		#expect(model.section == .general, "General is shown when the Hub opens")
		model.select(.agentPrompt)
		model.select(.newProfile)
		#expect(model.section == .agentPrompt)
		model.select(.general)
		#expect(model.focusedRow == .userDefaults, "a section isn't shown for the New Profile form")
		#expect(model.section == .general)
	}

	/// The Command Palette's "Prompt Sections" opens on Agent Prompt, on the active profile's row, whose editor has the
	/// profile's sections beside the global ones.
	@Test func theAgentPromptOpeningShowsTheActiveProfilesSectionsEditor() async throws {
		let directory = FileManager.default.temporaryDirectory.appending(path: "settings-agent-prompt-\(UUID())")
		let work = directory.appending(path: "Work")
		try FileManager.default.createDirectory(at: work.appending(path: "repos"), withIntermediateDirectories: true)
		try #"{"name": "Work"}"#.write(to: work.appending(path: "config.json"), atomically: true, encoding: .utf8)
		let config = directory.appending(path: "config.json")
		try #"{"repo-update":{"enabled":false},"profiles": ["\#(work.path)"]}"#.write(to: config, atomically: true, encoding: .utf8)
		let store = Store(configPath: config.path, state: .inMemory, log: try AppLog.open(path: directory.appending(path: "app.log").path))
		await store.listProfiles()
		store.activateProfile(work.path)
		try await eventually { store.selectedProfilePath == work.path }

		let model = SettingsHubModel(store: store, opening: .agentPrompt, isEditingText: { false }, clearFocus: {})
		model.load()
		try await eventually { model.loaded }
		#expect(model.section == .agentPrompt)
		#expect(model.focusedRow == .profile(try #require(store.profiles.first)), "the active profile's row")
		#expect(model.promptSections?.profilePath == work.path, "its editor has the profile's sections")
	}

	/// Leaving Agent Prompt's editor with a section's unsaved draft asks first, and stays until the user discards it.
	@Test func leavingAnUnsavedSectionAsksBeforeDiscardingIt() async throws {
		let model = try await hub(Focus())
		var asked: [() -> Void] = []
		model.confirm = { _, discard in asked.append(discard) }
		model.select(.agentPrompt)
		let editor = try #require(model.promptSections)
		editor.add(.write, in: nil)
		#expect(editor.isDirty)

		model.select(.newProfile)
		#expect(asked.count == 1, "the unsaved draft is asked about")
		#expect(model.focusedRow == .userDefaults, "nothing changes before the user answers")
		model.select(.general)
		#expect(model.section == .agentPrompt)

		asked[0]()
		#expect(model.focusedRow == .newProfile, "discarding goes on to the row chosen")
	}

	/// Discarding drops the draft: leaving for General and coming back doesn't bring back what was discarded, and
	/// nothing unsaved is left for closing to ask about.
	@Test func aDiscardedDraftStaysDiscardedWhenAgentPromptIsShownAgain() async throws {
		let model = try await hub(Focus())
		var asked: [() -> Void] = []
		model.confirm = { _, discard in asked.append(discard) }
		model.select(.agentPrompt)
		let editor = try #require(model.promptSections)
		editor.add(.write, in: nil)
		editor.draft?.content = "## Style\n\nPlain words."

		model.select(.general)
		#expect(asked.count == 1, "leaving the section asks first")
		asked[0]()
		#expect(model.section == .general)
		#expect(editor.draft == nil, "the discarded draft is dropped")

		model.select(.agentPrompt)
		#expect(model.promptSections === editor, "the same row keeps its editor")
		#expect(editor.draft == nil && !editor.isDirty, "and what was discarded doesn't come back")
		model.requestClose()
		#expect(asked.count == 1, "so closing has nothing to ask about")
	}
}
