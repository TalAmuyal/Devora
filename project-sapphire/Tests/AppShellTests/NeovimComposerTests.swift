@testable import AppShell
import CoreBindings
import Foundation
import NeovimKit
import Testing
import TestSupport

/// A composer set to Neovim falls back to the plain editor, saying why, when Neovim can't start.
@MainActor
struct NeovimComposerTests {
	private struct NoSpec: Error {}

	@Test func withoutASpecTheComposerFallsBackToThePlainEditor() {
		let model = NeovimComposerModel(text: "draft", draftKey: nil) { throw NoSpec() }
		#expect(model.editor == nil)
		#expect(model.failure?.hasPrefix("Neovim couldn't start") == true)
	}

	@Test(arguments: ["/usr/bin/false", "/nonexistent/nvim"])
	func aNeovimThatCannotStartFallsBackToThePlainEditor(program: String) async throws {
		let model = NeovimComposerModel(text: "draft", draftKey: nil) {
			NeovimSpawnSpec(program: program, arguments: [], environment: [:], removedEnvironment: [])
		}
		let editor = try #require(model.editor)
		editor.resize(cols: 40, rows: 10)
		try await eventually { model.failure != nil }
		#expect(model.editor == nil)
		#expect(editor.text == "draft")
	}
}

private let nvimOnPath = ProcessInfo.processInfo.environment["PATH"]?.split(separator: ":")
	.contains { FileManager.default.isExecutableFile(atPath: "\($0)/nvim") } == true

/// The core's spec (`prompt_editor_spec`) starts an editor, which NeovimKit's own tests can't check: they can't link
/// the core. Fails rather than skips in CI, which has the pinned Neovim.
@MainActor
@Suite(.enabled(if: nvimOnPath || ProcessInfo.processInfo.environment["CI"] != nil, "no nvim on PATH"), .timeLimit(.minutes(1)))
struct NeovimComposerSpecTests {
	@Test func theCoresSpecStartsAnEditorThatSends() async throws {
		let dir = FileManager.default.temporaryDirectory.appending(path: "neovim-composer-\(UUID().uuidString)")
		var spec = NeovimSpawnSpec(
			try promptEditorSpec(resourcesDir: nil, statePath: dir.appending(path: "state.db").path, systemClipboard: false))
		// A minute, not the app's 10 s: this start shares the one main actor with every other suite.
		spec.startTimeout = .seconds(60)
		#expect(spec.environment["XDG_CONFIG_HOME"] == dir.appending(path: "neovim/config").path)
		let editor = NeovimPromptEditor(spec: spec, text: "draft", draftKey: nil, noticeLifetime: .standard)
		var sent: [String] = []
		editor.onSend = { sent.append($0) }
		editor.onFailure = { Issue.record("the editor failed: \($0)") }
		editor.resize(cols: 40, rows: 10)
		try await eventually { editor.isReady }
		editor.input(":wq<CR>")
		try await eventually { sent == ["draft"] }
		await editor.shutdown()
	}
}
