@testable import AppShell
import CoreBindings
import Foundation
import Store
import Testing

/// The section picker the New Agent dialog and an agent's instructions sheet share, over a real core and real inventories.
@MainActor
struct SectionPickerTests {
	/// A global config beside a global inventory, and a profile with its own, each with one entry.
	private func inventories() throws -> (store: Store, profile: String) {
		let root = FileManager.default.temporaryDirectory.appending(path: "section-picker-\(UUID())")
		let profile = root.appending(path: "Work")
		for folder in [root.appending(path: "sections"), profile.appending(path: "sections")] {
			try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
		}
		try "{}".write(to: root.appending(path: "config.json"), atomically: true, encoding: .utf8)
		try "## Review\n\nRead it whole.\n".write(to: root.appending(path: "sections/Review.md"), atomically: true, encoding: .utf8)
		try String(repeating: "x", count: 9 * 1024).write(to: profile.appending(path: "sections/Guidelines.md"), atomically: true, encoding: .utf8)
		let log = try AppLog.open(path: root.appending(path: "app.log").path)
		return (Store(configPath: root.appending(path: "config.json").path, state: .inMemory, log: log), profile.path)
	}

	@Test func sectionsAreAddedOnceMovedAndRemovedEachChangeAnnounced() async throws {
		let (store, profile) = try inventories()
		let picker = SectionPickerModel(store: store, profilePath: profile)
		await picker.reload()
		var changes = 0
		picker.changed = { changes += 1 }
		let review = PromptSectionLink(scope: .global, name: "Review")
		let guidelines = PromptSectionLink(scope: .profile, name: "Guidelines")

		picker.add(review)
		picker.add(guidelines)
		picker.add(review)
		#expect(picker.sections == [review, guidelines], "an entry is picked once")
		#expect(picker.addable(.global).isEmpty && picker.addable(.profile).isEmpty)
		picker.move(at: 1, by: -1)
		#expect(picker.sections == [guidelines, review])
		picker.move(at: 0, by: -1)
		#expect(picker.sections == [guidelines, review], "the first can't move up")
		// A drop lands before the section it's on, or last past the end; onto itself or just after, it stays.
		picker.move(from: 0, to: 2)
		#expect(picker.sections == [review, guidelines])
		picker.move(from: 1, to: 0)
		#expect(picker.sections == [guidelines, review])
		picker.move(from: 0, to: 1)
		#expect(picker.sections == [guidelines, review])
		picker.remove(at: 0)
		#expect(picker.sections == [review])
		#expect(changes == 6)

		picker.intro = .own("You review.")
		#expect(picker.pickedSize == UInt64("## Review\n\nRead it whole.\n".utf8.count + "You review.".utf8.count))
		#expect(picker.ownIntro == "You review." && picker.introEntry == nil)
		picker.intro = .entry(guidelines)
		#expect(picker.entry(guidelines)!.size! > picker.budget, "over the budget, which the picker warns of")

		// What's stored loads without announcing a change.
		picker.load(intro: .none, sections: [])
		#expect(changes == 8)
	}

	@Test func aLinkNamedOtherwiseThanItsFileIsItsEntryAsTheCoreComparesNames() async throws {
		let (store, profile) = try inventories()
		let picker = SectionPickerModel(store: store, profilePath: profile)
		await picker.reload()
		// A link whose name differs from the file's in case, as one written by hand or on another disk may.
		let link = PromptSectionLink(scope: .global, name: "review")
		picker.load(intro: .none, sections: [link])

		#expect(picker.entry(link)?.name == "Review")
		#expect(picker.addable(.global).isEmpty, "the entry it links to isn't offered again")
		picker.add(PromptSectionLink(scope: .global, name: "Review"))
		#expect(picker.sections == [link])
	}

	@Test func theInstructionsLineSaysWhatEachMissingSectionRendersAs() {
		let now = Date(timeIntervalSince1970: 1_000_000)
		let text = AgentInstructionsLine.missingText(
			[
				ChatMissingSection(name: "Checklist", global: false, why: "~/notes.md is missing.", keptFrom: 1_000_000 - 2 * 86_400 - 3 * 3_600),
				ChatMissingSection(name: "Never", global: true, why: "There's no section named \"Never\".", keptFrom: nil),
			], now: now)
		#expect(
			text
				== "Prompt sections can't be read: \"Checklist\" (~/notes.md is missing.) keeps the text it read 2d 3h ago; \"Never\" (There's no section named \"Never\".) was never read, so it's left out.")
	}
}
