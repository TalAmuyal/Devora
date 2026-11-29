import CoreBindings
import Foundation
import Store
import Testing

@testable import AppShell

/// The Models card's model against the real core, over config files of its own.
@MainActor
@Suite(.timeLimit(.minutes(1)))
struct ModelEntriesTests {
	let directory: URL
	let config: URL
	let profile: URL
	let store: Store

	init() throws {
		directory = FileManager.default.temporaryDirectory.appending(path: "model-entries-\(UUID().uuidString)")
		profile = directory.appending(path: "Work")
		try FileManager.default.createDirectory(at: profile, withIntermediateDirectories: true)
		config = directory.appending(path: "config.json")
		try #"{"profiles": [], "claude": {"effort": "max"}}"#.write(to: config, atomically: true, encoding: .utf8)
		try #"{"name": "Work"}"#.write(to: profile.appending(path: "config.json"), atomically: true, encoding: .utf8)
		store = Store(
			configPath: config.path, state: .inMemory,
			log: try AppLog.open(path: directory.appending(path: "app.log").path))
	}

	/// The card of a scope, with the suggestions `offered` and a scope reload that reads the card again.
	func card(profile: Bool, offered: ModelSuggestions? = nil) -> (ModelEntriesModel, SettingsWriteQueue) {
		let writes = SettingsWriteQueue()
		var model: ModelEntriesModel!
		model = ModelEntriesModel(
			store: store, profilePath: profile ? self.profile.path : nil, writes: writes, offered: { offered },
			reloadScope: { await model.reload() })
		return (model, writes)
	}

	func type(_ model: ModelEntriesModel, id: String, name: String, family: String, version: String) {
		model.type(id, into: .id)
		model.type(name, into: .name)
		model.type(family, into: .family)
		model.type(version, into: .version)
	}

	func stored(_ file: URL) throws -> [String: Any] {
		try #require(JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [String: Any])
	}

	@Test func aNewEntryIsRefusedAsTypedByTheCoreAndSavedOnceNothingIsWrong() async throws {
		let (model, writes) = card(profile: false)
		await model.reload()
		#expect(model.listing == .entries([]))
		model.add()
		#expect(!model.canSave, "an empty draft can't be saved")
		#expect(model.refusal(.id) == nil, "and a field not reached yet isn't marked")
		type(model, id: "example.zeta-2[1m]", name: "Zeta 2", family: "zeta", version: "two")
		#expect(model.refusal(.version) == "“two” isn't a version such as 2 or 2.1")
		#expect(!model.canSave)
		model.save()
		await writes.settled()
		#expect(model.editor != nil, "a refused draft isn't written")
		model.type("", into: .name)
		#expect(model.refusal(.name) == "A model needs a name")
		#expect(model.refusal(.version) == nil, "one refusal at a time, the first field's")
		model.type("Zeta 2", into: .name)
		model.type("2.0", into: .version)
		model.addAnswersAs()
		model.typeAnswersAs("zeta-2-serving-v1", at: 0)
		model.addAnswersAs()
		#expect(model.canSave)
		model.save()
		await writes.settled()
		#expect(model.editor == nil)
		let zeta = ModelEntryDraft(id: "example.zeta-2[1m]", name: "Zeta 2", family: "zeta", version: "2.0", answersAs: ["zeta-2-serving-v1"])
		#expect(model.listing == .entries([ModelEntry(entry: zeta, source: .here)]))
		#expect(model.selectedID == zeta.id, "the saved entry is the selected row")
		let claude = try #require(try stored(config)["claude"] as? [String: Any])
		#expect(claude["effort"] as? String == "max", "the rest of the file is kept")

		// Another entry can't take its ID, which shows as typed; the entry itself may keep it.
		model.add()
		model.type("example.zeta-2[1m]", into: .id)
		#expect(model.refusal(.id) == "Another model here already has this ID")
		model.cancel()
		model.edit(zeta.id)
		#expect(model.editor?.title == "Edit Model")
		model.type("Zeta Two", into: .name)
		#expect(model.canSave)
	}

	@Test func aProfilesPageSaysWhereEachEntryIsWrittenAndEditsAUserDefaultsEntryIntoItsOwn() async throws {
		let (defaults, defaultWrites) = card(profile: false)
		defaults.add()
		type(defaults, id: "example.zeta-2", name: "Zeta 2", family: "zeta", version: "2")
		defaults.save()
		await defaultWrites.settled()

		let (model, writes) = card(profile: true)
		await model.reload()
		#expect(model.entries.map(\.source) == [.userDefaults])
		#expect(model.sourceLabel(.userDefaults) == "User Defaults" && model.savesTo == "Saved to this profile")
		model.selectedID = "example.zeta-2"
		#expect(!model.canRemove, "a User Defaults entry isn't the profile's to remove")
		model.editSelected()
		#expect(model.editor?.previousID == nil, "editing it makes an entry of the profile's own")
		model.type("Zeta (work)", into: .name)
		model.save()
		await writes.settled()
		#expect(model.entries.map(\.entry.name) == ["Zeta (work)"])
		#expect(model.entries.map(\.source) == [.hereReplacingUserDefaults])
		#expect(model.sourceLabel(.hereReplacingUserDefaults) == "This profile, replacing User Defaults")
		await defaults.reload()
		#expect(defaults.entries.map(\.entry.name) == ["Zeta 2"], "the User Defaults keep theirs")

		// Its ID changed: the User Defaults' entry is back as a row of its own.
		model.editSelected()
		model.type("example.zeta-2-work", into: .id)
		model.save()
		await writes.settled()
		#expect(model.entries.map(\.entry.id) == ["example.zeta-2", "example.zeta-2-work"])
		#expect(model.entries.map(\.source) == [.userDefaults, .here])

		#expect(model.canRemove)
		model.removeSelected()
		await writes.settled()
		#expect(model.entries.map(\.entry.id) == ["example.zeta-2"])
		#expect(try stored(profile.appending(path: "config.json"))["claude"] == nil, "the last entry leaves no key")
	}

	@Test func aListThatCannotBeReadShowsWhyAndOffersNoEditing() async throws {
		try #"{"claude": {"models": [{"id": "example.eta-1", "name": "Eta"}]}}"#.write(to: config, atomically: true, encoding: .utf8)
		let (model, _) = card(profile: false)
		await model.reload()
		#expect(model.listing == .unreadable("claude.models in \(config.path): “example.eta-1” has no family"))
		#expect(model.entries.isEmpty && model.selected == nil)
	}

	@Test func theModelIDFieldSuggestsTheListedIDsThatHaveNoEntryYet() async throws {
		let offered = ModelSuggestions(
			AgentModelList(
				cliVersion: "2.1.330", aliases: [],
				modelIds: ["example.zeta-2", "example.eta-1", "claude-opus-5-5"].map { ModelRow(value: $0, label: $0, modelId: $0) }))
		let (model, writes) = card(profile: false, offered: offered)
		await model.reload()
		model.add()
		#expect(model.suggestedIDs.map(\.completion) == ["example.zeta-2", "example.eta-1", "claude-opus-5-5"])
		type(model, id: "example.zeta-2", name: "Zeta 2", family: "zeta", version: "2")
		model.save()
		await writes.settled()
		model.add()
		#expect(model.suggestedIDs.map(\.completion) == ["example.eta-1", "claude-opus-5-5"], "a described ID isn't suggested again")
		model.type("eta", into: .id)
		#expect(model.suggestedIDs.map(\.completion) == ["example.eta-1"], "narrowed to what's typed")
		model.cancel()
		model.edit("example.zeta-2")
		#expect(model.suggestedIDs.map(\.completion).contains("example.zeta-2"), "the edited entry's own ID stays offered")
	}
}
