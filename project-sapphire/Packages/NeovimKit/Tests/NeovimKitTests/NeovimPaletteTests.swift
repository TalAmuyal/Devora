import AppKit
import Foundation
@testable import NeovimKit
import Testing
import TestSupport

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
		let light = NeovimPalette.resolved(for: try #require(NSAppearance(named: .aqua)))
		let darkPalette = NeovimPalette.resolved(for: try #require(NSAppearance(named: .darkAqua)))
		#expect(!light.isDark)
		#expect(darkPalette.isDark)
		#expect(light.bg.luminance > 0.9)
		#expect(darkPalette.bg.luminance < 0.1)
		for palette in [light, darkPalette] {
			for tint in [palette.link, palette.orange, palette.teal, palette.purple, palette.indigo] {
				#expect(tint.contrast(with: palette.bg) >= NeovimPalette.textContrast - 0.01)
			}
			#expect(palette.fg.contrast(with: palette.bg) > 10)
		}
	}
}

/// The palette in a real Neovim: at the start, after a change, and across a restart.
@MainActor
@Suite(.enabled(if: realNeovimAvailable, "no nvim on PATH"), .timeLimit(.minutes(1)))
struct NeovimEditorPaletteTests {
	let home = temporaryHome()
	let light = NeovimPalette.resolved(for: NSAppearance(named: .aqua)!)
	let dark = NeovimPalette.resolved(for: NSAppearance(named: .darkAqua)!)

	func startedEditor(palette: NeovimPalette) async throws -> NeovimPromptEditor {
		let editor = NeovimPromptEditor(spec: try testSpec(home: home), text: "hello", noticeLifetime: .untilCleared)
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

	@Test func theCursorTakesTheAccentColour() async throws {
		let editor = try await startedEditor(palette: dark)
		let model = editor.model
		try await eventually { model.cursorMode.map { $0.attrID != 0 } == true }
		let attr = try #require(model.cursorMode.flatMap { model.highlights[$0.attrID] })
		#expect(attr.bg == dark.accent.packed)
		await editor.shutdown()
	}
}
