import Foundation
import NeovimKit
import Testing
import TestSupport

/// The first `nvim` on `PATH`, where mise puts the pinned one. The tests that drive a real Neovim are skipped without
/// one, except in CI, which has it: there they fail.
private let nvim: String? = ProcessInfo.processInfo.environment["PATH"]?.split(separator: ":")
	.map { "\($0)/nvim" }
	.first { FileManager.default.isExecutableFile(atPath: $0) }

/// Drives a real `nvim --embed`, headless, with the vendored runtime files. The spec mirrors the core's
/// (`devora-nvim`), which this package can't link: the app's own tests start a session from the real one.
@MainActor
@Suite(
	.enabled(if: nvim != nil || ProcessInfo.processInfo.environment["CI"] != nil, "no nvim on PATH"),
	.timeLimit(.minutes(1)))
struct NeovimSessionTests {
	let home = FileManager.default.temporaryDirectory.appending(path: "neovim-kit-tests-\(UUID().uuidString)")

	func makeSession(hostPlugin: Bool = true, extraArguments: [String] = []) throws -> NeovimSession {
		let runtime = URL(filePath: #filePath)
			.appending(path: "../../../../../../project-core/crates/devora-nvim/neovim").standardizedFileURL
		let spec = NeovimSpawnSpec(
			program: try #require(nvim),
			arguments: [
				"--embed", "--cmd", "let g:devora_embedded = 1 | set nomore",
				"--cmd", hostPlugin ? "lua dofile(vim.env.DEVORA_NVIM_HOST); vim.env.DEVORA_NVIM_HOST = nil" : "",
				"-u", runtime.appending(path: "init.lua").path,
			] + extraArguments,
			environment: ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME"].reduce(into: [
				"DEVORA_NVIM_HOST": runtime.appending(path: "host.lua").path
			]) { $0[$1] = home.appending(path: $1).path },
			removedEnvironment: ["NVIM", "NVIM_LISTEN_ADDRESS"]
		)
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
		session.onRedraw = { batches in
			messages += batches.count { $0.array?.first?.string == "msg_show" }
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
		let session = try makeSession(extraArguments: ["--cmd", "lua while true do end"])
		await #expect(throws: NeovimRPCError.self) {
			try await session.start(cols: 40, rows: 10, timeout: .milliseconds(500))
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
