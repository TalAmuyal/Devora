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

	func presentation(_ windows: [ChatPlanWindow], overage: ChatPlanOverage? = nil, at date: Date? = nil)
		-> AgentPlanPresentation
	{
		AgentPlanPresentation(
			plan: ChatPlan(subscription: "Claude Max", windows: windows, overage: overage), now: date ?? now,
			locale: Locale(identifier: "en_GB"), calendar: utc)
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
}
