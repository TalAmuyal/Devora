import CoreBindings
import SwiftUI

/// What the Plan widget and its popover show of the account's plan limits (the chat's `plan`) at `now`. A window whose
/// reset time has passed shows as reset, with no share, until the agent's CLI reports again: its share is from before.
struct AgentPlanPresentation {
	/// A share from which the widget and the window turn orange.
	static let nearLimit: UInt8 = 80

	struct Window: Equatable, Identifiable {
		let id: String
		let label: String
		/// The share used, in percent; nil once its reset time has passed.
		let percent: UInt8?
		let limited: Bool
		/// "Resets today at 20:40", or "Reset" once it has.
		let resets: String

		var tint: Tint { limited ? .limited : (percent ?? 0) >= AgentPlanPresentation.nearLimit ? .near : .normal }
	}

	enum Tint: Equatable { case normal, near, limited }

	let plan: ChatPlan
	let now: Date
	var locale: Locale = .autoupdatingCurrent
	var calendar: Calendar = .autoupdatingCurrent

	var windows: [Window] {
		plan.windows.map { window in
			let reset = window.resetsAt.map { Date(timeIntervalSince1970: TimeInterval($0)) }
			if let reset, reset <= now {
				return Window(id: window.key, label: window.label, percent: nil, limited: false, resets: "Reset")
			}
			return Window(
				id: window.key, label: window.label, percent: window.percent, limited: window.limited,
				resets: reset.map { "Resets \(when($0))" } ?? "")
		}
	}

	/// Whether the widget shows at all: not until the agent's CLI has reported windows, extra usage or a cost.
	var shown: Bool { !plan.windows.isEmpty || plan.overage != nil || plan.spend != nil }

	var limited: Bool { windows.contains(where: \.limited) }

	/// The fullest window's share.
	var fullest: UInt8? { windows.isEmpty ? nil : windows.map { $0.percent ?? 0 }.max() }

	var text: String {
		if limited { return "Limit reached" }
		if let fullest { return "Plan \(fullest)%" }
		if let spend { return "\(spend.agentToday) today" }
		return "Extra usage"
	}

	var tint: Tint {
		if limited { return .limited }
		return (fullest ?? 0) >= Self.nearLimit ? .near : .normal
	}

	/// The extra usage line, as "In use · resets Jan 1"; nil where the plan has none.
	var overage: String? {
		guard let overage = plan.overage else { return nil }
		let state = overage.status == "rejected" ? "Limit reached" : overage.inUse ? "In use" : "Available"
		guard let reset = overage.resetsAt.map({ Date(timeIntervalSince1970: TimeInterval($0)) }), reset > now else {
			return state
		}
		return "\(state) · resets \(when(reset))"
	}

	/// Why there are no windows, where the CLI reports none (Claude Enterprise, a provider with no limits of its own).
	var note: String? {
		plan.windows.isEmpty ? "Claude Code reports no limit windows for this plan" : nil
	}

	/// What this agent and its profile's agents spent, formatted.
	/// The sums are for the day the core counted them on: on a later day they are no longer today's (nothing yet), and in a later month no longer this month's.
	struct Spend: Equatable {
		let agentToday: String
		let agentMonth: String
		let agentsToday: String
		let agentsMonth: String
		let basis: String
	}

	var spend: Spend? {
		guard let spend = plan.spend else { return nil }
		let today = now.formatted(Date.ISO8601FormatStyle(timeZone: calendar.timeZone).year().month().day())
		let sameDay = spend.day == today
		let sameMonth = spend.day.prefix(7) == today.prefix(7)
		// A past day's or month's sum is shown as nothing, and says nothing of the prices.
		let shown = [
			(spend.agentToday, sameDay), (spend.agentMonth, sameMonth), (spend.agentsToday, sameDay),
			(spend.agentsMonth, sameMonth),
		].map { amount, current in current ? amount : ChatSpendAmount(micros: 0, basis: amount.basis) }
		let format = { (amount: ChatSpendAmount) in
			(Double(amount.micros) / 1_000_000).formatted(.currency(code: "USD").locale(locale))
		}
		let spent = shown.filter { $0.micros > 0 }
		let basis = spent.first.map { first in spent.allSatisfy { $0.basis == first.basis } ? first.basis : .estimated }
			?? .estimated
		return Spend(
			agentToday: format(shown[0]), agentMonth: format(shown[1]), agentsToday: format(shown[2]),
			agentsMonth: format(shown[3]), basis: Self.basis(basis))
	}

	static func basis(_ basis: SpendBasis) -> String {
		switch basis {
		case .listPrices: return "At API list prices"
		case .organizationPrices: return "At your organization's prices"
		case .estimated: return "Estimated by Claude Code"
		}
	}

	var footer: String? {
		plan.windows.isEmpty
			? nil : "The account's limits, shared by its agents that report them, updated after each turn."
	}

	var tooltip: String {
		var parts = windows.map { window in
			[window.label, window.percent.map { "\($0)%" } ?? "reset"].joined(separator: " ")
		}
		if let overage { parts.append("Extra usage: \(overage)") }
		if let spend { parts.append("This agent \(spend.agentToday) today") }
		return parts.joined(separator: " · ")
	}

	/// When `date` comes, in the user's clock: "today at 20:40", "tomorrow at 09:00", "Thu at 08:00" within the week,
	/// else its day ("Jan 1").
	func when(_ date: Date) -> String {
		let time = date.formatted(Date.FormatStyle(date: .omitted, time: .shortened, locale: locale, calendar: calendar,
			timeZone: calendar.timeZone))
		if calendar.isDate(date, inSameDayAs: now) { return "today at \(time)" }
		if let tomorrow = calendar.date(byAdding: .day, value: 1, to: now), calendar.isDate(date, inSameDayAs: tomorrow) {
			return "tomorrow at \(time)"
		}
		var style = Date.FormatStyle(locale: locale, calendar: calendar, timeZone: calendar.timeZone)
		if let week = calendar.date(byAdding: .day, value: 6, to: calendar.startOfDay(for: now)), date < week {
			style = style.weekday(.abbreviated)
			return "\(date.formatted(style)) at \(time)"
		}
		return date.formatted(style.month(.abbreviated).day())
	}
}

extension AgentPlanPresentation.Tint {
	var color: Color? {
		switch self {
		case .normal: return nil
		case .near: return .orange
		case .limited: return .red
		}
	}
}

/// Where the account stands against its plan's limits: the fullest window's share, "Limit reached", or without windows, what the agent spent today, else "Extra usage".
/// A click opens the popover. In a bar too narrow for it, the gauge alone, the first widget to give way (`CompactWidgets`).
/// It reads the clock each minute, since a window whose reset time passes shows as reset, and a day's spend is no longer today's the next day.
struct AgentPlanWidget: View {
	let plan: ChatPlan

	var body: some View {
		TimelineView(.periodic(from: .now, by: 60)) { timeline in
			PlanButton(presentation: AgentPlanPresentation(plan: plan, now: timeline.date))
		}
	}
}

private struct PlanButton: View {
	let presentation: AgentPlanPresentation
	@State private var shown = false
	@Environment(\.compactWidgets) private var compact

	var body: some View {
		Button { shown.toggle() } label: {
			HStack(spacing: 6) {
				Image(systemName: "gauge.with.dots.needle.33percent").foregroundStyle(.secondary)
				if !compact.contains(.plan) {
					Text(presentation.text).monospacedDigit()
						.foregroundStyle(presentation.tint.color ?? .primary)
				}
			}
			.font(.callout)
			.fixedSize()
		}
		.buttonStyle(.plain)
		.help(presentation.tooltip)
		.accessibilityLabel("Plan usage")
		.accessibilityValue(presentation.text)
		.accessibilityIdentifier("agent-plan")
		.popover(isPresented: $shown, arrowEdge: .top) {
			AgentPlanPopover(presentation: presentation)
		}
	}
}

/// The Plan widget's popover: the plan, each window with its share and when it resets, extra usage, and the spend.
struct AgentPlanPopover: View {
	let presentation: AgentPlanPresentation

	var body: some View {
		VStack(alignment: .leading, spacing: 12) {
			VStack(alignment: .leading, spacing: 2) {
				Text("Plan usage").font(.headline)
				if let subscription = presentation.plan.subscription {
					Text(subscription).foregroundStyle(.secondary)
				}
			}
			if let note = presentation.note {
				Text(note).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
			}
			ForEach(presentation.windows) { window in
				VStack(alignment: .leading, spacing: 4) {
					HStack {
						Text(window.label)
						Spacer()
						Text(window.limited ? "Limit reached" : window.percent.map { "\($0)%" } ?? "–")
							.monospacedDigit()
							.foregroundStyle(window.tint.color ?? .primary)
					}
					ProgressView(value: Double(window.percent ?? 0), total: 100)
						.tint(window.tint.color ?? .accentColor)
					Text(window.resets).font(.caption).foregroundStyle(.secondary)
				}
				.accessibilityElement(children: .combine)
				.accessibilityIdentifier("agent-plan-window")
			}
			if let overage = presentation.overage {
				HStack {
					Text("Extra usage")
					Spacer()
					Text(overage).foregroundStyle(.secondary)
				}
				.accessibilityElement(children: .combine)
				.accessibilityIdentifier("agent-plan-overage")
			}
			if let spend = presentation.spend {
				Divider()
				VStack(alignment: .leading, spacing: 4) {
					Grid(alignment: .leading, horizontalSpacing: 12, verticalSpacing: 4) {
						GridRow {
							Text("Spent").font(.subheadline.weight(.semibold))
							Text("Today").foregroundStyle(.secondary).gridColumnAlignment(.trailing)
							Text("This month").foregroundStyle(.secondary).gridColumnAlignment(.trailing)
						}
						GridRow {
							Text("This agent")
							Text(spend.agentToday).monospacedDigit()
							Text(spend.agentMonth).monospacedDigit()
						}
						GridRow {
							Text("All agents")
							Text(spend.agentsToday).monospacedDigit()
							Text(spend.agentsMonth).monospacedDigit()
						}
					}
					Text("\(spend.basis). Claude Code's own count for Devora's agents in this profile, not a bill.")
						.font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
				}
				.accessibilityElement(children: .combine)
				.accessibilityIdentifier("agent-plan-spend")
			}
			if let footer = presentation.footer {
				Divider()
				Text(footer).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
			}
		}
		.padding(16)
		.frame(width: 300)
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier("agent-plan-popover")
	}
}
