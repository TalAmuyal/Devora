import Foundation
import Synchronization

/// What runs as the editor: the core's spawn spec (`devora-nvim`).
public struct NeovimSpawnSpec: Sendable, Equatable {
	public var program: String
	public var arguments: [String]
	/// Added to, or replacing, the app's own environment.
	public var environment: [String: String]
	/// Removed from the app's own environment.
	public var removedEnvironment: [String]
	/// How long its start may take before it fails (`NeovimSession.start`): long enough for a config, short enough
	/// that one stuck in a loop doesn't leave the editor waiting.
	public var startTimeout: Duration

	public init(
		program: String, arguments: [String], environment: [String: String], removedEnvironment: [String],
		startTimeout: Duration = .seconds(10)
	) {
		self.program = program
		self.arguments = arguments
		self.environment = environment
		self.removedEnvironment = removedEnvironment
		self.startTimeout = startTimeout
	}
}

/// One embedded Neovim, from its start to its end, written for an editor that can hang: on the way in, a config that
/// stops at a prompt, and on the way out, a Neovim that ignores EOF and SIGTERM.
@MainActor
public final class NeovimSession {
	/// The UI events up to and including each `flush`, in the order Neovim sent them: what is drawn at once.
	public var onRedraw: (([RedrawEvent]) -> Void)?
	/// The notifications other than `redraw` and the start's own (`nvim_buf_lines_event`, the host plugin's `devora_*`).
	public var onNotification: ((_ method: String, _ params: [MsgPack]) -> Void)?
	/// Neovim ended without `shutdown` or `kill`.
	public var onExit: ((NeovimExit) -> Void)?
	/// The modes (`nvim_get_mode`) of the prompts dismissed while Neovim started: a sign its config errored or asked
	/// for input.
	public private(set) var startupPrompts: [String] = []
	public var pid: Int32? { client?.pid }

	private let spec: NeovimSpawnSpec
	private var client: NeovimClient?
	private var phase = Phase.idle
	private var readyWaiters: [CheckedContinuation<Void, Error>] = []

	private enum Phase {
		case idle, starting, ready
		/// The start failed: the first reason, which a later one (the kill that follows) doesn't replace.
		case failed(Error)
		case exited(NeovimExit)
	}

	public init(spec: NeovimSpawnSpec) {
		self.spec = spec
	}

	/// Starts Neovim with a `cols` by `rows` grid, and returns once its config has finished and the editor can be used.
	/// A start that fails, or doesn't finish within the spec's `startTimeout`, leaves no Neovim behind.
	///
	/// The UI draws the grid, command line, popup menu and messages itself (ADR-010). The messages are required:
	/// without them, a burst of messages raises a press-enter prompt that blocks every RPC request.
	public func start(cols: Int, rows: Int) async throws {
		let timeout = spec.startTimeout
		precondition(client == nil, "a session starts once")
		phase = .starting
		let pending = Mutex<[RedrawEvent]>([])
		let client = try NeovimClient(
			spec: spec,
			onExit: { [weak self] exit in
				DispatchQueue.main.async { MainActor.assumeIsolated { self?.exited(exit) } }
			}
		) { [weak self] method, params in
			// Parsed on the reader thread, and handed to the main actor once per flush rather than per notification.
			// DispatchQueue.main keeps them in order, which a `Task { @MainActor in }` each doesn't.
			guard method == "redraw" else {
				DispatchQueue.main.async { MainActor.assumeIsolated { self?.received(method, params) } }
				return
			}
			var parsed: [RedrawEvent] = []
			RedrawParser.parse(params, into: &parsed)
			let batch: [RedrawEvent]? = pending.withLock { buffer in
				buffer.append(contentsOf: parsed)
				guard parsed.contains(where: { if case .flush = $0 { true } else { false } }) else { return nil }
				defer { buffer.removeAll(keepingCapacity: true) }
				return buffer
			}
			if let batch { DispatchQueue.main.async { MainActor.assumeIsolated { self?.onRedraw?(batch) } } }
		}
		self.client = client
		let options: [MsgPack.Pair] = [
			.init("rgb", true), .init("ext_linegrid", true), .init("ext_cmdline", true), .init("ext_popupmenu", true),
			.init("ext_messages", true),
		]
		// A config stuck in anything but a prompt (a loop, a blocking call) would leave the start waiting forever.
		let deadline = Task { [weak self] in
			try await Task.sleep(for: timeout)
			self?.failStart(NeovimRPCError(method: "start", payload: .string("nvim didn't start within \(timeout)")))
			// Also fails a request still waiting, which no waiter covers.
			client.kill(signal: SIGKILL)
		}
		defer { deadline.cancel() }
		do {
			_ = try await client.request("nvim_ui_attach", [.int(Int64(cols)), .int(Int64(rows)), .map(options)])
			try await waitUntilReady(client)
		} catch {
			await kill()
			throw error
		}
	}

	/// Waits for the host plugin's `devora_ready`, sent on VimEnter once the config has finished: Neovim answers
	/// requests while the config still runs, so a request before then races it. Anything in the config that waits for
	/// a key (a press-enter or `-- More --` prompt, `confirm()`) would stall startup forever, so meanwhile it polls
	/// `nvim_get_mode`, which Neovim answers even then, and dismisses the prompt.
	private func waitUntilReady(_ client: NeovimClient) async throws {
		// Without the host plugin `devora_ready` never comes. Its own task, since a request other than
		// `nvim_get_mode` waits behind a prompt, which only the watchdog dismisses.
		let hostCheck = Task { [weak self] in
			while !Task.isCancelled {
				try? await Task.sleep(for: .milliseconds(100))
				// 1 from just before the VimEnter autocommands, the host plugin's among them.
				guard (try? await client.request("nvim_get_vvar", ["vim_did_enter"]))?.int == 1 else { continue }
				guard (try? await client.request("nvim_exec_lua", ["return DevoraHost ~= nil", []]))?.bool == false
				else { return }
				self?.failStart(NeovimRPCError(method: "start", payload: "the host plugin didn't load"))
				return
			}
		}
		let watchdog = Task { [weak self] in
			while !Task.isCancelled {
				try? await Task.sleep(for: .milliseconds(100))
				guard let mode = try? await client.request("nvim_get_mode"), Self.isPrompt(mode) else { continue }
				self?.startupPrompts.append(mode["mode"]?.string ?? "?")
				client.notify("nvim_input", ["<CR>"])
			}
		}
		defer {
			watchdog.cancel()
			hostCheck.cancel()
		}
		switch phase {
		case .ready: return
		case .failed(let error): throw error
		case .exited(let exit): throw Self.exitedDuringStartup(exit)
		case .idle, .starting: try await withCheckedThrowingContinuation { readyWaiters.append($0) }
		}
	}

	/// With the native messages, a `confirm()` waits in mode `r?` without reporting itself as blocking; the press-enter
	/// and `-- More --` prompts are `r` and `rm`.
	nonisolated private static func isPrompt(_ mode: MsgPack) -> Bool {
		mode["blocking"]?.bool == true || mode["mode"]?.string?.hasPrefix("r") == true
	}

	private func received(_ method: String, _ params: [MsgPack]) {
		switch method {
		case "devora_ready":
			guard case .starting = phase else { return }
			phase = .ready
			for waiter in readyWaiters { waiter.resume() }
			readyWaiters.removeAll()
		default:
			onNotification?(method, params)
		}
	}

	private func exited(_ exit: NeovimExit) {
		let wasRunning = client != nil
		client = nil
		failStart(Self.exitedDuringStartup(exit))
		phase = .exited(exit)
		if wasRunning { onExit?(exit) }
	}

	private func failStart(_ error: Error) {
		guard case .starting = phase else { return }
		phase = .failed(error)
		for waiter in readyWaiters { waiter.resume(throwing: error) }
		readyWaiters.removeAll()
	}

	private static func exitedDuringStartup(_ exit: NeovimExit) -> NeovimRPCError {
		NeovimRPCError(method: "start", payload: .string("nvim ended while starting: \(exit)"))
	}

	/// Keys in Neovim's notation (`<C-x>`, `<lt>` for `<`). A notification, so typing never waits on a round trip.
	public func input(_ keys: String) {
		client?.notify("nvim_input", [.string(keys)])
	}

	/// A request that isn't waited for, sent in order with the input.
	public func notify(_ method: String, _ params: [MsgPack] = []) {
		client?.notify(method, params)
	}

	public func resize(cols: Int, rows: Int) {
		client?.notify("nvim_ui_try_resize", [.int(Int64(cols)), .int(Int64(rows))])
	}

	public func request(_ method: String, _ params: [MsgPack] = []) async throws -> MsgPack {
		guard let client else { throw NeovimRPCError(method: method, payload: "not running") }
		return try await client.request(method, params)
	}

	/// Asks Neovim to quit, and kills it if it hasn't after `grace`.
	public func shutdown(grace: Duration = .milliseconds(500)) async {
		guard let client else { return }
		self.client = nil
		await client.shutdown(grace: grace)
	}

	/// Kills Neovim at once, and waits until it has exited.
	public func kill(signal: Int32 = SIGKILL) async {
		guard let client else { return }
		self.client = nil
		client.kill(signal: signal)
		await client.waitUntilExit()
	}
}
