import Testing

@testable import AppShell

@MainActor
struct AgentMessagesOnlyToggleTests {
	@Test func theSwitchIsOnWhileTheSystemMessagesAreHidden() {
		#expect(AgentMessagesOnlyToggle(showsSystem: false, onShowsSystem: { _ in }).messagesOnly.wrappedValue)
		#expect(!AgentMessagesOnlyToggle(showsSystem: true, onShowsSystem: { _ in }).messagesOnly.wrappedValue)
	}

	@Test func turningTheSwitchOffShowsTheSystemMessages() {
		var stored: [Bool] = []
		let toggle = AgentMessagesOnlyToggle(showsSystem: false, onShowsSystem: { stored.append($0) })
		toggle.messagesOnly.wrappedValue = false
		toggle.messagesOnly.wrappedValue = true
		#expect(stored == [true, false])
	}

	@Test func theTooltipSaysWhatTurningTheSwitchDoes() {
		#expect(AgentMessagesOnlyToggle.help(messagesOnly: true) == "Messages only: on. Turn off to show tool calls, thinking, and the session's notes")
		#expect(AgentMessagesOnlyToggle.help(messagesOnly: false) == "Messages only: off. Turn on to hide tool calls, thinking, and the session's notes")
	}
}
