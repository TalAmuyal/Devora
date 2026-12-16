import AppKit
import CoreBindings
import Layers
import NeovimKit
import Observation
import SwiftUI

/// The Neovim prompt editor in a composer, or why it fell back to the plain one. Neovim runs while the composer is
/// shown.
@MainActor
@Observable
final class NeovimComposerModel {
	private(set) var editor: NeovimPromptEditor?
	/// Why the plain editor is in Neovim's place.
	private(set) var failure: String?

	init(text: String, draftKey: String?, spec: () throws -> NeovimSpawnSpec) {
		do {
			let editor = NeovimPromptEditor(spec: try spec(), text: text, draftKey: draftKey, noticeLifetime: .standard)
			editor.onFailure = { [weak self] in self?.fail($0) }
			self.editor = editor
		} catch {
			fail(error)
		}
	}

	func shutdown() {
		guard let editor else { return }
		self.editor = nil
		Task { await editor.shutdown() }
	}

	private func fail(_ error: Error) {
		shutdown()
		failure = "Neovim couldn't start, so the plain editor is in its place: \(error)"
	}
}

struct NeovimComposer<Fallback: View>: View {
	@Binding var text: String
	let draftKey: String?
	let onSend: () -> Void
	let identifier: String
	let focus: ComposerFocus
	/// What the editor is drawn on, which it leaves showing.
	let background: NSColor
	@ViewBuilder let fallback: () -> Fallback
	@State private var model: NeovimComposerModel

	init(
		text: Binding<String>, draftKey: String?, onSend: @escaping () -> Void, identifier: String, focus: ComposerFocus, background: NSColor,
		spec: @MainActor () throws -> NeovimSpawnSpec, @ViewBuilder fallback: @escaping () -> Fallback
	) {
		_text = text
		self.draftKey = draftKey
		self.onSend = onSend
		self.identifier = identifier
		self.focus = focus
		self.background = background
		self.fallback = fallback
		_model = State(initialValue: NeovimComposerModel(text: text.wrappedValue, draftKey: draftKey, spec: spec))
	}

	var body: some View {
		Group {
			if let editor = model.editor {
				NeovimEditorView(editor: editor, identifier: identifier, background: background) { grid in
					focus.attach(grid)
				}
				.onAppear { connect(editor) }
				// One change: a reply composer moving to another conversation gets the other draft's key and text together,
				// and the text set before the key would be a change to the previous draft.
				.onChange(of: Draft(key: draftKey, text: text)) { _, new in editor.switchDraft(to: new.key, text: new.text) }
			} else {
				VStack(alignment: .leading, spacing: 4) {
					if let failure = model.failure {
						Text(failure).font(.caption).foregroundStyle(.secondary).lineLimit(2)
							.accessibilityIdentifier("\(identifier)-neovim-failure")
					}
					fallback()
				}
			}
		}
		.onDisappear { model.shutdown() }
	}

	private struct Draft: Equatable {
		var key: String?
		var text: String
	}

	/// The binding and `onSend` are the latest view's, read when the editor reports.
	private func connect(_ editor: NeovimPromptEditor) {
		let text = $text
		editor.onTextChange = { text.wrappedValue = $0 }
		editor.onSend = { sent in
			text.wrappedValue = sent
			onSend()
		}
	}
}

extension GridView: ComposerEditor, TextEditingView {
	func send(_ key: Layers.KeyPress) -> Bool {
		guard key.keyCode == KeyCode.returnKey || key.keyCode == KeyCode.keypadEnter else { return false }
		switch key.modifiers {
		case .control: return send(.control)
		case .command: return send(.command)
		default: return false
		}
	}

	/// Neovim has Escape and Return while it has the focus.
	var keepsEscape: Bool { window?.firstResponder === self }
}

extension NeovimSpawnSpec {
	/// The core's spec for the app, its editor's directories beside the app state.
	static func app() throws -> NeovimSpawnSpec {
		let resources = Bundle.main.resourcePath
		return NeovimSpawnSpec(
			try promptEditorSpec(resourcesDir: resources, statePath: try sapphireStatePath(resourcesDir: resources)))
	}

	init(_ spec: PromptEditorSpec) {
		self.init(
			program: spec.program, arguments: spec.args, environment: spec.env, removedEnvironment: spec.envRemove)
	}
}
