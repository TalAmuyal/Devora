import Foundation
import NeovimKit

/// The first `nvim` on `PATH`, where mise puts the pinned one. The tests that drive a real Neovim are skipped without
/// one, except in CI, which has it: there they fail.
let nvim: String? = ProcessInfo.processInfo.environment["PATH"]?.split(separator: ":")
	.map { "\($0)/nvim" }
	.first { FileManager.default.isExecutableFile(atPath: $0) }

let realNeovimAvailable = nvim != nil || ProcessInfo.processInfo.environment["CI"] != nil

/// A headless `nvim --embed` with the vendored runtime files, its XDG directories under `home`. It mirrors the core's
/// spec (`devora-nvim`), which this package can't link: the app's own tests start a session from the real one.
func testSpec(
	home: URL, hostPlugin: Bool = true, extraArguments: [String] = [], extraEnvironment: [String: String] = [:]
) throws -> NeovimSpawnSpec {
	guard let nvim else { throw NeovimRPCError(method: "test", payload: "no nvim on PATH") }
	let runtime = URL(filePath: #filePath)
		.appending(path: "../../../../../../project-core/crates/devora-nvim/neovim").standardizedFileURL
	return NeovimSpawnSpec(
		program: nvim,
		arguments: [
			"--embed", "--cmd", "let g:devora_embedded = 1 | set nomore",
			"--cmd", hostPlugin ? "lua dofile(vim.env.DEVORA_NVIM_HOST); vim.env.DEVORA_NVIM_HOST = nil" : "",
			"-u", runtime.appending(path: "init.lua").path,
		] + extraArguments,
		environment: ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME"].reduce(into: [
			"DEVORA_NVIM_HOST": runtime.appending(path: "host.lua").path
		]) { $0[$1] = home.appending(path: $1).path }.merging(extraEnvironment) { $1 },
		removedEnvironment: ["NVIM", "NVIM_LISTEN_ADDRESS"],
		// A minute, not the app's 10 s: the suite starts its Neovims all at once on the one main actor, where a start that
		// takes 0.4 s alone took over 10 s under background priority.
		startTimeout: .seconds(60)
	)
}

func temporaryHome() -> URL {
	FileManager.default.temporaryDirectory.appending(path: "neovim-kit-tests-\(UUID().uuidString)")
}

extension NoticeLifetime {
	/// Notices that stay while a test looks at them, however slow the machine.
	static let untilCleared = NoticeLifetime(info: .seconds(3600), warningOrError: .seconds(3600))
}
