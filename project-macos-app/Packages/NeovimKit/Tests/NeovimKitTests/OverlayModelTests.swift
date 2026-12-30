import Foundation
@testable import NeovimKit
import Testing

/// Neovim's messages as notices and an output panel, by the rules of `:help ui-messages`.
struct MessageAreaTests {
	let start = ContinuousClock.now
	var area = MessageArea(lifetime: .standard)

	mutating func show(
		_ text: String, kind: String = "echo", replaceLast: Bool = false, append: Bool = false, id: String? = nil,
		after seconds: Int = 0
	) {
		area.show(kind: kind, text: text, replaceLast: replaceLast, append: append, id: id, at: start + .seconds(seconds))
	}

	var noticeTexts: [String] { area.notices.map(\.text) }
	var outputTexts: [String]? { area.output?.entries.map(\.text) }

	@Test mutating func aMessageWithTheIdOfAVisibleOneReplacesIt() {
		show("Indexing 10%", kind: "progress", id: "7")
		show("other")
		show("Indexing 60%", kind: "progress", id: "7")
		#expect(noticeTexts == ["Indexing 60%", "other"])
	}

	@Test mutating func appendContinuesTheLatestMessageAndReplaceLastReplacesIt() {
		show("one")
		show("two")
		show(" more", append: true)
		show("three", replaceLast: true)
		#expect(noticeTexts == ["one", "three"])
		show(" and more", append: true)
		#expect(noticeTexts == ["one", "three and more"])
	}

	@Test mutating func onlyTheNewestNoticesShow() {
		for n in 1...5 { show("\(n)") }
		#expect(area.visibleNotices.map(\.text) == ["3", "4", "5"])
	}

	@Test(arguments: ["list_cmd", "shell_cmd", "shell_out", "shell_err", "shell_ret"])
	mutating func listingsAndShellOutputGoToTheOutputPanel(kind: String) {
		show("  1 %a   \"Devora prompt\"", kind: kind)
		#expect(outputTexts == ["  1 %a   \"Devora prompt\""])
		#expect(area.notices.isEmpty)
	}

	@Test mutating func aMessageOfMoreThanThreeLinesGoesToTheOutputPanelAndTheRestFollowsIt() {
		show("short")
		show("1\n2\n3\n4")
		show("after it")
		#expect(noticeTexts == ["short"])
		#expect(outputTexts == ["1\n2\n3\n4", "after it"])
	}

	@Test mutating func shellLineEndsAndTrailingNewlinesAreNotShown() {
		show(":!echo a\r\n", kind: "shell_cmd")
		show("a\nb\n", kind: "shell_out")
		#expect(outputTexts == [":!echo a", "a\nb"])
	}

	@Test mutating func returnSpaceAndEscapeAreSpentClosingTheOutputPanel() {
		for key in ["<CR>", " ", "<Esc>"] {
			show("listing", kind: "list_cmd")
			let swallowed = area.keyPressed(key)
			#expect(swallowed, "\(key) is swallowed")
			#expect(area.output == nil)
		}
	}

	@Test mutating func anyOtherKeyClosesTheOutputPanelAndGoesOnAsACommand() {
		show("listing", kind: "list_cmd")
		let jSwallowed = area.keyPressed("j")
		#expect(!jSwallowed)
		#expect(area.output == nil)
		let returnSwallowed = area.keyPressed("<CR>")
		#expect(!returnSwallowed, "with the panel closed, keys aren't swallowed")
	}

	@Test mutating func historyReplacesTheOutputPanel() {
		show("listing", kind: "list_cmd")
		area.showHistory([(kind: "echomsg", text: "first"), (kind: "emsg", text: "E492: Not an editor command: x")])
		#expect(outputTexts == ["first", "E492: Not an editor command: x"])
		#expect(area.output?.entries.map(\.severity) == [.info, .error])
	}

	@Test mutating func aConfirmListStaysThroughTheKeysThatAnswerItUntilThePromptEnds() {
		show("Change \"helo\" to:\n 1 \"hello\"\n 2 \"halo\"\n 3 \"help\"", kind: "confirm")
		let digitSwallowed = area.keyPressed("1")
		#expect(!digitSwallowed)
		let returnSwallowed = area.keyPressed("<CR>")
		#expect(!returnSwallowed)
		#expect(outputTexts?.count == 1)
		area.promptEnded()
		#expect(area.output == nil)
	}

	@Test mutating func aShortConfirmMessageStaysUntilThePromptEnds() {
		show("Sure?", kind: "confirm")
		show("other")
		area.expire(at: start + .seconds(3600))
		#expect(noticeTexts == ["Sure?"])
		area.promptEnded()
		#expect(area.notices.isEmpty)
	}

	@Test mutating func noticesFadeTogetherAfterTheLastOneArrivesAndErrorsAndWarningsStayLonger() {
		show("info")
		show("bad", kind: "emsg", after: 2)
		show("careful", kind: "wmsg", after: 3)
		#expect(area.nextDeadline == start + .seconds(7))
		area.expire(at: start + .seconds(6))
		#expect(noticeTexts == ["info", "bad", "careful"])
		area.expire(at: start + .seconds(7))
		#expect(noticeTexts == ["bad", "careful"])
		#expect(area.nextDeadline == start + .seconds(11))
		area.expire(at: start + .seconds(11))
		#expect(area.notices.isEmpty)
		#expect(area.nextDeadline == nil)
	}

	@Test mutating func clearingTheNoticesLeavesTheOutputPanelForItsKey() {
		show("info")
		show("listing", kind: "list_cmd")
		area.clearNotices()
		#expect(area.notices.isEmpty)
		#expect(outputTexts == ["listing"])
	}
}

@MainActor
struct NeovimEditorModelOverlayTests {
	let model = NeovimEditorModel(noticeLifetime: .untilCleared)

	func chunks(_ text: String) -> [StyledChunk] { [StyledChunk(hl: 0, text: text)] }

	func message(_ text: String, kind: String = "echo") -> RedrawEvent {
		.msgShow(kind: kind, content: chunks(text), replaceLast: false, append: false, id: nil)
	}

	func cmdline(_ text: String, level: Int) -> RedrawEvent {
		.cmdlineShow(content: chunks(text), pos: text.utf8.count, firstc: level == 1 ? ":" : "=", prompt: "", indent: 0, level: level)
	}

	@Test func anEmptyMessageAloneInItsBatchClearsTheNotices() {
		model.apply([message("one"), .flush])
		model.apply([message("", kind: "empty"), message("two"), .flush])
		#expect(model.messages.notices.map(\.text) == ["one", "two"], "not alone: it clears nothing")
		model.apply([message("", kind: "empty"), .cmdlineHide(level: 1), .flush])
		#expect(model.messages.notices.isEmpty)
	}

	@Test func anInnerCommandLineShowsUntilItIsHidden() {
		model.apply([cmdline("let x = ", level: 1), cmdline("1 + 1", level: 2), .flush])
		#expect(model.cmdline?.text == "1 + 1")
		model.apply([.cmdlineHide(level: 2), .flush])
		#expect(model.cmdline?.text == "let x = ")
	}

	@Test func theCommandLineEndingEndsItsConfirmMessage() {
		model.apply([message("Sure?", kind: "confirm"), cmdline("", level: 1), .flush])
		model.apply([.cmdlineHide(level: 1), .flush])
		#expect(model.messages.notices.isEmpty)
	}

	@Test func aMultiLineCommandShowsItsLinesUntilItEnds() {
		model.apply([.cmdlineBlockShow(lines: ["function! F()"]), .cmdlineBlockAppend(line: "  return 1"), .flush])
		#expect(model.cmdlineBlock == ["function! F()", "  return 1"])
		model.apply([.cmdlineBlockHide, .flush])
		#expect(model.cmdlineBlock.isEmpty)
	}

	@Test func thePopupMenuScrollsOnlyAsFarAsItTakesToKeepTheSelectionInView() {
		let items = (0..<30).map { PopupItem(id: $0, word: "item\($0)", kind: "", menu: "") }
		model.apply([.popupmenuShow(items: items, selected: 20, row: 1, col: 0, grid: 1), .flush])
		#expect(model.popup?.visibleItems.map(\.id) == Array(9...20))
		model.apply([.popupmenuSelect(selected: 12), .flush])
		#expect(model.popup?.visibleItems.first?.id == 9, "still in view: no scrolling")
		model.apply([.popupmenuSelect(selected: 3), .flush])
		#expect(model.popup?.visibleItems.map(\.id) == Array(3...14))
		model.apply([.popupmenuSelect(selected: -1), .flush])
		#expect(model.popup?.visibleItems.first?.id == 3, "nothing selected: it stays")
	}

	@Test func errorsAndWarningsAreAnnouncedAndOtherMessagesAreNot() {
		var announced: [String] = []
		model.onAnnouncement = { announced.append($0.text) }
		model.apply([message("hi"), message("bad", kind: "emsg"), message("careful", kind: "wmsg"), .flush])
		#expect(announced == ["bad", "careful"])
	}

	@Test func whatNeovimShowedGoesWithIt() {
		model.apply([message("hi"), message("listing", kind: "list_cmd"), cmdline("e", level: 1), .flush])
		model.removeOverlays()
		#expect(!model.hasOverlay)
		#expect(model.cmdline == nil)
	}
}

struct PopupPlacementTests {
	let bounds = CGRect(x: 0, y: 0, width: 400, height: 300)
	let menu = CGSize(width: 120, height: 100)

	func origin(anchorY: CGFloat, x: CGFloat = 50, prefersAbove: Bool = false) -> CGPoint {
		PopupPlacement.origin(
			of: menu, anchor: CGRect(x: x, y: anchorY, width: 8, height: 16), in: bounds, prefersAbove: prefersAbove)
	}

	@Test func itGoesUnderTheCursorWhenItFits() {
		#expect(origin(anchorY: 100) == CGPoint(x: 50 - PopupPlacement.textInset, y: 116))
	}

	@Test func itGoesAboveTheCursorWhenThereIsNoRoomBelow() {
		#expect(origin(anchorY: 250).y == 150)
	}

	@Test func theCommandLinesCompletionPrefersAbove() {
		#expect(origin(anchorY: 150, prefersAbove: true).y == 50)
		#expect(origin(anchorY: 40, prefersAbove: true).y == 56, "no room above: below")
	}

	@Test func whenNeitherSideFitsItTakesTheRoomierOneAndStaysInBounds() {
		let tall = CGSize(width: 120, height: 280)
		let y = PopupPlacement.origin(of: tall, anchor: CGRect(x: 0, y: 200, width: 8, height: 16), in: bounds, prefersAbove: false).y
		#expect(y == 0)
	}

	@Test func itStaysWithinTheBoundsHorizontally() {
		#expect(origin(anchorY: 100, x: 390).x == 280)
		#expect(origin(anchorY: 100, x: 4).x == 0)
	}
}
