import Foundation
import Testing

@testable import NeovimKit

/// The client against a program that misbehaves in ways Neovim rarely does.
@Suite(.timeLimit(.minutes(1)))
struct NeovimClientTests {
	func spawn(_ script: String) throws -> NeovimClient {
		try NeovimClient(
			spec: NeovimSpawnSpec(program: "/bin/sh", arguments: ["-c", script], environment: [:], removedEnvironment: []),
			onExit: { _ in }, onNotification: { _, _ in })
	}

	/// Otherwise every later read would fail to decode too, and no request would ever be answered.
	@Test func aMalformedMessageEndsTheSession() async throws {
		// 0xc1 is never valid MessagePack.
		let client = try spawn("printf '\\301'; exec sleep 60")
		await #expect(throws: NeovimRPCError.self) { try await client.request("nvim_get_mode") }
		await client.waitUntilExit()
		#expect(!client.isRunning)
	}

	/// A write to a program that exited must neither kill the app with SIGPIPE nor make the app ignore SIGPIPE, which
	/// every process it starts afterwards would inherit.
	@Test func writingToAnExitedProgramKeepsSIGPIPEAsItWas() async throws {
		let previous = signal(SIGPIPE, SIG_DFL)
		defer { signal(SIGPIPE, previous) }
		let client = try spawn("exit 0")
		await client.waitUntilExit()
		client.notify("nvim_input", ["x"])
		let current = signal(SIGPIPE, SIG_DFL)
		#expect(unsafeBitCast(current, to: Int.self) == unsafeBitCast(SIG_DFL, to: Int.self))
	}
}
