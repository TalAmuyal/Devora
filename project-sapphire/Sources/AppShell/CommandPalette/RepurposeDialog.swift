import Layers
import SwiftUI

@MainActor
@Observable
final class RepurposeDialogModel {
	static let layerName = "repurpose-dialog"
	enum Focus: CaseIterable { case title, cancel, confirm }
	var title: String
	var focus = Focus.title {
		didSet { if focus != .title { clearFocus() } }
	}
	@ObservationIgnored var submit: (String) -> Void = { _ in }
	@ObservationIgnored var close: () -> Void = {}
	@ObservationIgnored var clearFocus: () -> Void = {}

	init(title: String) { self.title = title }
	/// A disabled Repurpose (a blank title) is skipped, as a browser skips disabled controls.
	func cycleFocus(backward: Bool) {
		focus = FocusRing.next(after: focus, in: Focus.allCases, backward: backward) { $0 != .confirm || canConfirm } ?? focus
	}
	var canConfirm: Bool { !title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
	func confirm() {
		let value = title.trimmingCharacters(in: .whitespacesAndNewlines)
		if !value.isEmpty { close(); submit(value) }
	}
	func handleKey(_ key: Layers.KeyPress) -> Bool {
		switch DialogKeys.route(key, focus: focus, inField: focus == .title, enter: .pressFocused) {
		case .cancel: close()
		case .submit: confirm()
		case .press(let button): button == .cancel ? close() : confirm()
		case .swallow: break
		case .pass: return false
		}
		return true
	}
}

struct RepurposeDialogView: View {
	@Bindable var model: RepurposeDialogModel
	@FocusState private var focused: Bool

	var body: some View {
		RepoDialogFrame(identifier: RepurposeDialogModel.layerName, onBackdropClick: model.close) {
			Text("Repurpose Workspace").font(.title3.weight(.semibold))
			TextField("Task title", text: $model.title).textFieldStyle(.roundedBorder)
				.focused($focused).accessibilityIdentifier("repurpose-title")
			HStack {
				Spacer()
				DialogButton(title: "Cancel", isFocused: model.focus == .cancel, action: model.close)
				DialogButton(title: "Repurpose", isFocused: model.focus == .confirm, tint: .accentColor, action: model.confirm)
					.disabled(!model.canConfirm)
			}
		}
		.syncedFocus($model.focus, $focused, toField: { $0 == .title }, toModel: { $0 ? .title : nil })
	}
}
