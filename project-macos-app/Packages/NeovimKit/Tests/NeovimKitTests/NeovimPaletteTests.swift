import AppKit
import Foundation
@testable import NeovimKit
import Testing
import TestSupport

/// What the editor is drawn on in the app: the composer's translucent fill.
var field: NSColor { .quaternarySystemFill }

struct NeovimPaletteTests {
	typealias RGB = NeovimPalette.RGB
	let white = RGB(red: 1, green: 1, blue: 1)
	let dark = RGB(red: 30 / 255, green: 30 / 255, blue: 30 / 255)

	@Test func aTintTooLightToReadIsDarkenedJustEnoughOnALightBackground() {
		let orange = RGB(red: 1, green: 141 / 255, blue: 40 / 255)
		let legible = NeovimPalette.legible(orange, on: white)
		#expect(legible.contrast(with: white) >= NeovimPalette.textContrast)
		#expect(legible.contrast(with: white) < NeovimPalette.textContrast + 0.1, "no darker than it takes")
		#expect(legible.luminance < orange.luminance)
	}

	@Test func aTintTooDarkToReadIsLightenedOnADarkBackground() {
		let indigo = RGB(red: 97 / 255, green: 85 / 255, blue: 245 / 255)
		let legible = NeovimPalette.legible(indigo, on: dark)
		#expect(legible.contrast(with: dark) >= NeovimPalette.textContrast)
		#expect(legible.luminance > indigo.luminance)
	}

	@Test func aLegibleColourIsLeftAsItIs() {
		let black = RGB(red: 0, green: 0, blue: 0)
		#expect(NeovimPalette.legible(black, on: white) == black)
	}

	@MainActor
	@Test func eachAppearanceResolvesToItsOwnColours() throws {
		let light = NeovimPalette.resolved(for: try #require(NSAppearance(named: .aqua)), background: field)
		let darkPalette = NeovimPalette.resolved(for: try #require(NSAppearance(named: .darkAqua)), background: field)
		#expect(!light.isDark)
		#expect(darkPalette.isDark)
		#expect(light.bg.luminance > 0.8)
		#expect(darkPalette.bg.luminance < 0.1)
		// The tints are legible against the field as it is drawn: its fill over the window's background.
		for palette in [light, darkPalette] {
			for tint in [palette.link, palette.orange, palette.teal, palette.purple, palette.indigo] {
				#expect(tint.contrast(with: palette.bg) >= NeovimPalette.textContrast - 0.01)
			}
			#expect(palette.fg.contrast(with: palette.bg) > 10)
		}
	}

	@MainActor
	@Test func aTranslucentBackgroundIsTakenOverTheWindowsBackground() throws {
		for name in [NSAppearance.Name.aqua, .darkAqua] {
			let appearance = try #require(NSAppearance(named: name))
			let onWindow = NeovimPalette.resolved(for: appearance, background: .windowBackgroundColor)
			let onField = NeovimPalette.resolved(for: appearance, background: field)
			#expect(onField.bg != onWindow.bg, "the fill shows on the window")
			#expect(onField.bg.contrast(with: onWindow.bg) < 1.2, "a faint step, not a different colour")
		}
	}
}

/// The palette in a real Neovim: at the start, after a change, and across a restart.
@MainActor
@Suite(.enabled(if: realNeovimAvailable, "no nvim on PATH"), .timeLimit(.minutes(1)))
struct NeovimEditorPaletteTests {
	let home = temporaryHome()
	let light = NeovimPalette.resolved(for: NSAppearance(named: .aqua)!, background: field)
	let dark = NeovimPalette.resolved(for: NSAppearance(named: .darkAqua)!, background: field)

	func startedEditor(palette: NeovimPalette) async throws -> NeovimPromptEditor {
		let editor = NeovimPromptEditor(spec: try testSpec(home: home), text: "hello", draftKey: nil, noticeLifetime: .untilCleared)
		editor.onFailure = { Issue.record("the editor failed: \($0)") }
		editor.setPalette(palette)
		editor.resize(cols: 40, rows: 10)
		try await eventually { editor.isReady }
		return editor
	}

	/// Neovim's background option and `Normal`'s background, as "#rrggbb".
	func colours(_ editor: NeovimPromptEditor) async -> (background: String, normal: String)? {
		guard let session = editor.session,
			let result = try? await session.request("nvim_exec_lua", [
				"return { vim.o.background, string.format('#%06x', vim.api.nvim_get_hl(0, { name = 'Normal' }).bg) }", [],
			]).array, result.count == 2, let background = result[0].string, let normal = result[1].string
		else { return nil }
		return (background, normal)
	}

	@Test func neovimStartsInThePalettesColoursBeforeItsFirstRedraw() async throws {
		var spec = try testSpec(home: home)
		spec.environment[NeovimPromptEditor.paletteEnvironmentKey] = dark.json
		let session = NeovimSession(spec: spec)
		var defaultBackgrounds: [UInt32] = []
		var flushed = false
		session.onRedraw = { events in
			for event in events {
				if case .defaultColorsSet(_, let bg, _) = event, !flushed { defaultBackgrounds.append(bg) }
				if case .flush = event { flushed = true }
			}
		}
		try await session.start(cols: 40, rows: 10)
		try await eventually { flushed }
		#expect(defaultBackgrounds.last == dark.bg.packed, "the first frame is already in the palette's colours")
		await session.kill()
	}

	@Test func aStartedEditorHasThePalettesColours() async throws {
		let editor = try await startedEditor(palette: dark)
		let started = await colours(editor)
		#expect(started?.background == "dark")
		#expect(started?.normal == "\(dark.bg)")
		await editor.shutdown()
	}

	@Test func aNewPaletteReachesARunningNeovim() async throws {
		let editor = try await startedEditor(palette: dark)
		editor.setPalette(light)
		try await eventually { await colours(editor)?.normal == "\(light.bg)" }
		#expect(await colours(editor)?.background == "light")
		await editor.shutdown()
	}

	@Test func aPaletteChangedWhileNeovimRestartsIsNotLost() async throws {
		let editor = try await startedEditor(palette: dark)
		let pid = try #require(editor.pid)
		editor.input(":cq<CR>")
		try await eventually { !editor.isReady }
		editor.setPalette(light)
		try await eventually { editor.isReady && editor.pid != pid }
		try await eventually { await colours(editor)?.normal == "\(light.bg)" }
		await editor.shutdown()
	}

	@Test func aFencedCodeBlockIsInOneColourWhateverItsLanguage() async throws {
		let editor = NeovimPromptEditor(
			spec: try testSpec(home: home), text: "```lua\nlocal s = \"quoted\"\n```", draftKey: nil, noticeLifetime: .untilCleared)
		editor.onFailure = { Issue.record("the editor failed: \($0)") }
		editor.setPalette(dark)
		editor.resize(cols: 40, rows: 10)
		let model = editor.model
		// `local` is a keyword and `"quoted"` a string to Lua's parser, which Neovim bundles.
		func foreground(row: Int, col: Int) -> UInt32? { model.highlights[model.grid[row, col].hl]?.fg }
		// After the line numbers' columns.
		func column(of text: String) -> Int? {
			let row = model.grid.rowText(1)
			return row.range(of: text).map { row.distance(from: row.startIndex, to: $0.lowerBound) }
		}
		try await eventually { column(of: "local s = \"quoted\"").map { foreground(row: 1, col: $0) != nil } == true }
		let start = try #require(column(of: "local"))
		#expect(foreground(row: 1, col: start) == dark.orange.packed)
		#expect(foreground(row: 1, col: start + 10) == dark.orange.packed)
		await editor.shutdown()
	}

	@Test func theCursorTakesTheAccentColour() async throws {
		let editor = try await startedEditor(palette: dark)
		let model = editor.model
		try await eventually { model.cursorMode.map { $0.attrID != 0 } == true }
		let attr = try #require(model.cursorMode.flatMap { model.highlights[$0.attrID] })
		#expect(attr.bg == dark.accent.packed)
		await editor.shutdown()
	}
}

/// What makes the grid ask for new colours: its appearance, and the system's colours changing under it (the accent
/// colour, Increase Contrast), which the tests announce themselves rather than change the Mac's settings.
@MainActor
struct GridViewPaletteTests {
	let editor = NeovimPromptEditor(
		spec: NeovimSpawnSpec(program: "/usr/bin/false", arguments: [], environment: [:], removedEnvironment: []),
		text: "", draftKey: nil, noticeLifetime: .untilCleared)

	@Test func theEditorsColoursFollowTheGridsAppearance() {
		let grid = GridView(editor: editor, identifier: "editor", background: field)
		for name in [NSAppearance.Name.darkAqua, .aqua] {
			let appearance = NSAppearance(named: name)!
			grid.appearance = appearance
			#expect(editor.palette == NeovimPalette.resolved(for: appearance, background: field))
		}
	}

	@Test(arguments: [
		(NotificationCenter.default, NSColor.systemColorsDidChangeNotification),
		(NSWorkspace.shared.notificationCenter, NSWorkspace.accessibilityDisplayOptionsDidChangeNotification),
	])
	func theEditorsColoursFollowTheSystemsColours(center: NotificationCenter, name: Notification.Name) {
		let grid = GridView(editor: editor, identifier: "editor", background: field)
		var changed = NeovimPalette.resolved(for: NSAppearance(named: .aqua)!, background: field)
		changed.accent = NeovimPalette.RGB(red: 1, green: 0, blue: 1)
		grid.resolvePalette = { _ in changed }
		center.post(name: name, object: nil)
		#expect(editor.palette == changed)
	}
}

/// What the vendored config draws (line numbers, the cursor line, whitespace marks, and render-markdown's headings,
/// code, lists and callouts) is in the palette's colours alone, in either appearance: nothing of Neovim's default
/// colourscheme shows through.
@MainActor
@Suite(.enabled(if: realNeovimAvailable, "no nvim on PATH"), .timeLimit(.minutes(1)))
struct NeovimConfigColoursTests {
	let home = temporaryHome()

	@Test(arguments: [NSAppearance.Name.aqua, .darkAqua])
	func everyColourDrawnIsThePalettes(appearance: NSAppearance.Name) async throws {
		let palette = NeovimPalette.resolved(for: try #require(NSAppearance(named: appearance)), background: field)
		let prompt = "# Title\n\n- [ ] to do\n- item\t \n\n> [!NOTE]\n> a note\n\n```\ncode\n```\nsome `inline` text\na speling mistake\n"
		let editor = NeovimPromptEditor(spec: try testSpec(home: home), text: prompt, draftKey: nil, noticeLifetime: .untilCleared)
		editor.onFailure = { Issue.record("the editor failed: \($0)") }
		editor.setPalette(palette)
		editor.resize(cols: 50, rows: 20)
		try await eventually { editor.isReady }
		let model = editor.model
		func drawn() -> Set<UInt32> {
			var colours = Set<UInt32>()
			for row in 0..<model.grid.height {
				for col in 0..<model.grid.width {
					guard let attr = model.highlights[model.grid[row, col].hl] else { continue }
					colours.formUnion([attr.fg, attr.bg, attr.sp].compactMap { $0 })
				}
			}
			return colours
		}
		// The callout rendered (its icon dropped, its word kept) is the last thing to show.
		try await eventually { (0..<model.grid.height).contains { model.grid.rowText($0).contains("Note") } }
		// So is the misspelt word's undercurl, which every prompt now has.
		try await eventually {
			(0..<model.grid.height).contains { row in
				(0..<model.grid.width).contains { model.highlights[model.grid[row, $0].hl]?.undercurl == true }
			}
		}
		let paletteColours = try #require(try JSONSerialization.jsonObject(with: Data(palette.json.utf8)) as? [String: String])
			.values.compactMap { $0.hasPrefix("#") ? UInt32($0.dropFirst(), radix: 16) : nil }
		#expect(drawn().subtracting(paletteColours).map { String(format: "#%06x", $0) }.sorted() == [])
		await editor.shutdown()
	}
}
