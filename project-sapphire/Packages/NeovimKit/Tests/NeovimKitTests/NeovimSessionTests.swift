import Foundation
import NeovimKit
import Testing
import TestSupport

/// Drives a real `nvim --embed`, headless.
@MainActor
@Suite(.enabled(if: realNeovimAvailable, "no nvim on PATH"), .timeLimit(.minutes(1)))
struct NeovimSessionTests {
	let home = temporaryHome()

	func makeSession(
		hostPlugin: Bool = true, extraArguments: [String] = [], startTimeout: Duration? = nil
	) throws -> NeovimSession {
		var spec = try testSpec(home: home, hostPlugin: hostPlugin, extraArguments: extraArguments)
		spec.startTimeout = startTimeout ?? spec.startTimeout
		return NeovimSession(spec: spec)
	}

	func bufferLines(_ session: NeovimSession) async -> [String]? {
		try? await session.request("nvim_buf_get_lines", [0, 0, -1, false]).array?.compactMap(\.string)
	}

	@Test func typedTextReachesTheBuffer() async throws {
		let session = try makeSession()
		try await session.start(cols: 40, rows: 10)
		session.input("ihello wörld 👋<Esc>")
		try await eventually { await bufferLines(session) == ["hello wörld 👋"] }
		await session.kill()
	}

	@Test func aConfigThatWaitsForAKeyDoesNotStallTheStart() async throws {
		let session = try makeSession(extraArguments: ["--cmd", "call confirm('Continue?', \"&Yes\\n&No\")"])
		try await session.start(cols: 40, rows: 10)
		#expect(!session.startupPrompts.isEmpty)
		session.input("ihello<Esc>")
		try await eventually { await bufferLines(session) == ["hello"] }
		await session.kill()
	}

	/// Without the native messages, the burst would stop at a press-enter prompt that blocks every request.
	@Test func aBurstOfMessagesDoesNotBlockRequests() async throws {
		let session = try makeSession()
		var messages = 0
		session.onRedraw = { events in
			messages += events.count { if case .msgShow = $0 { true } else { false } }
		}
		try await session.start(cols: 40, rows: 10)
		session.input(":for i in range(200) | echomsg i | endfor<CR>")
		try await eventually { messages > 0 }
		#expect(try await session.request("nvim_eval", ["1 + 1"]).int == 2)
		await session.kill()
	}

	@Test func aNeovimThatExitsWhileStartingFailsTheStart() async throws {
		let session = try makeSession(extraArguments: ["--cmd", "qall!"])
		await #expect(throws: NeovimRPCError.self) { try await session.start(cols: 40, rows: 10) }
	}

	@Test func aNeovimWithoutTheHostPluginFailsTheStart() async throws {
		let session = try makeSession(hostPlugin: false)
		await #expect(throws: NeovimRPCError.self) { try await session.start(cols: 40, rows: 10) }
		#expect(session.pid == nil)
	}

	@Test func aConfigStuckWithoutAPromptFailsTheStartAtItsDeadline() async throws {
		let session = try makeSession(extraArguments: ["--cmd", "lua while true do end"], startTimeout: .milliseconds(500))
		await #expect(throws: NeovimRPCError.self) {
			try await session.start(cols: 40, rows: 10)
		}
		#expect(session.pid == nil)
	}

	/// A Neovim stuck on its way out, as at a prompt there, ignores both EOF and SIGTERM.
	@Test func shutdownEndsANeovimStuckOnItsWayOut() async throws {
		let session = try makeSession(extraArguments: ["-c", "autocmd VimLeavePre * lua while true do end"])
		try await session.start(cols: 40, rows: 10)
		let pid = try #require(session.pid)
		await session.shutdown()
		#expect(Foundation.kill(pid, 0) == -1 && errno == ESRCH, "nvim \(pid) is still running")
	}

	@Test func aNeovimThatDiesIsReportedAndAnswersNoMoreRequests() async throws {
		let session = try makeSession()
		var exit: NeovimExit?
		session.onExit = { exit = $0 }
		try await session.start(cols: 40, rows: 10)
		Foundation.kill(try #require(session.pid), SIGKILL)
		try await eventually { exit != nil }
		#expect(exit == .killed(signal: SIGKILL))
		await #expect(throws: NeovimRPCError.self) { try await session.request("nvim_eval", ["1"]) }
	}
}
