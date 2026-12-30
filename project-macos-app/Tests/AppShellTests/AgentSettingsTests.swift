@testable import AppShell
import CoreBindings
import Store
import Testing
import TestSupport

@MainActor
@Suite(.timeLimit(.minutes(2)))
struct AgentSettingsTests {
	func settings(stored: AgentSettingValue? = nil, threshold: (stored: UInt8, used: UInt8)? = nil) -> AgentSettings {
		AgentSettings(fields: [
			AgentSettingEntry(key: "template-file", stored: stored, resolved: .text(value: "/inherited.md"), source: .global),
			AgentSettingEntry(
				key: "compact-threshold", stored: threshold.map { .percent(value: $0.stored) },
				resolved: .percent(value: threshold?.used ?? 40), source: threshold == nil ? .default : .global),
		], inputs: [], inputsCleared: false)
	}

	@Test func aThresholdOutsideTheRangeIsNeitherOfferedNorWrittenAndTheFieldSaysTheRange() async {
		let queue = SettingsWriteQueue()
		var saved: [(String, String?)] = []
		let model = AgentSettingsModel(
			writes: queue, read: { settings() },
			write: { key, value in saved.append((key, value)); return true },
			writeInput: { _, _, _ in true }, reloadScope: {})
		await model.reload()
		model.select(.set, key: "compact-threshold")
		for outside in ["95", "9", "0", "abc"] {
			model.edit("compact-threshold", outside)
			#expect(!model.showsSave(.compactThreshold), "\(outside)")
			#expect(model.thresholdNote == "From 10% to 90%", "\(outside)")
			model.commit("compact-threshold")
		}
		await queue.settled()
		#expect(saved.isEmpty, "Return doesn't write it either")
		for limit in [" 10 ", "90"] {
			model.edit("compact-threshold", limit)
			#expect(model.showsSave(.compactThreshold))
			#expect(model.thresholdNote == nil)
			model.commit("compact-threshold")
		}
		await queue.settled()
		#expect(saved.map(\.1) == ["10", "90"])
	}

	@Test func aThresholdStoredBeforeTheRangeShowsAsStoredAndSaysWhatItsUsedAs() async {
		let model = AgentSettingsModel(
			writes: SettingsWriteQueue(), read: { settings(threshold: (stored: 100, used: 90)) },
			write: { _, _ in true }, writeInput: { _, _, _ in true }, reloadScope: {})
		await model.reload()
		#expect(model.input("compact-threshold") == "100")
		#expect(model.thresholdNote == "Set to 100%, used as 90%: the threshold goes from 10% to 90%")
		#expect(!model.showsSave(.compactThreshold), "nothing to write until it's edited")
		model.edit("compact-threshold", "85")
		#expect(model.thresholdNote == nil)
		#expect(model.showsSave(.compactThreshold))
	}

	@Test func setSeedsTheResolvedValueAndABlankOneIsNotOfferedASave() async {
		let queue = SettingsWriteQueue()
		var saved: [(String, String?)] = []
		let model = AgentSettingsModel(
			writes: queue, read: { settings() },
			write: { key, value in saved.append((key, value)); return true },
			writeInput: { _, _, _ in true }, reloadScope: {})
		await model.reload()
		model.select(.set, key: "template-file")
		#expect(model.input("template-file") == "/inherited.md")
		model.edit("template-file", "own.md")
		#expect(model.showsSave(.templateFile))
		model.commit("template-file")
		await queue.settled()
		#expect(saved.last?.1 == "own.md")
		model.edit("template-file", " ")
		#expect(!model.showsSave(.templateFile))
		model.select(.default, key: "template-file")
		await queue.settled()
		#expect(saved.last?.1 == nil)
	}

	@Test func explicitNullIsDistinctFromDefaultAndCanBeReplaced() async {
		let model = AgentSettingsModel(
			writes: SettingsWriteQueue(), read: { settings(stored: .cleared) },
			write: { _, _ in true }, writeInput: { _, _, _ in true }, reloadScope: {})
		await model.reload()
		#expect(model.mode("template-file") == .set)
		#expect(model.input("template-file") == "")
		model.edit("template-file", "own.md")
		#expect(model.showsSave(.templateFile))
		#expect(model.hint(model.entry("compact-threshold")!) == "40 · Devora default")
	}

	@Test func failedWritesRetainFieldAndMapDraftsAndDoNotReload() async {
		let queue = SettingsWriteQueue()
		var reloads = 0
		let model = AgentSettingsModel(
			writes: queue, read: { settings() }, write: { _, _ in false },
			writeInput: { _, _, _ in false }, reloadScope: { reloads += 1 })
		await model.reload()
		model.select(.set, key: "template-file")
		model.edit("template-file", "draft")
		model.commit("template-file")
		model.newInput = .init(key: "repo.notes", value: "\n notes \n")
		model.addInput()
		await queue.settled()
		#expect(model.input("template-file") == "draft")
		#expect(model.newInput == .init(key: "repo.notes", value: "\n notes \n"))
		#expect(model.savingInputs.isEmpty)
		#expect(reloads == 0)
	}

	@Test func writesShareTheOtherCardsQueueAndIncludeEachReload() async {
		let queue = SettingsWriteQueue()
		var operations: [String] = []
		let generic = ConfigSettingsModel(
			profilePath: "/profile", read: { operations.append("generic read"); return ConfigSettings(stored: [:], resolved: [:]) },
			write: { _, _ in operations.append("generic write"); return true }, writeQueue: queue)
		let agent = AgentSettingsModel(
			writes: queue, read: { settings() },
			write: { _, _ in operations.append("agent write"); return true },
			writeInput: { _, _, _ in true }, reloadScope: { operations.append("agent read") })
		agent.edit("template-file", "own.md")
		agent.commit("template-file")
		generic.edit("prepare-command", to: "mise install")
		generic.commit("prepare-command", whitespace: .trim)
		await queue.settled()
		#expect(operations == ["agent write", "agent read", "generic write", "generic read"])
	}

	@Test func unrelatedReloadsPreserveUncommittedDraftsAndMapRenamesUseOneWrite() async {
		let queue = SettingsWriteQueue()
		let entry = AgentSettingEntry(key: "repo.notes", stored: .text(value: "old"), resolved: .text(value: "old"), source: .profile)
		var writes: [(String?, String, String?)] = []
		let model = AgentSettingsModel(
			writes: queue, read: { AgentSettings(fields: settings().fields, inputs: [entry], inputsCleared: false) },
			write: { _, _ in true },
			writeInput: { old, key, value in writes.append((old, key, value)); return true }, reloadScope: {})
		await model.reload()
		model.select(.set, key: "template-file")
		model.edit("template-file", "unsaved.md")
		model.editInput(entry, key: "repo.other", value: "new")
		await model.reload()
		#expect(model.input("template-file") == "unsaved.md")
		#expect(model.inputDraft(entry).key == "repo.other")
		model.saveInput(entry)
		await queue.settled()
		#expect(writes.count == 1)
		#expect(writes[0].0 == "repo.notes")
		#expect(writes[0].1 == "repo.other")
		#expect(writes[0].2 == "new")
	}

	@Test func previewReadsSavedValuesOnlyAndRefreshesAfterAQueuedWrite() async {
		let queue = SettingsWriteQueue()
		var saved = "saved.md"
		var renders = 0
		weak var owner: AgentSettingsModel?
		let model = AgentSettingsModel(
			writes: queue, read: { settings(stored: .text(value: saved)) },
			write: { _, value in saved = value ?? "default.md"; return true },
			writeInput: { _, _, _ in true }, reloadScope: { await owner?.reload() },
			readPreview: { renders += 1; return .text(saved) })
		owner = model
		await model.reload()
		#expect(model.preview == .text("saved.md"))
		model.edit("template-file", "unsaved.md")
		#expect(model.preview == .text("saved.md"))
		#expect(renders == 1)
		model.commit("template-file")
		await queue.settled()
		#expect(model.preview == .text("unsaved.md"))
		#expect(renders == 2)
	}

	@Test func aNewPreviewOrFailureCannotBeReplacedByAnOlderRender() async throws {
		var first: CheckedContinuation<AgentPreview?, Never>?
		var renders = 0
		let model = AgentSettingsModel(
			writes: SettingsWriteQueue(), read: { settings() }, write: { _, _ in true },
			writeInput: { _, _, _ in true }, reloadScope: {},
			readPreview: {
				renders += 1
				if renders == 1 { return await withCheckedContinuation { first = $0 } }
				return .failure("missing template value: team")
			})
		let initial = Task { await model.reload() }
		try await eventually { first != nil }
		await model.reload()
		#expect(model.preview == .failure("missing template value: team"))
		first?.resume(returning: .text("old render"))
		await initial.value
		#expect(model.preview == .failure("missing template value: team"))
	}

	@Test func makingATemplateTheDefaultStoresItAndResetRemovesIt() async {
		let queue = SettingsWriteQueue()
		var saved: [String?] = []
		let model = AgentSettingsModel(
			writes: queue, read: { settings() }, write: { _, value in saved.append(value); return true },
			writeInput: { _, _, _ in true }, reloadScope: {})
		model.setDefaultTemplate(.init(scope: .profile, name: "Mine"))
		model.setDefaultTemplate(.init(scope: .builtIn, name: "Devora"))
		model.resetDefaultTemplate()
		await queue.settled()
		#expect(saved == ["profile/Mine", "built-in/Devora", nil])
	}
}
