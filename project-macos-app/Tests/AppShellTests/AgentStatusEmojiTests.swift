@testable import AppShell
import Foundation
import Store
import Testing

/// An agent's status emoji: only working turns the cog; the statuses that ask for the user, and idle and paused, stand still.
@MainActor
struct AgentStatusEmojiTests {
	@Test func onlyWorkingTurns() {
		#expect(AgentStatusEmoji.turns(.working))
		for status in [AgentStatus.waiting, .idle, .pausing, .paused, .failed] {
			#expect(!AgentStatusEmoji.turns(status), "\(status) stands still")
		}
	}

	@Test func eachStatusHasItsEmoji() {
		#expect([AgentStatus.working, .waiting, .idle, .pausing, .paused, .failed].map { AgentStatusEmoji.emoji($0) } == ["⚙️", "❓", "💤", "⏸️", "⏸️", "⚠️"])
	}
}
