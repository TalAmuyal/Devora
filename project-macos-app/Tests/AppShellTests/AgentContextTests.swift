import CoreBindings
import Foundation
import Testing

@testable import AppShell

@MainActor
struct AgentContextTests {
	let english = Locale(identifier: "en_US")

	@Test func aKnownContextShowsItsShareAndTheFullNumbers() {
		let context = ChatContext(usedTokens: 150534, windowTokens: 1_000_000, thresholdPercent: 80, defaultThresholdPercent: 80, ownThresholdPercent: nil, compaction: .idle)
		let widget = AgentContextWidget(context: context, locale: english)
		#expect(widget.text == "15.1%")
		#expect(widget.tooltip == "150,534 / 1,000,000 tokens · compaction at 80%")
		#expect(widget.accessibilityValue == "15.1%, 150,534 / 1,000,000 tokens · compaction at 80%")
	}

	@Test func theLocaleFormatsTheShareAndTheCountsAlike() {
		let context = ChatContext(usedTokens: 150534, windowTokens: 1_000_000, thresholdPercent: 80, defaultThresholdPercent: 80, ownThresholdPercent: nil, compaction: .idle)
		let widget = AgentContextWidget(context: context, locale: Locale(identifier: "de_DE"))
		#expect(widget.text == "15,1%")
		#expect(widget.tooltip == "150.534 / 1.000.000 tokens · compaction at 80%")
	}

	@Test func theCompactionThresholdFillsTheRing() {
		let halfway = ChatContext(usedTokens: 400_000, windowTokens: 1_000_000, thresholdPercent: 80, defaultThresholdPercent: 80, ownThresholdPercent: nil, compaction: .idle)
		#expect(AgentContextWidget(context: halfway, locale: english).ringFraction == 0.5)
		let past = ChatContext(usedTokens: 900_000, windowTokens: 1_000_000, thresholdPercent: 80, defaultThresholdPercent: 80, ownThresholdPercent: nil, compaction: .idle)
		#expect(AgentContextWidget(context: past, locale: english).ringFraction == 1)
	}

	@Test func usageBeyondTheWindowStopsAtAFullWindow() {
		let context = ChatContext(usedTokens: UInt64.max, windowTokens: 200000, thresholdPercent: 80, defaultThresholdPercent: 80, ownThresholdPercent: nil, compaction: .idle)
		let widget = AgentContextWidget(context: context, locale: english)
		#expect(widget.fraction == 1)
		#expect(widget.ringFraction == 1)
		#expect(widget.text == "100.0%")
	}

	@Test func unknownUsageSaysItIsWaiting() {
		let widget = AgentContextWidget(context: nil, locale: english)
		#expect(widget.fraction == nil)
		#expect(widget.ringFraction == 0)
		#expect(widget.text == "TBD")
		#expect(widget.tooltip == "Waiting for context usage")
		#expect(widget.accessibilityValue == "unknown, Waiting for context usage", "VoiceOver says what the screen's TBD means")
	}

	@Test func anUnknownWindowKeepsTheReportedUsage() {
		let context = ChatContext(usedTokens: 150534, windowTokens: 0, thresholdPercent: 75, defaultThresholdPercent: 75, ownThresholdPercent: nil, compaction: .idle)
		let widget = AgentContextWidget(context: context, locale: english)
		#expect(widget.fraction == nil)
		#expect(widget.ringFraction == 0)
		#expect(widget.text == "TBD")
		#expect(widget.tooltip == "150,534 tokens · window size not known yet")
	}

	/// An agent with its own threshold (`own`), else following its profile's.
	func context(
		used: UInt64 = 300_000, own: UInt8? = 65, profile: UInt8 = 80, compaction: CompactionProgress = .idle
	) -> ChatContext {
		ChatContext(
			usedTokens: used, windowTokens: 1_000_000, thresholdPercent: own ?? profile, defaultThresholdPercent: profile,
			ownThresholdPercent: own, compaction: compaction)
	}

	func presentation(
		_ context: ChatContext?, phase: ChatPhase = .running, pauseRequested: Bool = false, globallyPaused: Bool = false,
		turnRunning: Bool = false
	) -> AgentContextPresentation {
		AgentContextPresentation(
			context: context, phase: phase, pauseRequested: pauseRequested, globallyPaused: globallyPaused,
			turnRunning: turnRunning, locale: english)
	}

	@Test func anAgentsOwnThresholdShowsBesideItsProfilesInTheTooltipAndTheNote() {
		let widget = AgentContextWidget(context: context(), locale: english)
		#expect(widget.overridden)
		#expect(widget.tooltip == "300,000 / 1,000,000 tokens · compaction at 65% for this agent (profile: 80%)")
		#expect(presentation(context()).thresholdNote == "This agent only · profile default is 80%")
		#expect(presentation(context(own: nil)).thresholdNote == "The profile's default")
		#expect(!AgentContextWidget(context: context(own: nil), locale: english).overridden)
	}

	@Test func anOwnThresholdEqualToTheProfilesStillShowsAsTheAgentsOwn() {
		// Stored for the agent, so a later change to the profile's doesn't reach it: Reset has something to clear.
		let pinned = presentation(context(own: 80))
		#expect(pinned.overridden)
		#expect(pinned.thresholdNote == "This agent only · profile default is 80%")
		#expect(AgentContextWidget(context: context(own: 80), locale: english).overridden)
	}

	@Test func theSliderSpansTheCoresRange() {
		#expect(AgentContextPresentation.thresholds == 10...90)
	}

	@Test func anOwnThresholdStoredBeforeTheRangeShowsAtItsLimitAndSaysWhy() {
		// The core uses a stored 100 as 90, and a stored 3 as 10, and keeps what's stored.
		let high = presentation(context(own: 100).with(threshold: 90))
		#expect(high.sliderValue == 90)
		#expect(high.thresholdNote == "Set to 100%, used as 90%: the threshold goes from 10% to 90%")
		let low = presentation(context(own: 3).with(threshold: 10))
		#expect(low.sliderValue == 10)
		#expect(low.thresholdNote == "Set to 3%, used as 10%: the threshold goes from 10% to 90%")
	}

	@Test func itSaysWhenTheNextCompactionHappens() {
		#expect(presentation(context()).compactsAt == "Compacts at 65% · 650,000 tokens")
		// Lowered under the usage on an idle agent: nothing starts until a turn ends.
		#expect(presentation(context(used: 700_000)).compactsAt == "Compacts after the next turn")
	}

	@Test func compactNowStartsNowOrAfterTheRunningTurn() {
		let idle = presentation(context())
		#expect(idle.compactAction == .now)
		#expect(idle.compactTitle == "Compact Now")
		let busy = presentation(context(), turnRunning: true)
		#expect(busy.compactAction == .afterTurn)
		#expect(busy.compactTitle == "Compact After This Turn")
	}

	@Test func aCompactionAskedForOrUnderWayCanNotBeAskedForAgain() {
		let requested = presentation(context(compaction: .requested), turnRunning: true)
		#expect(requested.compactAction == .none)
		#expect(requested.compactTitle == "Compacts After This Turn")
		let underway = presentation(context(compaction: .underway), turnRunning: true)
		#expect(underway.compactAction == .none)
		#expect(underway.compactTitle == "Compacting…")
		#expect(underway.compactHelp == "A compaction is under way")
	}

	@Test func anAgentThatIsntRunningDisablesBothWithTheReason() {
		for (state, reason) in [
			(presentation(context(), phase: .paused), "This agent is paused"),
			(presentation(context(), pauseRequested: true), "This agent is pausing"),
			(presentation(context(), globallyPaused: true), "Devora is paused"),
			(presentation(context(), phase: .failed), "This agent isn't running"),
		] {
			#expect(state.unavailableReason == reason)
			#expect(state.compactAction == .none)
			#expect(state.compactHelp == reason)
		}
		#expect(presentation(context()).unavailableReason == nil)
	}

	@Test func anEmptyConversationHasNothingToCompact() {
		let empty = presentation(context(used: 0))
		#expect(empty.compactAction == .none)
		#expect(empty.compactHelp == "Nothing to compact yet")
	}
}

extension ChatContext {
	/// As the core publishes it, with the threshold in force apart from the agent's own as stored.
	func with(threshold: UInt8) -> ChatContext {
		var context = self
		context.thresholdPercent = threshold
		return context
	}
}
