import CoreBindings
import Foundation
import Testing

@testable import AppShell

@MainActor
struct AgentPlanTests {
	/// Thursday 2026-12-10, 12:00 UTC.
	let now = Date(timeIntervalSince1970: 1_796_904_000)
	var utc: Calendar {
		var calendar = Calendar(identifier: .gregorian)
		calendar.timeZone = TimeZone(identifier: "UTC")!
		return calendar
	}

	func window(_ key: String, _ label: String, _ percent: UInt8, in seconds: Int, limited: Bool = false)
		-> ChatPlanWindow
	{
		ChatPlanWindow(
			key: key, label: label, percent: percent, resetsAt: UInt64(Int(now.timeIntervalSince1970) + seconds),
			limited: limited)
	}

	func presentation(
		_ windows: [ChatPlanWindow], overage: ChatPlanOverage? = nil, spend: ChatSpend? = nil, at date: Date? = nil,
		locale: String = "en_GB"
	) -> AgentPlanPresentation {
		AgentPlanPresentation(
			plan: ChatPlan(subscription: "Claude Max", windows: windows, overage: overage, spend: spend), now: date ?? now,
			locale: Locale(identifier: locale), calendar: utc)
	}

	/// Spend counted on Thursday 2026-12-10, the tests' today.
	func spend(_ basis: SpendBasis = .listPrices, other: SpendBasis = .listPrices) -> ChatSpend {
		ChatSpend(
			day: "2026-12-10", agentToday: ChatSpendAmount(micros: 500_000, basis: basis),
			agentMonth: ChatSpendAmount(micros: 12_250_000, basis: basis),
			agentsToday: ChatSpendAmount(micros: 1_750_000, basis: other),
			agentsMonth: ChatSpendAmount(micros: 40_000_000, basis: other))
	}

	var max: [ChatPlanWindow] {
		[
			window("five_hour", "5-hour", 24, in: 3 * 3600),
			window("seven_day", "7-day", 45, in: 26 * 3600),
			window("model:Fable", "Fable, 7-day", 12, in: 30 * 86_400),
		]
	}

	@Test func theWidgetShowsTheFullestWindowAndThePopoverWhenEachResets() {
		let shown = presentation(max)
		#expect(shown.shown)
		#expect(shown.text == "Plan 45%")
		#expect(shown.tint == .normal)
		#expect(
			shown.windows.map(\.resets) == ["Resets today at 15:00", "Resets tomorrow at 14:00", "Resets 9 Jan"])
		#expect(shown.note == nil)
		#expect(shown.footer != nil)
		#expect(presentation([window("seven_day", "7-day", 50, in: 4 * 86_400)]).windows[0].resets == "Resets Mon at 12:00")
	}

	@Test func aWindowNearItsLimitTurnsOrangeAndOneReachedSaysSoInRed() {
		#expect(presentation([window("five_hour", "5-hour", 80, in: 60)]).tint == .near)
		let limited = presentation([
			window("five_hour", "5-hour", 100, in: 60, limited: true), window("seven_day", "7-day", 45, in: 600),
		])
		#expect(limited.text == "Limit reached")
		#expect(limited.tint == .limited)
	}

	@Test func aWindowWhoseResetHasPassedShowsAsResetWithNoShareUntilTheNextReport() {
		let windows = [
			window("five_hour", "5-hour", 100, in: 3600, limited: true), window("seven_day", "7-day", 45, in: 86_400),
		]
		#expect(presentation(windows).text == "Limit reached")
		let later = presentation(windows, at: now.addingTimeInterval(3600))
		#expect(later.windows[0] == .init(id: "five_hour", label: "5-hour", percent: nil, limited: false, resets: "Reset"))
		#expect(later.text == "Plan 45%")
		#expect(later.tint == .normal)
		let all = presentation(windows, at: now.addingTimeInterval(2 * 86_400))
		#expect(all.text == "Plan 0%")
	}

	@Test func aPlanWithExtraUsageOnlySaysSoAndHasNoWindows() {
		let overage = ChatPlanOverage(
			status: "allowed", resetsAt: UInt64(now.timeIntervalSince1970) + 22 * 86_400, inUse: true)
		let enterprise = presentation([], overage: overage)
		#expect(enterprise.shown)
		#expect(enterprise.text == "Extra usage")
		#expect(enterprise.overage == "In use · resets 1 Jan")
		#expect(enterprise.note == "Claude Code reports no limit windows for this plan")
		#expect(enterprise.footer == nil)
	}

	@Test func neitherWindowsNorExtraUsageShowsNoWidget() {
		#expect(!presentation([]).shown)
	}

	@Test func withoutWindowsTheWidgetShowsWhatTheAgentSpentTodayAndThePopoverTheSums() {
		let shown = presentation([], spend: spend(), locale: "en_US")
		#expect(shown.shown)
		#expect(shown.text == "$0.50 today")
		#expect(
			shown.spend
				== .init(
					agentToday: "$0.50", agentMonth: "$12.25", agentsToday: "$1.75", agentsMonth: "$40.00",
					basis: "At API list prices"))
		#expect(shown.note == "Claude Code reports no limit windows for this plan")
		#expect(presentation(max, spend: spend(), locale: "en_US").text == "Plan 45%")
	}

	@Test func theLabelSaysWhosePricesTheSpendIsAt() {
		#expect(presentation([], spend: spend(.organizationPrices, other: .organizationPrices)).spend?.basis
			== "At your organization's prices")
		#expect(presentation([], spend: spend(.listPrices, other: .organizationPrices)).spend?.basis
			== "Estimated by Claude Code")
	}

	@Test func aDaysSpendIsNoLongerTodaysTheNextDayNorAMonthsTheNextMonth() {
		let tomorrow = presentation([], spend: spend(), at: now.addingTimeInterval(86_400), locale: "en_US")
		#expect(tomorrow.text == "$0.00 today")
		#expect(tomorrow.spend?.agentMonth == "$12.25")
		let nextMonth = presentation([], spend: spend(), at: now.addingTimeInterval(22 * 86_400), locale: "en_US")
		#expect(nextMonth.spend?.agentsMonth == "$0.00")
	}

	@Test func theLabelDescribesOnlyTheSumsShown() {
		// Today's at list prices; the agents' month also holds spend at the organization's, a day ago.
		let spend = ChatSpend(
			day: "2026-12-10", agentToday: ChatSpendAmount(micros: 500_000, basis: .listPrices),
			agentMonth: ChatSpendAmount(micros: 500_000, basis: .listPrices),
			agentsToday: ChatSpendAmount(micros: 500_000, basis: .listPrices),
			agentsMonth: ChatSpendAmount(micros: 900_000, basis: .estimated))
		#expect(presentation([], spend: spend).spend?.basis == "Estimated by Claude Code")
		// In the next month, none of it is shown, so nothing says what it was at.
		#expect(presentation([], spend: spend, at: now.addingTimeInterval(22 * 86_400)).spend?.basis
			== "Estimated by Claude Code")
		let listed = ChatSpend(
			day: "2026-12-10", agentToday: ChatSpendAmount(micros: 0, basis: .listPrices),
			agentMonth: ChatSpendAmount(micros: 500_000, basis: .listPrices),
			agentsToday: ChatSpendAmount(micros: 300_000, basis: .organizationPrices),
			agentsMonth: ChatSpendAmount(micros: 500_000, basis: .listPrices))
		// The next day, the organization-priced day is past: what is shown is at list prices.
		#expect(presentation([], spend: listed, at: now.addingTimeInterval(86_400)).spend?.basis == "At API list prices")
	}
}
