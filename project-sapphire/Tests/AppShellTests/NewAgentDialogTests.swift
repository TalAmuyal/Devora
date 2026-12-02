@testable import AppShell
import CoreBindings
import Foundation
import Layers
import Store
import Testing

/// How the New Agent dialog's keys reach its repo list (`RepoPicker`, whose own logic `RepoPickerTests` covers).
@MainActor
@Suite(.timeLimit(.minutes(2)))
struct NewAgentDialogTests {
	let store: Store
	let enter = KeyPress(keyCode: KeyCode.returnKey, characters: "\r")
	let down = KeyPress(keyCode: KeyCode.downArrow, characters: "\u{F701}")

	init() throws {
		let log = try AppLog.open(path: FileManager.default.temporaryDirectory.appending(path: "new-agent-dialog-\(UUID()).log").path)
		store = Store(configPath: "/nonexistent/config.json", state: .inMemory, log: log)
	}

	func dialog() -> NewAgentDialogModel {
		NewAgentDialogModel(
			store: store, repos: ["api", "web"].map { RepoInfo(name: $0, path: "/repos/\($0)", source: "auto-discovered") },
			clearFocus: {})
	}

	@Test func theArrowsAndEnterInTheFilterCheckTheActiveRepoAndElsewhereEnterIsNotTheLists() {
		let model = dialog()
		model.focus = .filter

		#expect(model.handleKey(down))
		#expect(model.handleKey(enter))
		#expect(model.picker.selected == ["/repos/web"])

		model.focus = .name
		#expect(model.handleKey(enter), "Enter in the name creates, which needs a name first")
		#expect(model.picker.selected == ["/repos/web"], "the list keeps its checks")
		#expect(model.run == nil)
	}

	@Test func tabSkipsADisabledCreateAndSpaceOrEscapeOnCancelCloses() {
		let model = dialog()
		var closed = 0
		model.close = { closed += 1 }
		var order: [NewAgentDialogModel.Focus] = [model.focus]
		for _ in 0..<4 {
			model.cycleFocus(backward: false)
			order.append(model.focus)
		}
		#expect(order == [.name, .filter, .model, .cancel, .name], "with no name, Create is disabled, and Tab skips it")

		model.focus = .cancel
		#expect(model.handleKey(KeyPress(keyCode: KeyCode.space, characters: " ")))
		#expect(closed == 1)
		#expect(model.handleKey(KeyPress(keyCode: KeyCode.escape, characters: "\u{1B}")))
		#expect(closed == 2)
	}
}
