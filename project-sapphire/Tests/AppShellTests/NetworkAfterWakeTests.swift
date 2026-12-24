import Testing

@testable import AppShell

/// At a wake the path monitor's word is from before the sleep: the Mac counts as offline until it speaks again, or the
/// settling time passes without a word.
struct NetworkAfterWakeTests {
	@Test func aWakeIsOfflineUntilThePathSpeaksAfterIt() {
		var network = NetworkAfterWake()
		#expect(network.online)
		network.woke()
		#expect(!network.online, "the path's last word, online, is from before the sleep")
		network.pathSaid(online: false)
		#expect(!network.online)
		network.pathSaid(online: true)
		#expect(network.online)
	}

	@Test func aNetworkThatStayedUpIsOnlineOnceTheWakeHasSettled() {
		var network = NetworkAfterWake()
		network.woke()
		network.settled()
		#expect(network.online)
	}

	@Test func settlingDoesntMakeAnOfflineMacOnline() {
		var network = NetworkAfterWake()
		network.pathSaid(online: false)
		network.woke()
		network.settled()
		#expect(!network.online)
	}
}
