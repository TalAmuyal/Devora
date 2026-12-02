@testable import AppShell
import Layers
import Testing

/// The Tab order, the keys and the focus sync every dialog shares (`DialogFocus.swift`).
@MainActor
struct DialogFocusTests {
	enum Control: Equatable { case field, cancel, submit }

	let order: [Control] = [.field, .cancel, .submit]
	let escape = KeyPress(keyCode: KeyCode.escape, characters: "\u{1B}")
	let enter = KeyPress(keyCode: KeyCode.returnKey, characters: "\r")
	let keypadEnter = KeyPress(keyCode: KeyCode.keypadEnter, characters: "\u{3}")
	let space = KeyPress(keyCode: KeyCode.space, characters: " ")
	let n = KeyPress(keyCode: 0x2D, characters: "n")
	let q = KeyPress(keyCode: 0x0C, characters: "q")

	@Test func tabGoesRoundTheControlsInOrderAndShiftTabBack() {
		#expect(FocusRing.next(after: Control.field, in: order, backward: false) == .cancel)
		#expect(FocusRing.next(after: Control.submit, in: order, backward: false) == .field)
		#expect(FocusRing.next(after: Control.field, in: order, backward: true) == .submit)
	}

	@Test func fromNoFocusTabGoesToTheFirstAndShiftTabToTheLast() {
		#expect(FocusRing.next(after: nil, in: order, backward: false) == .field)
		#expect(FocusRing.next(after: nil, in: order, backward: true) == .submit)
	}

	@Test func aDisabledButtonIsSkippedBothWays() {
		let enabled = { (control: Control) in control != .submit }
		#expect(FocusRing.next(after: Control.cancel, in: order, backward: false, available: enabled) == .field)
		#expect(FocusRing.next(after: Control.field, in: order, backward: true, available: enabled) == .cancel)
	}

	@Test func fromAControlThatJustBecameUnavailableTabStartsOver() {
		let enabled = { (control: Control) in control != .submit }
		#expect(FocusRing.next(after: Control.submit, in: order, backward: false, available: enabled) == .field)
	}

	@Test func withNothingAvailableTheFocusStays() {
		#expect(FocusRing.next(after: Control.cancel, in: order, backward: false) { _ in false } == .cancel)
	}

	@Test func escapeCancelsFromAFieldAndFromAButton() {
		#expect(DialogKeys.route(escape, focus: Control.field, inField: true, enter: .submit) == .cancel)
		#expect(DialogKeys.route(escape, focus: Control.cancel, inField: false, enter: .pressFocused) == .cancel)
	}

	@Test func enterSubmitsWhateverHasTheFocusUnlessTheDialogPressesTheFocusedButton() {
		for key in [enter, keypadEnter] {
			#expect(DialogKeys.route(key, focus: Control.cancel, inField: false, enter: .submit) == .submit)
			#expect(DialogKeys.route(key, focus: Control.cancel, inField: false, enter: .pressFocused) == .press(.cancel))
			#expect(DialogKeys.route(key, focus: Control.field, inField: true, enter: .pressFocused) == .submit)
		}
		#expect(DialogKeys.route(enter, focus: Control?.none, inField: false, enter: .pressFocused) == .swallow, "with nothing focused, Enter does nothing")
	}

	@Test func spacePressesTheFocusedButtonAndTypesInAField() {
		#expect(DialogKeys.route(space, focus: Control.submit, inField: false, enter: .submit) == .press(.submit))
		#expect(DialogKeys.route(space, focus: Control.field, inField: true, enter: .submit) == .pass)
	}

	@Test func aPlainKeyTypesInAFieldAndOnAButtonReachesNothingBeneath() {
		#expect(DialogKeys.route(n, focus: Control.field, inField: true, enter: .submit) == .pass)
		#expect(DialogKeys.route(n, focus: Control.cancel, inField: false, enter: .submit) == .swallow)
		#expect(DialogKeys.route(q, focus: Control.cancel, inField: false, enter: .submit) == .pass, "q goes on to the stack's dismissal")
	}

	@Test func aChordIsNeverTheDialogs() {
		let commandEnter = KeyPress(keyCode: KeyCode.returnKey, modifiers: .command, characters: "\r")
		#expect(DialogKeys.route(commandEnter, focus: Control.cancel, inField: false, enter: .submit) == .pass)
	}

	@Test func theModelsFocusReachesTheViewOnlyOnTheNextTurn() {
		var turns: [() -> Void] = []
		let sync = FocusSync<Control, Control?>(toField: { $0 == .field ? $0 : nil }, toModel: { $0 }, schedule: { turns.append($0) })
		var field: Control? = nil

		sync.modelChanged(to: .field) { field = $0 }
		#expect(field == nil, "not in the update that made the field")
		turns.forEach { $0() }
		#expect(field == .field)
	}

	@Test func aButtonTakesTheViewsFocusAwayFromTheField() {
		var turns: [() -> Void] = []
		let sync = FocusSync<Control, Control?>(toField: { $0 == .field ? $0 : nil }, toModel: { $0 }, schedule: { turns.append($0) })
		var field: Control? = .field

		sync.modelChanged(to: .submit) { field = $0 }
		turns.forEach { $0() }

		#expect(field == nil)
	}

	@Test func theViewsFocusReachesTheModelAtOnceUnlessItLeavesItAsItIs() {
		let sync = FocusSync<Control, Control?>(toField: { $0 == .field ? $0 : nil }, toModel: { $0 })
		var writes: [Control] = []

		sync.viewChanged(to: .field, model: .cancel) { writes.append($0) }
		sync.viewChanged(to: .field, model: .field) { writes.append($0) }
		sync.viewChanged(to: nil, model: .cancel) { writes.append($0) }

		#expect(writes == [.field], "the same value, and a field losing the focus to a button, write nothing")
	}
}
