import AppKit
import CoreBindings
import Layers
import NeovimKit
import Observation
import Store
import SwiftUI

/// The Neovim prompt editor in a composer, or why it fell back to the plain one. Neovim runs while the composer is
/// shown.
///
/// It follows what it shows and completes (`NeovimComposerInputs`) from its owner's state itself (`Following`): a skipped
/// draft switch would leave the editor on the previous conversation's draft, saving what the user types into it.
@MainActor
@Observable
final class NeovimComposerModel {
	private(set) var editor: NeovimPromptEditor?
	/// Why the plain editor is in Neovim's place.
	private(set) var failure: String?
	@ObservationIgnored private var following: Following?
	@ObservationIgnored private let inputs: @MainActor () -> NeovimComposerInputs
	/// What the editor shows and completes now.
	@ObservationIgnored private var applied: NeovimComposerInputs

	/// The editor starts from the owner's inputs as they are; nothing follows them until `start`, since SwiftUI may build
	/// the model more than once, and a throwaway's follower would switch its own editor's draft (`Following`).
	init(inputs: @escaping @MainActor () -> NeovimComposerInputs, spec: () throws -> NeovimSpawnSpec) {
		self.inputs = inputs
		let first = inputs()
		applied = first
		do {
			let editor = NeovimPromptEditor(spec: try spec(), text: first.text, draftKey: first.draftKey, noticeLifetime: .standard)
			editor.onFailure = { [weak self] in self?.fail($0) }
			editor.completionSource = first.completion?.source
			editor.setSpellFile(first.spellFile)
			self.editor = editor
		} catch {
			fail(error)
		}
	}

	/// Follows the owner's inputs from now on, starting with any change since the editor was made. Called by the view
	/// that shows the editor; a second call does nothing.
	func start() {
		guard following == nil, let editor else { return }
		following = Following(inputs) { [weak self] new in
			guard let self else { return }
			// One call: moving to another conversation gives the other draft's key and text together, and the text set
			// before the key would be a change to the previous draft.
			if new.draftKey != applied.draftKey || new.text != applied.text { editor.switchDraft(to: new.draftKey, text: new.text) }
			if new.completion != applied.completion { editor.completionSource = new.completion?.source }
			if new.spellFile != applied.spellFile { editor.setSpellFile(new.spellFile) }
			applied = new
		}
	}

	func shutdown() {
		following?.cancel()
		guard let editor else { return }
		self.editor = nil
		Task { await editor.shutdown() }
	}

	private func fail(_ error: Error) {
		shutdown()
		failure = "Neovim couldn't start, so the plain editor is in its place: \(error)"
	}
}

/// What a Neovim composer shows and completes, as its owner's state has them.
struct NeovimComposerInputs: Equatable {
	/// Which draft the text is, whose undo history and cursor the editor keeps between runs.
	var draftKey: String?
	var text: String
	/// What `/` and `@` complete to; none completes nothing.
	var completion: ComposerCompletion?
	/// The word list `zg` adds to; none is Devora's own.
	var spellFile: String?
}

/// Which agent a composer's prompt completes `/` and `@` for, and the store that asks the core.
struct ComposerCompletion: Equatable {
	let profilePath: String
	let agent: String
	let store: Store

	static func == (a: Self, b: Self) -> Bool { a.profilePath == b.profilePath && a.agent == b.agent && a.store === b.store }

	var source: PromptCompletionSource {
		{ [profilePath, agent, store] request in
			let kind: PromptCompletionKind = switch request.kind {
			case .command: .command
			case .path: .path
			}
			return await store.promptCompletions(profilePath: profilePath, agent: agent, kind: kind, typed: request.typed)
				.map { PromptCompletion(word: $0.word, description: $0.description, hint: $0.hint) }
		}
	}
}

struct NeovimComposer<Fallback: View>: View {
	/// Where what the user writes goes; what the editor shows comes from the model's inputs.
	let text: Binding<String>
	let onSend: () -> Void
	let identifier: String
	let focus: ComposerFocus
	/// What the editor is drawn on, which it leaves showing.
	let background: NSColor
	@ViewBuilder let fallback: () -> Fallback
	@State private var model: NeovimComposerModel

	/// `inputs` reads the owner's state, which the composer follows for as long as it's shown: the owner's model, which
	/// lives as long as the composer, rather than values that are only right for the view that passed them.
	init(
		text: Binding<String>, inputs: @escaping @MainActor () -> NeovimComposerInputs,
		onSend: @escaping () -> Void, identifier: String,
		focus: ComposerFocus, background: NSColor, spec: @MainActor () throws -> NeovimSpawnSpec,
		@ViewBuilder fallback: @escaping () -> Fallback
	) {
		self.text = text
		self.onSend = onSend
		self.identifier = identifier
		self.focus = focus
		self.background = background
		self.fallback = fallback
		_model = State(initialValue: NeovimComposerModel(inputs: inputs, spec: spec))
	}

	var body: some View {
		Group {
			if let editor = model.editor {
				NeovimEditorView(editor: editor, identifier: identifier, background: background) { grid in
					focus.attach(grid, neovim: editor)
				}
				.onAppear { connect(editor) }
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

	/// `onSend` is the first view's, as connected when the editor appears.
	private func connect(_ editor: NeovimPromptEditor) {
		model.start()
		editor.onTextChange = { [text] in text.wrappedValue = $0 }
		editor.onSend = { [text] sent in
			text.wrappedValue = sent
			onSend()
		}
	}
}

extension GridView: ComposerEditor, TextEditingView {
	func handle(_ key: Layers.KeyPress) -> Bool {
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
	/// The core's spec for the app, its editor's directories beside the app state. Yank and put use the system's
	/// clipboard, except under the UI tests, which must not replace what the Mac running them holds.
	@MainActor static func app() throws -> NeovimSpawnSpec {
		let resources = Bundle.main.resourcePath
		return NeovimSpawnSpec(
			try promptEditorSpec(
				resourcesDir: resources, statePath: try sapphireStatePath(resourcesDir: resources),
				systemClipboard: !TestBridge.isEnabled))
	}

	init(_ spec: PromptEditorSpec) {
		self.init(
			program: spec.program, arguments: spec.args, environment: spec.env, removedEnvironment: spec.envRemove)
	}
}
