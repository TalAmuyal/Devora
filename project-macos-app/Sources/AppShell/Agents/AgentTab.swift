import AppKit
import Store
import SwiftUI

/// An agent's status as its tab shows it (ADR-012): ⚙️ turning slowly while it works, ❓ when it waits for the user, 💤 idle, ⏸️ pausing, ⚠️ failed.
/// Only the cog turns: it is a view of its own, so no other emoji can keep its rotation.
struct AgentStatusEmoji: View {
	let status: AgentStatus

	var body: some View {
		Group {
			if Self.turns(status) {
				TurningCog()
			} else {
				Text(Self.emoji(status))
			}
		}
		.help(Self.describe(status))
		.accessibilityLabel(Self.describe(status))
	}

	static func describe(_ status: AgentStatus) -> String {
		switch status {
		case .working: "Working"
		case .waiting: "Waiting for you"
		case .idle: "Idle"
		case .pausing: "Pausing…"
		case .paused: "Paused"
		case .failed: "Failed"
		}
	}

	/// Whether the status shows the turning cog; the statuses that ask for the user (a question, a failure) stand still, as idle and paused do.
	static func turns(_ status: AgentStatus) -> Bool {
		status == .working
	}

	static func emoji(_ status: AgentStatus) -> String {
		switch status {
		case .working: "⚙️"
		case .waiting: "❓"
		case .idle: "💤"
		case .pausing, .paused: "⏸️"
		case .failed: "⚠️"
		}
	}
}

/// The working cog, one turn every few seconds; it stands still under Reduce Motion and while the window isn't active.
/// Its angle is read from the clock on each frame rather than animated, so there is no rotation in flight to outlive it. 30 frames a second are plenty for one slow turn.
private struct TurningCog: View {
	static let secondsPerTurn = 4.0
	@Environment(\.accessibilityReduceMotion) private var reduceMotion
	@Environment(\.appearsActive) private var appearsActive

	var body: some View {
		let still = reduceMotion || !appearsActive
		TimelineView(.animation(minimumInterval: 1.0 / 30, paused: still)) { context in
			Text("⚙️").rotationEffect(.degrees(still ? 0 : Self.angle(at: context.date)))
		}
	}

	static func angle(at date: Date) -> Double {
		date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: secondsPerTurn) / secondsPerTurn * 360
	}
}
