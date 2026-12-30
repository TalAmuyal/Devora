@testable import AppShell
import CoreBindings
import Foundation
import Store
import Testing

@MainActor
struct ModalDialogTests {
	private func surfaces() throws -> Surfaces {
		let log = try AppLog.open(path: FileManager.default.temporaryDirectory.appending(path: "modal-\(UUID()).log").path)
		return Surfaces(store: Store(configPath: "/nonexistent/config.json", state: .inMemory, log: log))
	}

	private func ask(_ title: String) -> AppShell.Confirmation {
		AppShell.Confirmation(title: title, intro: "", confirmLabel: "OK")
	}

	/// A dialog's slot holds it while its layer is up; closing it clears the slot only while the slot still holds it, so
	/// a dialog opened over it keeps its own.
	@Test func closingADialogClearsOnlyItsOwnSlot() throws {
		let surfaces = try surfaces()
		surfaces.confirm(ask("First")) {}
		let first = try #require(surfaces.dialog)
		surfaces.confirm(ask("Second")) {}
		let second = try #require(surfaces.dialog)
		#expect(first !== second)

		first.cancel()
		#expect(surfaces.dialog === second, "the first one closing leaves the second's slot alone")
		second.cancel()
		#expect(surfaces.dialog == nil)
		#expect(surfaces.windowStack.find(ConfirmationDialogModel.layerName) == nil)
	}
}
