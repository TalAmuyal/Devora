@testable import AppShell
import CoreBindings
import Layers
import Testing

/// The repo list's selection that Add Repo, New Task and New Agent share, as Ember's `RepoList` behaves.
struct RepoPickerTests {
	let enter = KeyPress(keyCode: KeyCode.returnKey, characters: "\r")
	let up = KeyPress(keyCode: KeyCode.upArrow, characters: "\u{F700}")
	let down = KeyPress(keyCode: KeyCode.downArrow, characters: "\u{F701}")

	func picker(_ mode: RepoListView.Mode, _ names: [String] = ["api", "web", "web-admin"], selected: Set<String> = []) -> RepoPicker {
		RepoPicker(mode: mode, repos: names.map(repo), selected: selected)
	}

	/// The picker's handling of `key`, out of `#expect`, which can't hold a mutation.
	func press(_ picker: inout RepoPicker, _ key: KeyPress) -> Bool {
		picker.handleListKey(key)
	}

	func repo(_ name: String) -> RepoInfo {
		RepoInfo(name: name, path: "/repos/\(name)", source: "auto-discovered")
	}

	@Test func theFilterKeepsTheReposWhoseNameContainsItIgnoringCaseAndTheSpacesAround() {
		var picker = picker(.multi)
		#expect(picker.active?.name == "api", "the first repo is active at once")

		picker.filter = " WEB "

		#expect(picker.visible.map(\.name) == ["web", "web-admin"])
		#expect(picker.active?.name == "web", "a new filter makes its first match the active one")
	}

	@Test func theSameFilterWrittenBackLeavesTheCursorWhereItIs() {
		var picker = picker(.single)
		picker.click(repo("web"))

		// What SwiftUI does as the focus leaves the filter field.
		let same = picker.filter
		picker.filter = same

		#expect(picker.active?.name == "web")
	}

	@Test func theArrowsMoveTheCursorAndStopAtEitherEnd() {
		var picker = picker(.single)

		#expect(press(&picker, up))
		#expect(picker.active?.name == "api")
		#expect(press(&picker, down))
		#expect(press(&picker, down))
		#expect(press(&picker, down))
		#expect(picker.active?.name == "web-admin")
	}

	@Test func activatingARowMovesTheCursorWithoutCheckingItWhileAClickDoesBoth() {
		var picker = picker(.multi)

		picker.activate(repo("web-admin"))
		#expect(picker.active?.name == "web-admin")
		#expect(picker.selected.isEmpty)

		picker.click(repo("web"))
		#expect(picker.active?.name == "web")
		#expect(picker.selected == ["/repos/web"])

		picker.click(repo("web"))
		#expect(picker.selected.isEmpty, "a second click unchecks it")
	}

	@Test func enterTogglesTheActiveRepoOfAMultiSelectList() {
		var picker = picker(.multi)

		#expect(press(&picker, down))
		#expect(press(&picker, enter))
		#expect(picker.selected == ["/repos/web"])
		#expect(press(&picker, enter))
		#expect(picker.selected.isEmpty)
	}

	@Test func aSingleSelectListChoosesItsActiveRowAndLeavesEnterToItsDialog() {
		var picker = picker(.single)

		picker.click(repo("web"))
		#expect(picker.isSelected(repo("web")))
		#expect(!picker.isSelected(repo("api")))
		#expect(picker.selected.isEmpty, "a single choice is the active row, not a checked set")
		#expect(!press(&picker, enter))
	}

	@Test func aCheckedRepoTheFilterHidesStaysCheckedAndEnterThenTogglesNothing() {
		var picker = picker(.multi)
		picker.click(repo("api"))

		picker.filter = "nothing"

		#expect(picker.visible.isEmpty)
		#expect(picker.active == nil)
		#expect(press(&picker, enter))
		#expect(picker.selected == ["/repos/api"])
		#expect(press(&picker, down), "the arrows are the list's even with nothing in it")
	}

	@Test func theCheckedPathsGoOutInTheProfilesOrder() {
		var picker = picker(.multi)
		picker.click(repo("web-admin"))
		picker.click(repo("api"))

		#expect(picker.selectedPaths == ["/repos/api", "/repos/web-admin"])
	}

	@Test func otherKeysAreTheDialogs() {
		var picker = picker(.multi)

		#expect(!press(&picker, KeyPress(keyCode: KeyCode.escape, characters: "\u{1B}")))
		#expect(!press(&picker, KeyPress(keyCode: KeyCode.space, characters: " ")))
		#expect(!press(&picker, KeyPress(keyCode: 0x2D, characters: "n")))
	}

	@Test func aCloneListsTheReposAgainWithTheCloneCheckedAndTheChecksStillThere() {
		var picker = picker(.multi, ["api", "web"], selected: ["/repos/api", "/repos/web"])

		picker.reposChanged(["api", "cloned"].map(repo), selecting: "/repos/cloned")

		#expect(picker.repos.map(\.name) == ["api", "cloned"])
		#expect(picker.selected == ["/repos/api", "/repos/cloned"], "a repo no longer listed isn't checked")
	}
}
