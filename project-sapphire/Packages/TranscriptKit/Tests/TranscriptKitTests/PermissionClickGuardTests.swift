import AppKit
import Testing

@testable import TranscriptKit

/// A clock a test moves: nothing here waits.
@MainActor
private final class TestClock {
	var now = ContinuousClock.now
	func advance(_ duration: Duration) { now += duration }
}

@MainActor
struct PermissionClickGuardTests {
	@Test func aClickInsideTheDelayIsDroppedAndOneAfterItAnswers() {
		let clock = TestClock()
		let clicks = PermissionClickGuard(delay: .milliseconds(500), now: { clock.now })
		clicks.noteShown("q1")
		#expect(!clicks.accepts("q1"))
		clock.advance(.milliseconds(499))
		#expect(!clicks.accepts("q1"))
		clock.advance(.milliseconds(1))
		#expect(clicks.accepts("q1"))
		// Shown again (scrolled away and back): its delay doesn't start over.
		clicks.noteShown("q1")
		#expect(clicks.accepts("q1"))
	}

	@Test func eachCardHasItsOwnDelay() {
		let clock = TestClock()
		let clicks = PermissionClickGuard(delay: .milliseconds(500), now: { clock.now })
		clicks.noteShown("q1")
		clock.advance(.milliseconds(400))
		clicks.noteShown("q2")
		clock.advance(.milliseconds(100))
		#expect(clicks.accepts("q1"))
		#expect(!clicks.accepts("q2"))
		clock.advance(.milliseconds(400))
		#expect(clicks.accepts("q2"))
	}

	/// A click can only reach buttons that are on screen, so one on a card the tracking missed starts its delay: the
	/// buttons are never dead.
	@Test func aClickOnACardNeverNotedStartsItsDelaySoTheNextOneWorks() {
		let clock = TestClock()
		let clicks = PermissionClickGuard(delay: .milliseconds(500), now: { clock.now })
		clock.advance(.seconds(30))
		#expect(!clicks.accepts("q1"), "dropped, as an early click")
		clock.advance(.milliseconds(500))
		#expect(clicks.accepts("q1"))
	}

	@Test func aQuestionThatIsGoneIsForgotten() {
		let clock = TestClock()
		let clicks = PermissionClickGuard(delay: .milliseconds(500), now: { clock.now })
		clicks.noteShown("q1")
		clock.advance(.seconds(1))
		clicks.keep(["q2"])
		#expect(!clicks.accepts("q1"), "asked again under the same ID, it is a card that just appeared")
	}

	@Test func theDelayIsTheConstantExceptWhereATestRunNamesAnother() {
		let normal = PermissionClickGuard.delay
		#expect(normal == .milliseconds(500))
		#expect(PermissionClickGuard.delay(in: [:]) == normal)
		#expect(PermissionClickGuard.delay(in: ["DEVORA_TEST_PERMISSION_CLICK_DELAY": "0"]) == normal, "only a test run may change it")
		let test = ["DEVORA_TEST_MODE": "1"]
		#expect(PermissionClickGuard.delay(in: test) == normal)
		#expect(PermissionClickGuard.delay(in: test.merging(["DEVORA_TEST_PERMISSION_CLICK_DELAY": "0"]) { $1 }) == .zero)
		#expect(PermissionClickGuard.delay(in: test.merging(["DEVORA_TEST_PERMISSION_CLICK_DELAY": "60"]) { $1 }) == .seconds(60))
		for garbage in ["soon", "-1", "inf", ""] {
			#expect(PermissionClickGuard.delay(in: test.merging(["DEVORA_TEST_PERMISSION_CLICK_DELAY": garbage]) { $1 }) == normal)
		}
	}
}

/// The transcript's cards under the guard: the delay counts from when a card's buttons are really on screen.
@MainActor
struct PermissionCardClickTests {
	private func item(_ sequence: UInt64, _ content: TranscriptContent) -> TranscriptItem {
		TranscriptItem(sequence: sequence, cliSession: "s", parentToolUseId: nil, state: .complete, content: content, createdAt: nil)
	}

	private func paragraphs(_ count: Int, from sequence: UInt64) -> [TranscriptItem] {
		(0..<count).map { item(sequence + UInt64($0), .assistant(text: "Reply \($0).\n\nWith a second paragraph.", model: nil)) }
	}

	private let question = PermissionQuestion(
		requestId: "q1", toolName: "Bash", toolUseId: "t2", inputJson: #"{"command":"custom-tool"}"#, decisionReason: "Ask rule",
		canAlwaysAllow: true, suggestedRulesJson: nil)

	private final class Shown {
		let window: NSWindow
		let view: TranscriptScrollView
		let clock: TestClock
		var answers: [String] = []

		init(window: NSWindow, view: TranscriptScrollView, clock: TestClock) {
			self.window = window
			self.view = view
			self.clock = clock
		}

		/// A click on the card's button, through the closure its buttons call.
		@MainActor
		func click(_ action: String = "allow") {
			let row = view.entries.firstIndex { if case .card = $0 { true } else { false } }!
			view.view(row).answer(action)
		}

		/// The card's row, in the table.
		@MainActor
		var cardRect: NSRect {
			view.table.rect(ofRow: view.entries.firstIndex { if case .card = $0 { true } else { false } }!)
		}
	}

	/// A transcript in an offscreen window: `before` replies, a tool call with its card, then `after` replies; `height`
	/// is the transcript's.
	private func shown(before: Int = 1, after: Int = 0, height: CGFloat = 400, onScreen: Bool = true) -> Shown {
		let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 600, height: 400), styleMask: [.titled], backing: .buffered, defer: false)
		window.isReleasedWhenClosed = false
		let clock = TestClock()
		let view = TranscriptScrollView(anchor: nil, clickGuard: PermissionClickGuard(delay: .milliseconds(500), now: { clock.now }))
		view.showsSystem = true
		view.hasVerticalScroller = false
		view.isOnScreen = onScreen
		view.frame = NSRect(x: 0, y: 0, width: 600, height: height)
		window.contentView!.addSubview(view)
		window.layoutIfNeeded()
		let shown = Shown(window: window, view: view, clock: clock)
		view.onAnswer = { [weak shown] _, action, _ in shown?.answers.append(action) }
		let tool = item(UInt64(before + 1), .tool(toolUseId: "t2", name: "Bash", inputJson: "{}", verdict: nil, result: nil))
		view.apply(paragraphs(before, from: 1) + [tool] + paragraphs(after, from: UInt64(before + 2)), questions: [question], generation: 3)
		window.layoutIfNeeded()
		view.noteShownCards()
		return shown
	}

	@Test func aCardOnScreenIgnoresClicksForHalfASecondThenAnswers() {
		let shown = shown()
		defer { shown.window.close() }
		shown.click()
		shown.clock.advance(.milliseconds(300))
		shown.click("always")
		shown.click("deny")
		#expect(shown.answers.isEmpty, "all three buttons take the delay")
		shown.clock.advance(.milliseconds(200))
		shown.click()
		#expect(shown.answers == ["allow"])
	}

	@Test func aCardThatArrivesScrolledOutOfViewStartsItsDelayWhenItScrollsIn() {
		// Following the bottom, the later rows push the card out of view at the top.
		let shown = shown(after: 40)
		defer { shown.window.close() }
		#expect(!shown.view.contentView.bounds.intersects(shown.cardRect), "the card is above what's visible")
		shown.clock.advance(.seconds(10))
		shown.view.noteShownCards()
		shown.view.contentView.setBoundsOrigin(NSPoint(x: 0, y: max(0, shown.cardRect.maxY - 300)))
		shown.view.noteShownCards()
		shown.click()
		#expect(shown.answers.isEmpty, "the time it spent out of view doesn't count")
		shown.clock.advance(.milliseconds(500))
		shown.click()
		#expect(shown.answers == ["allow"])
	}

	/// The buttons are the card's last line: a card whose top shows while they're below the fold hasn't appeared yet, and
	/// a resize that brings them in starts the delay, with no scroll.
	@Test func aCardCountsFromWhenItsButtonsAreOnScreenWhichAResizeCanBring() {
		let shown = shown(before: 20, after: 40, height: 300)
		defer { shown.window.close() }
		// Scrolled so that only the card's top third shows, at the bottom of the transcript.
		// The rows coming into view are measured as they do, which moves the card: place it until it stays.
		var top = NSPoint.zero
		for _ in 0..<5 {
			let card = shown.cardRect
			top = NSPoint(x: 0, y: card.minY + card.height / 3 - 300)
			shown.view.contentView.setBoundsOrigin(top)
		}
		let card = shown.cardRect
		shown.view.noteShownCards()
		#expect(shown.view.contentView.bounds.intersects(shown.cardRect), "part of the card shows")
		#expect(shown.view.contentView.bounds.maxY < shown.cardRect.maxY - TranscriptScrollView.cardButtonsHeight, "its buttons don't")
		shown.clock.advance(.seconds(10))
		// The transcript grows downward by the rest of the card, as a window made taller does.
		shown.view.frame.size.height = 300 + card.height
		shown.window.layoutIfNeeded()
		shown.view.contentView.setBoundsOrigin(top)
		#expect(shown.view.contentView.bounds.maxY >= shown.cardRect.maxY, "now the whole card shows")
		shown.view.noteShownCards()
		shown.click()
		#expect(shown.answers.isEmpty, "its buttons only now came on screen")
		shown.clock.advance(.milliseconds(500))
		shown.click()
		#expect(shown.answers == ["allow"])
	}

	/// In a tab that isn't showing, the table still calls its rows visible.
	@Test func aCardInATranscriptThatIsNotOnScreenStartsItsDelayWhenItIs() async throws {
		let shown = shown(onScreen: false)
		defer { shown.window.close() }
		shown.clock.advance(.seconds(10))
		shown.view.noteShownCards()
		shown.view.isOnScreen = true
		shown.view.noteShownCards()
		shown.click()
		#expect(shown.answers.isEmpty, "the time it spent behind another tab doesn't count")
		shown.clock.advance(.milliseconds(500))
		shown.click()
		#expect(shown.answers == ["allow"])
	}
}
