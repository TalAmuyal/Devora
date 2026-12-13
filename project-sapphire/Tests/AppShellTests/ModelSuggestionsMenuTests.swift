import AppKit
import Testing

@testable import AppShell
@testable import Store

/// The suggestions menu's ID column, counted from one glyph's advance, against the width typesetting gives.
struct ModelSuggestionsMenuTests {
	/// The model IDs Claude Code 2.1.312 offers (the core's fixture), the longest dated.
	static let ids = [
		"claude-fable-5", "claude-haiku-4-5-20251001", "claude-opus-4-6", "claude-opus-4-7", "claude-opus-4-8",
		"claude-opus-5", "claude-sonnet-4-6", "claude-sonnet-5", "opusplan",
	]

	@Test(arguments: ids)
	func theCountedWidthIsTheTypesetWidth(_ id: String) {
		let font = NSFont.monospacedSystemFont(ofSize: NSFont.systemFontSize, weight: .regular)
		let typeset = ceil((id as NSString).size(withAttributes: [.font: font]).width)
		#expect(ModelSuggestionsMenu.idColumnWidth([row(id)]) == typeset)
	}

	@Test func theColumnIsAsWideAsTheLongestID() {
		let rows = Self.ids.map(row)
		#expect(ModelSuggestionsMenu.idColumnWidth(rows) == ModelSuggestionsMenu.idColumnWidth([row("claude-haiku-4-5-20251001")]))
		#expect(ModelSuggestionsMenu.idColumnWidth([]) == 0)
	}

	private func row(_ id: String) -> ModelSuggestions.Row {
		ModelSuggestions.Row(section: .modelIDs, completion: id, name: id, modelID: id)
	}
}
