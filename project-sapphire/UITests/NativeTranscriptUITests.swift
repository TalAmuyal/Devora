import XCTest

/// The native transcript (ADR-014) under real input: following the bottom, and the wheel over it and its wide tables,
/// with its rows' accessibility elements where the rows are; a card answered by a click.
/// What the wheel only takes the view to (staying put while scrolled up, loading older history) is tested in process
/// (`TranscriptScrollViewTests`) and, through the whole app, by agent-chat.feature.
final class NativeTranscriptUITests: XCTestCase {
	/// Where the app writes its wheel and scrolling decisions (`DEVORA_WHEEL_TRACE`), attached when a wheel assertion fails.
	private var wheelTrace: URL?
	/// The name of the pasteboard the app copies to in this test, in place of the general one.
	private var copies: String?

	@MainActor
	func testTheWheelOverTheTranscriptAndItsWideTables() throws {
		let (app, editor, transcript) = try openAgent()

		// A code block's copy button shows while the pointer is over the block, and a click copies the block's text. The
		// row is one accessibility element, so the button has none of its own: it is at the block's top-right corner, which
		// is the row element's right edge, under the row's first line. The button's middle is 15 pt in and 37 down: change
		// these with the reply's layout (`TranscriptRow`'s line and spacing above the block) and the button's own size and
		// padding (`CodeBlockCopyButton`). The app copies to a pasteboard of this test's own, never the clipboard of whoever's
		// Mac this runs on.
		send("small-code", from: editor, in: app)
		let small = transcript.staticTexts.matching(NSPredicate(format: "value BEGINSWITH %@", "Small code:")).firstMatch
		XCTAssertTrue(small.waitToExist(timeout: 10), "The small code block must be in the transcript")
		let smallTop = try settledTop(after: ProcessInfo.processInfo.systemUptime, "the small code block's row")
		let corner = small.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: small.frame.width - 15, dy: 37))
		corner.hover()
		let clicked = ProcessInfo.processInfo.systemUptime
		corner.click()
		let pasteboard = NSPasteboard(name: NSPasteboard.Name(try XCTUnwrap(copies)))
		XCTAssertTrue(
			poll(timeout: 5) { pasteboard.string(forType: .string) == "echo 'copied  as written'" },
			"A click on the block's copy button copies exactly its text, not \(pasteboard.string(forType: .string) ?? "nothing") (clicked \(corner.screenPoint) in \(small.frame))")
		let afterClick = try settledTop(after: clicked, "the click")
		XCTAssertEqual(afterClick.top, smallTop.top, accuracy: 1, "The click must not scroll the transcript (\(afterClick))")

		// The fake agent answers `history:240` with 240 replies, "History turn 0" to "History turn 239": past the chat's
		// 200-row tail, in one turn rather than hundreds of typed prompts.
		let historySent = ProcessInfo.processInfo.systemUptime
		send("history:240", from: editor, in: app)
		_ = try settledTop(after: historySent, "the 240 replies")
		var view = try TranscriptSnapshot(transcript)
		if !view.shows("History turn 239") { attachTree(of: transcript) }
		XCTAssertTrue(view.shows("History turn 239"), "Following the bottom shows the newest reply, not \(view.inViewSummary)")
		capture(app, "Native transcript following the bottom")

		// Over a wide table, which scrolls only sideways (a code block wraps), the wheel still scrolls the transcript up and
		// down, and the table sideways.
		let wideSent = ProcessInfo.processInfo.systemUptime
		send("wide-table", from: editor, in: app)
		// A row is one accessibility element (its kind, then its text), so the table is found by its row's text.
		let code = transcript.staticTexts.matching(NSPredicate(format: "value BEGINSWITH %@", "Wide table:")).firstMatch
		XCTAssertTrue(code.waitToExist(timeout: 10), "The wide table must be in the transcript")
		// The new rows are still being measured after the turn ends, and their corrections move the transcript.
		let bottom = try settledTop(after: wideSent, "the wide table's row")
		// At an explicit point: scrolling the element itself, XCUITest picks its own point of the row, which is the row's
		// label at its top-left (the table's centre hit-tests to its own scroll view), not the table.
		// Up by 150 over the table's centre, then back down over the label: CI's small window keeps both points in view.
		// XCUITest's delta isn't points (150 moves the view about 85), so the check is that it moved, not how far.
		let centre = code.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
		let overBlock = "at \(centre.screenPoint), table frame \(code.frame), visible area \(transcript.frame)"
		let (scrolled, overBlockFrames) = try wheelScroll(
			"the wheel scroll over the table", aimed: overBlock, in: app, transcript,
			send: { centre.scrollWithPointer(byDeltaX: 0, deltaY: 150) }, landed: { $0 < bottom.top - 30 })
		XCTAssertLessThan(scrolled.top, bottom.top - 30, "A vertical scroll over a table must scroll the transcript up (\(overBlock); \(scrolled))\(overBlockFrames)")

		// The row's label is part of the transcript too. The row is one accessibility element, so the label has none of its
		// own to aim at: scrolling the element scrolls at XCUITest's own point for it, which is the label (the case that
		// failed in CI). The app's trace records the point and the view it hit.
		let overLabel = "XCUITest's own point for the row, table frame \(code.frame), visible area \(transcript.frame)"
		let (back, overLabelFrames) = try wheelScroll(
			"the wheel scroll over the row's label", aimed: overLabel, in: app, transcript,
			send: { code.scrollWithPointer(byDeltaX: 0, deltaY: -150) }, landed: { $0 > scrolled.top + 30 })
		XCTAssertGreaterThan(back.top, scrolled.top + 30, "A vertical scroll over a row's label must scroll the transcript down (\(overLabel); \(back))\(overLabelFrames)")

		try awaitDrawing(before: "the sideways scroll over the table")
		let sideways = ProcessInfo.processInfo.systemUptime
		code.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).scrollWithPointer(byDeltaX: -300, deltaY: 0)
		let afterSideways = try settledTop(after: sideways, "the sideways scroll")
		XCTAssertEqual(afterSideways.top, back.top, accuracy: 1, "A sideways scroll over a table must not scroll the transcript (\(afterSideways))")

		// Up through about half the 200-row tail (3,000 pt of its 5,000), so that the table reuses its cells for the rows coming
		// into view, and short of the top, where an older page would load.
		let (up, upFrames) = try wheelScroll(
			"the wheel scrolls up the tail", aimed: "the transcript's centre, 5 × 600", in: app, transcript,
			send: { for _ in 0..<5 { transcript.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).scrollWithPointer(byDeltaX: 0, deltaY: 600) } },
			landed: { $0 < afterSideways.top - 2_000 })
		capture(app, "Native transcript scrolled up")
		XCTAssertLessThan(up.top, afterSideways.top - 2_000, "The wheel must scroll the transcript up (\(up))\(upFrames)")
		view = try TranscriptSnapshot(transcript)
		// Accessibility sees only the rows within a screen of the view (`TranscriptTable`), not the whole 200-row tail,
		// which made every read of the transcript slow.
		XCTAssertLessThan(view.turns.count, 100, "Only the rows near the view are exposed, not \(view.turns.count)")
		// What a reused cell must not leave behind is a row's text twice, or at another row's place (the whole chat's rows
		// are checked in `TranscriptTableTests`).
		XCTAssertEqual(Set(view.turns.map(\.text)).count, view.turns.count, "No row text twice: \(view.turns.map(\.number).sorted())")
		let byNumber = view.turns.sorted { $0.number < $1.number }
		let misplaced = zip(byNumber, byNumber.dropFirst()).filter { $0.top >= $1.top }
		XCTAssertTrue(misplaced.isEmpty, "Every row's element at its row's place: \(misplaced.map { "\($0.number)@\(Int($0.top)) above \($1.number)@\(Int($1.top))" })")
	}

	/// A permission card's buttons answer its question, as its keys do: the card goes, and the turn goes on.
	@MainActor
	func testAPermissionCardIsAnsweredWithItsButton() throws {
		let (app, editor, transcript) = try openAgent()
		// The fake agent answers `permission` by asking to run Bash, with a suggested rule, and waits for the answer.
		submit("permission", from: editor, in: app)
		let card = transcript.groups["Permission request"]
		XCTAssertTrue(card.waitToExist(timeout: 15), "The question must show as a card")
		let rule = "Allow Bash(custom-tool), saved to localSettings"
		XCTAssertTrue(
			card.staticTexts.matching(NSPredicate(format: "value == %@ OR label == %@", rule, rule)).firstMatch.exists,
			"The suggested rule reads as a sentence")
		XCTAssertTrue(card.buttons["Always allow ⌘⇧Y"].exists, "A question that can always be allowed offers it")
		capture(app, "Native transcript permission card")
		card.buttons["Allow ⌘Y"].click()
		XCTAssertTrue(poll { !card.exists }, "Answering must remove the card")
		XCTAssertTrue(poll { !app.buttons["■ Stop"].firstMatch.exists }, "The turn must go on to its end once answered")
	}

	/// A card that has just appeared ignores clicks on its buttons, so a click meant for something else can't answer it,
	/// while its keys answer at once. The app's half second is made a minute here, since a real click has no timing.
	@MainActor
	func testACardThatJustAppearedIgnoresAClickAndItsKeyStillAnswers() throws {
		let (app, editor, transcript) = try openAgent(permissionClickDelay: 60)
		submit("permission", from: editor, in: app)
		let card = transcript.groups["Permission request"]
		XCTAssertTrue(card.waitToExist(timeout: 15), "The question must show as a card")
		card.buttons["Allow ⌘Y"].click()
		card.buttons["Deny ⌘N"].click()
		// An answer takes the card away within milliseconds; three seconds on, it is still there and the turn still waits.
		XCTAssertFalse(poll(timeout: 3) { !card.exists }, "The clicks must not have answered: the card is still there")
		XCTAssertTrue(app.buttons["■ Stop"].exists, "and the turn still waits for its answer")
		app.typeKey("y", modifierFlags: .command)
		XCTAssertTrue(poll { !card.exists }, "⌘Y answers at once")
		XCTAssertTrue(poll { !app.buttons["■ Stop"].firstMatch.exists }, "and the turn goes on to its end")
	}

	/// A drag from the middle of a reply's first paragraph to the middle of its last selects everything between, while the
	/// composer keeps the keys: typing goes on into it, and Command+C copies the selection, a blank line between its
	/// paragraphs. The app
	/// copies to a pasteboard of this test's own, never the clipboard of whoever's Mac this runs on.
	@MainActor
	func testADragSelectsAcrossAReplysParagraphsAndCommandCCopiesIt() throws {
		let (app, editor, transcript) = try openAgent()
		send("paragraphs", from: editor, in: app)
		let reply = transcript.staticTexts.matching(NSPredicate(format: "value BEGINSWITH %@", "First paragraph")).firstMatch
		XCTAssertTrue(reply.waitToExist(timeout: 10), "The reply must be in the transcript")
		// The row is one accessibility element, its text without one of its own: the points are in the row, at its first
		// line and its third paragraph's line (three lines of about 16 pt, 6 apart; change with the reply's layout).
		let origin = reply.coordinate(withNormalizedOffset: .zero)
		let start = origin.withOffset(CGVector(dx: 60, dy: 8))
		let end = origin.withOffset(CGVector(dx: 120, dy: 52))
		start.click(forDuration: 0.2, thenDragTo: end)

		editor.typeText("x")
		XCTAssertTrue(poll { (editor.value as? String) == "x" }, "Typing after a selection must still reach the composer, not \(editor.value ?? "nothing")")
		app.typeKey("c", modifierFlags: .command)
		let pasteboard = NSPasteboard(name: NSPasteboard.Name(try XCTUnwrap(copies)))
		XCTAssertTrue(
			poll(timeout: 5) {
				let copied = pasteboard.string(forType: .string) ?? ""
				// From inside the first paragraph to inside the last, through all of the second.
				return copied.contains("\n\nSecond paragraph, in the middle.\n\nThird") && !copied.hasPrefix("First paragraph") && !copied.hasSuffix("the end.")
			},
			"Command+C must copy what the drag selected, across the paragraphs, not \(pasteboard.string(forType: .string) ?? "nothing") (dragged \(start.screenPoint) to \(end.screenPoint) in \(reply.frame))")
		XCTAssertNotNil(pasteboard.data(forType: .rtf), "and as rich text too")
	}

	/// Launches the app, creates the "Echo" agent (the fake CLI) and focuses its editor.
	@MainActor
	private func openAgent(permissionClickDelay: Int = 0) throws -> (app: XCUIApplication, editor: XCUIElement, transcript: XCUIElement) {
		continueAfterFailure = false
		let scratch = FileManager.default.temporaryDirectory.appending(path: "sapphire-transcript-uitest-\(UUID().uuidString)")
		try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
		let app = XCUIApplication.underTest()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = try writeConfigWithAProfile(in: scratch).path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		try app.useTheFakeClaude(reportingIn: scratch)
		wheelTrace = scratch.appending(path: "wheel-trace.log")
		app.launchEnvironment["DEVORA_WHEEL_TRACE"] = wheelTrace?.path
		let copies = "devora-uitest-\(UUID().uuidString)"
		self.copies = copies
		app.launchEnvironment["DEVORA_TEST_PASTEBOARD"] = copies
		// A named pasteboard lives in the system until it is released.
		addTeardownBlock { NSPasteboard(name: NSPasteboard.Name(copies)).releaseGlobally() }
		app.setPermissionClickDelay(seconds: permissionClickDelay)
		app.launch()
		addTeardownBlock { @MainActor in
			if app.state != .notRunning {
				app.typeKey("q", modifierFlags: .command)
				XCTAssertTrue(app.wait(for: .notRunning, timeout: 10), "Quit must reap the fake agent before fixture removal")
			}
			if app.state == .notRunning { try? FileManager.default.removeItem(at: scratch) }
		}
		XCTAssertTrue(app.hubHeader.waitToExist(timeout: 10), "The launch hub must appear")
		app.typeKey("s", modifierFlags: .control)
		XCTAssertTrue(app.buttons["+ New Agent"].waitToExist(timeout: 10), "The Workspace Hub must show the agents")
		app.typeKey("n", modifierFlags: [])
		let name = app.textFields["new-agent-name"]
		XCTAssertTrue(name.waitToExist(timeout: 10), "The New Agent dialog must open")
		name.click()
		name.typeText("Echo")
		app.buttons["Create"].click()
		let editor = app.textViews["agent-prompt"].firstMatch
		XCTAssertTrue(editor.waitToExist(timeout: 15), "Creating an agent must open its editor")
		// `firstMatch`: the transcript is read dozens of times, and a query without it first checks the whole tree for a
		// second match (0.6 s a read here, against 0.05 s).
		let transcript = app.scrollViews["agent-transcript-scroll"].firstMatch
		XCTAssertTrue(transcript.waitToExist(timeout: 15), "The agent tab must show its transcript")
		editor.click()
		return (app, editor, transcript)
	}

	/// Where the transcript's top was (the app's own `bounds:` trace lines), and the line it was read from.
	struct Top: CustomStringConvertible {
		let top: CGFloat
		let line: String
		var description: String { "the transcript's top \(Int(top)), from the trace's last bounds line: \(line)" }
	}

	/// The transcript's top once it has held still after `start`, read from the app's trace and never from accessibility:
	/// reading a long transcript's accessibility tree takes the app's main thread half a second or more each time, which
	/// starves the window of the display frames a wheel's scroll is animated over. Still is no `bounds:` line for 0.5 s,
	/// over which the window drew (two `drawing:` lines with frames), so a frozen window isn't taken for a still one. With
	/// `moved`, only once a top that passes it was reached. After 15 s it returns the last top it saw, for the assertion to
	/// fail on.
	@MainActor
	private func settledTop(after start: TimeInterval, _ what: String, moved: ((CGFloat) -> Bool)? = nil) throws -> Top {
		var result: Top?
		_ = poll(timeout: 15) {
			let entries = traceEntries(since: 0)
			let bounds = entries.filter { $0.text.hasPrefix("bounds: ") }
			// No bounds line yet: the transcript hasn't moved from its top.
			result = bounds.last.flatMap { last in Self.top(of: last.text).map { Top(top: $0, line: last.text) } }
				?? Top(top: 0, line: "none yet, so still at its top")
			if let moved, !bounds.contains(where: { $0.stamp >= start && Self.top(of: $0.text).map(moved) == true }) { return false }
			let quietSince = max(start, bounds.last?.stamp ?? start)
			let drew = entries.filter { $0.stamp > quietSince && $0.text.hasPrefix("drawing: ") && !$0.text.hasPrefix("drawing: 0 ") }
			return ProcessInfo.processInfo.systemUptime - quietSince >= 0.5 && drew.count >= 2
		}
		return try XCTUnwrap(result, "The app's trace must be readable by \(what)")
	}

	/// The top a `bounds: top 7932.0, …` trace line gives.
	private static func top(of line: String) -> CGFloat? {
		guard line.hasPrefix("bounds: top ") else { return nil }
		return Double(line.dropFirst("bounds: top ".count).prefix { $0 != "," }).map { CGFloat($0) }
	}

	/// Sends `prompt` and waits for its turn to end.
	@MainActor
	private func send(_ prompt: String, from editor: XCUIElement, in app: XCUIApplication) {
		submit(prompt, from: editor, in: app)
		XCTAssertTrue(poll { (editor.value as? String) == "" && !app.buttons["■ Stop"].firstMatch.exists }, "\(prompt) must complete")
	}

	/// Sends `prompt`, without waiting for its turn.
	@MainActor
	private func submit(_ prompt: String, from editor: XCUIElement, in app: XCUIApplication) {
		editor.typeText(prompt)
		XCTAssertTrue(poll { app.buttons["Send"].firstMatch.isEnabled }, "The agent must be ready for \(prompt)")
		editor.typeKey(.return, modifierFlags: .command)
	}

	/// Polls `condition` every 50 ms for up to `timeout` seconds; XCTest's own expectations poll about once a second.
	@MainActor
	private func poll(timeout: TimeInterval = 15, _ condition: () -> Bool) -> Bool {
		let deadline = Date().addingTimeInterval(timeout)
		while !condition() {
			if Date() > deadline { return false }
			RunLoop.current.run(until: Date().addingTimeInterval(0.05))
		}
		return true
	}

	@MainActor
	private func capture(_ app: XCUIApplication, _ name: String) {
		let attachment = XCTAttachment(screenshot: app.windows.firstMatch.screenshot())
		attachment.name = name
		attachment.lifetime = .keepAlways
		add(attachment)
	}

	/// The runner, not the transcript, failed the test: the app's window got no display frames, which a wheel's scroll is
	/// animated over (`WheelTrace`). An infrastructure failure, which the PR's owner may re-run.
	struct RunnerProblem: Error, CustomStringConvertible {
		let description: String
	}

	/// Sends a wheel scroll once the window draws (`awaitDrawing`), and reads where it landed. A scroll that didn't land
	/// while one of its wheel events got 0 frames (the trace's `frames after the wheel`) was the runner's: it's sent once
	/// more, recorded as a retry, after the window draws again. Returns the landing and, for a scroll that didn't land, what
	/// the assertion's message adds: every wheel event's frame count, per attempt, and whether that was the runner.
	@MainActor
	private func wheelScroll(
		_ what: String, aimed aim: String, in app: XCUIApplication, _ transcript: XCUIElement,
		send: () -> Void, landed: @escaping (CGFloat) -> Bool
	) throws -> (Top, String) {
		var attempts: [[String]] = []
		while true {
			try awaitDrawing(before: what)
			let start = ProcessInfo.processInfo.systemUptime
			send()
			let result = try settledTop(after: start, what, moved: landed)
			if landed(result.top) { return (result, "") }
			let counts = wheelFrames(since: start)
			attempts.append(counts)
			let starved = counts.contains { $0.hasPrefix("0 in ") }
			if starved && attempts.count == 1 {
				// The one retry, and only for this measured case: a scroll that failed with frames arriving is the transcript's.
				let note = "Retried \(what): a wheel event of it got no display frames (\(counts.joined(separator: "; ")))"
				print(note)
				let attachment = XCTAttachment(string: note)
				attachment.name = "Wheel retry: \(what)"
				attachment.lifetime = .keepAlways
				add(attachment)
				continue
			}
			attachWheelEvidence(app, transcript, what, aim)
			let perAttempt = attempts.enumerated().map { "attempt \($0 + 1): \($1.joined(separator: "; "))" }.joined(separator: " / ")
			return (result, starved
				? ". Runner problem, not the transcript: a wheel event got no display frames to animate the scroll over (\(perAttempt))"
				: "; frames after each wheel event: \(perAttempt)")
		}
	}

	/// Waits, up to 10 s, until the app's window has drawn a frame since the wait began (the trace's `drawing:` heartbeat),
	/// so that a wheel goes to a window that can animate its scroll; a window that stays frozen is the runner problem, and
	/// no wheel is sent.
	@MainActor
	private func awaitDrawing(before what: String) throws {
		let start = ProcessInfo.processInfo.systemUptime
		let drew = poll(timeout: 10) {
			traceLines(since: start).contains { $0.hasPrefix("drawing: ") && !$0.hasPrefix("drawing: 0 ") }
		}
		guard drew else {
			throw RunnerProblem(description: "Runner problem, not the transcript: the window drew no frame for 10 s before \(what), so no wheel was sent (\(traceLines(since: start).filter { $0.hasPrefix("drawing: ") }.suffix(8).joined(separator: "; ")))")
		}
	}

	/// The frame counts the trace noted for each wheel event since `start` ("4 in 0.5 s, window visible true …").
	private func wheelFrames(since start: TimeInterval) -> [String] {
		traceLines(since: start).compactMap { line in
			line.hasPrefix("frames after the wheel: ") ? String(line.dropFirst("frames after the wheel: ".count)) : nil
		}
	}

	/// The app's wheel trace from `start` on, each line without its time stamp. The app stamps lines with the system's
	/// uptime, the clock this process reads too.
	private func traceLines(since start: TimeInterval) -> [String] {
		traceEntries(since: start).map(\.text)
	}

	private func traceEntries(since start: TimeInterval) -> [(stamp: TimeInterval, text: String)] {
		let trace = wheelTrace.flatMap { try? String(contentsOf: $0, encoding: .utf8) } ?? ""
		return trace.split(separator: "\n").compactMap { line in
			let parts = line.split(separator: " ", maxSplits: 1)
			guard parts.count == 2, let stamp = TimeInterval(parts[0]), stamp >= start else { return nil }
			return (stamp, String(parts[1]))
		}
	}

	/// What a failed wheel assertion needs: where the scroll was aimed, the app's own wheel and scrolling decisions
	/// (`DEVORA_WHEEL_TRACE`), the transcript's accessibility tree and a screenshot.
	@MainActor
	private func attachWheelEvidence(_ app: XCUIApplication, _ transcript: XCUIElement, _ what: String, _ aim: String) {
		let aimed = XCTAttachment(string: aim)
		aimed.name = "Where \(what) was aimed"
		aimed.lifetime = .keepAlways
		add(aimed)
		let trace = XCTAttachment(string: (wheelTrace.flatMap { try? String(contentsOf: $0, encoding: .utf8) }) ?? "(no wheel trace)")
		trace.name = "The app's wheel decisions"
		trace.lifetime = .keepAlways
		add(trace)
		attachTree(of: transcript)
		capture(app, "After \(what)")
	}

	/// The transcript's accessibility tree, as XCUITest sees it: what a failure about where its rows are needs.
	@MainActor
	private func attachTree(of transcript: XCUIElement) {
		let dump = XCTAttachment(string: transcript.debugDescription)
		dump.name = "Transcript accessibility tree"
		dump.lifetime = .keepAlways
		add(dump)
	}
}

/// The transcript as one accessibility snapshot: reading each element's frame separately costs a round trip per element,
/// which over hundreds of rows takes minutes.
///
/// A text can be in the snapshot more than once (a row's stale copy near the visible area), so every occurrence is kept,
/// and the one in view is the one that counts.
private struct TranscriptSnapshot {
	struct Turn {
		let text: String
		let frame: CGRect
		var top: CGFloat { frame.minY }
		var number: Int { Int(text.dropFirst("History turn ".count)) ?? 0 }
	}

	/// The transcript's visible area, and the turns it has (in view or not), with their frames.
	let visibleArea: CGRect
	let turns: [Turn]

	@MainActor
	init(_ scrollView: XCUIElement) throws {
		let snapshot = try scrollView.snapshot()
		visibleArea = snapshot.frame
		var turns: [Turn] = []
		func walk(_ element: XCUIElementSnapshot) {
			// A row is one element: its kind as the label, its text as the value.
			let text = element.value as? String ?? element.label
			if text.hasPrefix("History turn ") {
				turns.append(Turn(text: text, frame: element.frame))
			}
			element.children.forEach(walk)
		}
		walk(snapshot)
		self.turns = turns
	}

	private func inView(_ turn: Turn) -> Bool {
		visibleArea.contains(CGPoint(x: turn.frame.midX, y: turn.frame.midY))
	}

	private var turnsInView: [Turn] { turns.filter(inView) }

	func shows(_ text: String) -> Bool { turnsInView.contains { $0.text == text } }

	/// The turns in view, top to bottom, as `<number>@<top>`: what a failure shows.
	var inViewSummary: String { turnsInView.sorted { $0.top < $1.top }.map { "\($0.number)@\(Int($0.top))" }.joined(separator: ", ") }
}

