import Layers
import SwiftUI

/// The order Tab and Shift+Tab move a dialog's focus in: its controls in the order they're drawn, without those that
/// can't take the focus now (a disabled button, a field that isn't drawn), as a browser skips disabled controls.
enum FocusRing {
	/// The control after `current` in `order`, or before it when `backward`, wrapping around; from none, or from a
	/// control that isn't available, the first or the last. Unchanged when nothing is available.
	static func next<Focus: Equatable>(
		after current: Focus?, in order: [Focus], backward: Bool, available: (Focus) -> Bool = { _ in true }
	) -> Focus? {
		let ring = order.filter(available)
		guard !ring.isEmpty else { return current }
		guard let current, let index = ring.firstIndex(of: current) else {
			return backward ? ring.last : ring.first
		}
		return ring[(index + (backward ? ring.count - 1 : 1)) % ring.count]
	}
}

/// What a dialog's keys do, Ember's way: Escape cancels, Space presses the focused button, and Enter submits, or
/// presses the focused button when the dialog says so. Typing goes to the focused field, and on a button a plain key
/// nothing uses is swallowed, so that nothing beneath the dialog sees it; `q` and Tab go on to the stack.
enum DialogKeys {
	/// What Enter does on a button.
	enum Enter {
		/// It submits the dialog, whatever has the focus.
		case submit
		/// It presses the focused button; in a field it submits.
		case pressFocused
	}

	enum Action<Focus: Equatable>: Equatable {
		case cancel
		case submit
		case press(Focus)
		/// Consumed, doing nothing.
		case swallow
		/// Not the dialog's: a field types it, the stack dismisses on `q`, a chord goes to the menu.
		case pass
	}

	/// The action of `key` while `focus` has the focus, a text field when `inField`; no focus is neither a field nor a
	/// button.
	static func route<Focus: Equatable>(_ key: Layers.KeyPress, focus: Focus?, inField: Bool, enter: Enter) -> Action<Focus> {
		guard key.modifiers.isDisjoint(with: [.control, .option, .command]) else { return .pass }
		let button = inField ? nil : focus
		switch key.keyCode {
		case KeyCode.escape:
			return .cancel
		case KeyCode.returnKey, KeyCode.keypadEnter:
			switch enter {
			case .submit: return .submit
			case .pressFocused:
				if let button { return .press(button) }
				return focus == nil ? .swallow : .submit
			}
		case KeyCode.space where button != nil:
			return .press(button!)
		default:
			return !inField && key.isUnusedOnAPage ? .swallow : .pass
		}
	}
}

/// Keeps a model's focus and SwiftUI's `@FocusState` in step (`.syncedFocus`). The model's focus reaches the view on
/// the main actor's next turn, since a field made in the same update (a dialog a key opens, an input a choice reveals)
/// never gets a focus it's given then; the view's reaches the model at once. The model's focus may be wider than the
/// view's (a button the dialog draws as focused itself is no SwiftUI focus): `toField` maps it to the view's, and
/// `toModel` back, nil for a view focus that leaves the model's as it is (a field losing the focus to a button).
@MainActor
final class FocusSync<Model: Equatable, Field> {
	private let toField: (Model) -> Field
	private let toModel: (Field) -> Model?
	private let schedule: (@escaping @MainActor () -> Void) -> Void

	init(
		toField: @escaping (Model) -> Field, toModel: @escaping (Field) -> Model?,
		schedule: @escaping (@escaping @MainActor () -> Void) -> Void = { work in Task { @MainActor in work() } }
	) {
		self.toField = toField
		self.toModel = toModel
		self.schedule = schedule
	}

	/// The model's focus changed to `value`: `apply` gives the view its focus on the next turn.
	func modelChanged(to value: Model, apply: @escaping @MainActor (Field) -> Void) {
		let field = toField(value)
		schedule { apply(field) }
	}

	/// The view's focus changed to `value`: written to the model at once, unless it leaves the model's as it is.
	func viewChanged(to value: Field, model: Model, write: (Model) -> Void) {
		if let changed = toModel(value), changed != model { write(changed) }
	}
}

private struct SyncedFocus<Model: Equatable, Field: Hashable>: ViewModifier {
	@Binding var model: Model
	var field: FocusState<Field>.Binding
	let sync: FocusSync<Model, Field>

	func body(content: Content) -> some View {
		content
			.onChange(of: model, initial: true) { _, value in
				sync.modelChanged(to: value) { field.wrappedValue = $0 }
			}
			.onChange(of: field.wrappedValue) { _, value in
				sync.viewChanged(to: value, model: model) { model = $0 }
			}
	}
}

extension View {
	/// Keeps `model`, a model's focus, and `field`, the view's `@FocusState`, in step (`FocusSync`).
	func syncedFocus<Model: Equatable, Field: Hashable>(
		_ model: Binding<Model>, _ field: FocusState<Field>.Binding,
		toField: @escaping (Model) -> Field, toModel: @escaping (Field) -> Model?
	) -> some View {
		modifier(SyncedFocus(model: model, field: field, sync: FocusSync(toField: toField, toModel: toModel)))
	}

	/// The same, for a model whose focus is the view's.
	func syncedFocus<Value: Hashable>(_ model: Binding<Value>, _ field: FocusState<Value>.Binding) -> some View {
		syncedFocus(model, field, toField: { $0 }, toModel: { $0 })
	}
}
