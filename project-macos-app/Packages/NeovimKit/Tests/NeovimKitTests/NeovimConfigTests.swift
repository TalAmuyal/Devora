import Foundation
@testable import NeovimKit
import Testing
import TestSupport

/// The vendored config against a real Neovim: it starts quietly with its plugins, keeps the clipboard to itself unless
/// the app asks for the system's, spell-checks, and renders the prompt's Markdown in symbols the grid's font has.
@MainActor
@Suite(.enabled(if: realNeovimAvailable, "no nvim on PATH"), .timeLimit(.minutes(1)))
struct NeovimConfigTests {
	let home = temporaryHome()

	func startedEditor(text: String, extraEnvironment: [String: String] = [:]) async throws -> NeovimPromptEditor {
		let editor = NeovimPromptEditor(
			spec: try testSpec(home: home, extraEnvironment: extraEnvironment), text: text, draftKey: nil,
			noticeLifetime: .untilCleared)
		editor.onFailure = { Issue.record("the editor failed: \($0)") }
		editor.resize(cols: 60, rows: 12)
		try await eventually { editor.isReady }
		return editor
	}

	func lua(_ editor: NeovimPromptEditor, _ code: String) async throws -> MsgPack? {
		try await editor.session?.request("nvim_exec_lua", [.string(code), []])
	}

	@Test func itStartsWithoutAMessageAndWithItsPlugins() async throws {
		let editor = try await startedEditor(text: "hello")
		let messages = try await lua(editor, "return vim.api.nvim_exec2('messages', { output = true }).output")
		#expect(messages?.string == "")
		#expect(try await lua(editor, "return vim.v.errmsg")?.string == "")
		let loaded = try await lua(editor, """
			return { vim.g.loaded_surround == 1, vim.g.loaded_targets ~= nil, package.loaded['render-markdown'] ~= nil }
			""")
		#expect(loaded?.array?.map(\.bool) == [true, true, true], "vim-surround, targets.vim and render-markdown")
		await editor.shutdown()
	}

	@Test func surroundAndTargetsEditAndVisualStarSearchesTheSelection() async throws {
		let editor = try await startedEditor(text: "one two\na, b, c")
		editor.input("gg0wysiw\"")
		try await eventually { editor.text == "one \"two\"\na, b, c" }
		editor.input("jfbci,X<Esc>")
		try await eventually { editor.text == "one \"two\"\na,X, c" }
		editor.input("gg0viw*")
		try await eventually { (try? await lua(editor, "return vim.fn.getreg('/')"))??.string == "\\Vone" }
		await editor.shutdown()
	}

	@Test func aYankStaysInTheEditorsOwnClipboard() async throws {
		let editor = try await startedEditor(text: "copied")
		editor.input("yy")
		try await eventually { (try? await lua(editor, "return vim.fn.getreg('+')"))??.string == "copied\n" }
		#expect(try await lua(editor, "return vim.g.clipboard.name")?.string == "devora-private")
		await editor.shutdown()
	}

	@Test func theAppAsksForTheSystemClipboard() async throws {
		// Nothing is yanked here: with the system's clipboard, that would replace what the Mac running the test holds.
		let editor = try await startedEditor(text: "", extraEnvironment: ["DEVORA_NVIM_SYSTEM_CLIPBOARD": "1"])
		#expect(try await lua(editor, "return vim.g.clipboard == nil and vim.env.DEVORA_NVIM_SYSTEM_CLIPBOARD == nil")?.bool == true)
		await editor.shutdown()
	}

	@Test func aMisspeltWordIsMarkedAndZgAddsItToTheWordList() async throws {
		let editor = try await startedEditor(text: "a speling mistake")
		#expect(try await lua(editor, "return vim.fn.spellbadword('speling')[1]")?.string == "speling")
		editor.input("0wzg")
		let wordList = home.appending(path: "XDG_CONFIG_HOME/nvim/spell/en.utf-8.add")
		try await eventually { (try? String(contentsOf: wordList, encoding: .utf8)) == "speling\n" }
		#expect(try await lua(editor, "return vim.fn.spellbadword('speling')[1]")?.string == "")
		await editor.shutdown()
	}

	@Test func zgAddsToTheWordListTheHostNamesAndBackToItsOwnWithoutOne() async throws {
		let named = home.appending(path: "words/en.utf-8.add")
		try FileManager.default.createDirectory(at: named.deletingLastPathComponent(), withIntermediateDirectories: true)
		let editor = NeovimPromptEditor(spec: try testSpec(home: home), text: "speling eror", draftKey: nil, noticeLifetime: .untilCleared)
		editor.onFailure = { Issue.record("the editor failed: \($0)") }
		// Named before Neovim starts: it takes it as it starts, and again after a restart.
		editor.setSpellFile(named.path)
		editor.resize(cols: 60, rows: 12)
		try await eventually { editor.isReady }
		editor.input("0zg")
		try await eventually { (try? String(contentsOf: named, encoding: .utf8)) == "speling\n" }
		editor.setSpellFile(nil)
		let own = home.appending(path: "XDG_CONFIG_HOME/nvim/spell/en.utf-8.add")
		// Keys reach Neovim ahead of the request that changes the list.
		try await eventually { (try? await lua(editor, "return vim.o.spellfile"))??.string == own.path }
		editor.input("wzg")
		try await eventually { (try? String(contentsOf: own, encoding: .utf8)) == "eror\n" }
		#expect((try? String(contentsOf: named, encoding: .utf8)) == "speling\n")
		await editor.shutdown()
	}

	@Test func aWordListNeovimRefusesIsLoggedAndTheEditorKeepsItsOwn() async throws {
		var logged: [String] = []
		// A parenthesis is outside Neovim's file-name characters: setting it raises E474.
		let refused = home.appending(path: "Dropbox (Personal)/en.utf-8.add")
		try FileManager.default.createDirectory(at: refused.deletingLastPathComponent(), withIntermediateDirectories: true)
		let own = home.appending(path: "XDG_CONFIG_HOME/nvim/spell/en.utf-8.add")
		let editor = NeovimPromptEditor(spec: try testSpec(home: home), text: "speling", draftKey: nil, noticeLifetime: .untilCleared)
		editor.onFailure = { Issue.record("the editor failed: \($0)") }
		editor.onWarning = { logged.append($0) }
		// Named before Neovim starts, where the list is an awaited request that would fail the start.
		editor.setSpellFile(refused.path)
		editor.resize(cols: 60, rows: 12)
		try await eventually { editor.isReady }
		try await eventually { logged.contains { $0.contains("refused the spell file") } }
		#expect(try await lua(editor, "return vim.o.spellfile")?.string == own.path)
		// Named again once it runs, where it is a notification whose error would show as output.
		logged = []
		editor.setSpellFile(nil)
		editor.setSpellFile(refused.path)
		try await eventually { logged.contains { $0.contains("refused the spell file") } }
		#expect(editor.model.messages.output == nil, "no error is shown")
		editor.input("0zg")
		try await eventually { (try? String(contentsOf: own, encoding: .utf8)) == "speling\n" }
		await editor.shutdown()
	}

	@Test func theMarkdownRendersInSymbolsTheGridsFontHas() async throws {
		// The cursor on the last, empty line: the line under it shows as typed.
		let editor = try await startedEditor(text: "# Title\n\n- [ ] to do\n- [x] done\n\n> [!IMPORTANT]\n> mind it\n")
		editor.input("G")
		let grid = { (0..<editor.model.grid.height).map { editor.model.grid.rowText($0) } }
		// Each symbol takes the place of its `- [ ]`, padded to keep the text where it was.
		func shown(_ symbol: String, _ text: String) -> Bool { grid().contains { $0.contains(symbol) && $0.contains(text) } }
		try await eventually { shown("☐", "to do") && shown("☑", "done") }
		#expect(grid().contains { $0.contains("# Title") })
		// A callout's label, its icon dropped, covers all of its `[!IMPORTANT]`, also while Neovim's highlighter, which
		// conceals the brackets, hasn't parsed the text yet: stopped, it conceals nothing.
		_ = try await lua(editor, "vim.treesitter.stop() vim.cmd.redraw()")
		let callout = try #require(grid().first { $0.contains("Important") })
		#expect(callout.trimmingCharacters(in: .whitespaces).hasSuffix("▋ Important"), "not \(callout)")
		#expect(!grid().joined().unicodeScalars.contains(where: Self.isPrivateUse))
		// Every symbol render-markdown may draw, not only these: its whole resolved config.
		let privateUse = try await lua(editor, """
			local found = {}
			local function walk(value, path)
				if type(value) == 'table' then
					for key, item in pairs(value) do walk(item, path .. '.' .. tostring(key)) end
				elseif type(value) == 'string' then
					for _, char in ipairs(vim.fn.split(value, '\\\\zs')) do
						local code = vim.fn.char2nr(char)
						if (code >= 0xE000 and code <= 0xF8FF) or code >= 0xF0000 then table.insert(found, path) break end
					end
				end
			end
			walk(require('render-markdown.state').config, 'config')
			return found
			""")
		#expect(privateUse?.array?.compactMap(\.string) == [])
		await editor.shutdown()
	}

	static func isPrivateUse(_ scalar: Unicode.Scalar) -> Bool {
		(0xE000...0xF8FF).contains(scalar.value) || scalar.value >= 0xF0000
	}
}
