import Foundation
import Synchronization

/// How Neovim ended.
public enum NeovimExit: Sendable, Equatable {
	case exited(status: Int32)
	case killed(signal: Int32)
}

public struct NeovimRPCError: Error, CustomStringConvertible {
	public let method: String
	public let payload: MsgPack
	public var description: String { "\(method) failed: \(payload.array?.last?.string ?? "\(payload)")" }

	public init(method: String, payload: MsgPack) {
		self.method = method
		self.payload = payload
	}
}

/// One `nvim --embed` process and its msgpack-RPC channel on stdio.
///
/// A dedicated thread reads, and delivers notifications on that thread to `onNotification`, so the receiver decides
/// how and when to hop to the main actor.
final class NeovimClient: Sendable {
	typealias NotificationHandler = @Sendable (_ method: String, _ params: [MsgPack]) -> Void

	let pid: Int32
	private let process: Process
	private let stdin: FileHandle
	private let writeLock = Mutex<Void>(())
	private let nextID = Atomic<UInt32>(1)
	private let calls = Mutex(Calls())

	private struct Calls {
		var pending: [UInt32: (method: String, continuation: CheckedContinuation<MsgPack, Error>)] = [:]
		/// Neovim's output has ended: a request made now would never be answered.
		var closed = false
	}

	/// `onExit` is called on a thread of Foundation's.
	init(
		spec: NeovimSpawnSpec, onExit: @escaping @Sendable (NeovimExit) -> Void,
		onNotification: @escaping NotificationHandler
	) throws {
		let process = Process()
		process.executableURL = URL(filePath: spec.program)
		process.arguments = spec.arguments
		var environment = ProcessInfo.processInfo.environment.merging(spec.environment) { $1 }
		for key in spec.removedEnvironment { environment.removeValue(forKey: key) }
		process.environment = environment
		let input = Pipe()
		let output = Pipe()
		process.standardInput = input
		process.standardOutput = output
		process.standardError = FileHandle.nullDevice
		// A write to a Neovim that has exited would otherwise kill the whole app with SIGPIPE. On this pipe alone:
		// ignoring the signal app-wide would be inherited by every process the app starts afterwards.
		_ = fcntl(input.fileHandleForWriting.fileDescriptor, F_SETNOSIGPIPE, 1)
		process.terminationHandler = { process in
			onExit(
				process.terminationReason == .uncaughtSignal
					? .killed(signal: process.terminationStatus) : .exited(status: process.terminationStatus))
		}
		try process.run()

		self.process = process
		self.pid = process.processIdentifier
		self.stdin = input.fileHandleForWriting

		let reader = Thread { [weak self, fd = output.fileHandleForReading.fileDescriptor] in
			var decoder = MsgPackDecoder()
			var chunk = [UInt8](repeating: 0, count: 64 * 1024)
			while true {
				let n = chunk.withUnsafeMutableBytes { read(fd, $0.baseAddress, $0.count) }
				if n <= 0 { break }
				decoder.append(chunk[0..<n])
				do {
					while let message = try decoder.next() {
						self?.dispatch(message, onNotification)
					}
				} catch {
					// The stream can't be resynchronised after a malformed message, so no response would ever
					// arrive again: end the session as an exit does.
					self?.kill(signal: SIGKILL)
					break
				}
			}
			self?.failAllPending()
		}
		reader.name = "nvim-rpc-reader"
		reader.qualityOfService = .userInteractive
		reader.start()
	}

	deinit {
		if process.isRunning { Foundation.kill(pid, SIGKILL) }
	}

	var isRunning: Bool { process.isRunning }

	func request(_ method: String, _ params: [MsgPack] = []) async throws -> MsgPack {
		let id = nextID.add(1, ordering: .relaxed).oldValue
		return try await withCheckedThrowingContinuation { continuation in
			let accepted = calls.withLock { calls in
				guard !calls.closed else { return false }
				calls.pending[id] = (method, continuation)
				return true
			}
			guard accepted else {
				continuation.resume(throwing: NeovimRPCError(method: method, payload: "nvim exited"))
				return
			}
			send(.array([.uint(0), .uint(UInt64(id)), .string(method), .array(params)]))
		}
	}

	/// Fire-and-forget: Neovim sends no response, and still handles it in order with the requests around it.
	func notify(_ method: String, _ params: [MsgPack] = []) {
		send(.array([.uint(2), .string(method), .array(params)]))
	}

	func kill(signal: Int32) {
		Foundation.kill(pid, signal)
	}

	/// Waits off the caller's thread: `Process.waitUntilExit` runs the run loop meanwhile, which on the main thread
	/// would run the main queue's blocks in the middle of the caller.
	func waitUntilExit() async {
		await withCheckedContinuation { continuation in
			DispatchQueue.global().async { [process] in
				process.waitUntilExit()
				continuation.resume()
			}
		}
	}

	/// Closes stdin, Neovim's cue to quit, then kills it after `grace`: Neovim stuck at a prompt on its way out
	/// ignores both EOF and SIGTERM.
	func shutdown(grace: Duration) async {
		try? stdin.close()
		let deadline = ContinuousClock.now + grace
		while process.isRunning, ContinuousClock.now < deadline {
			try? await Task.sleep(for: .milliseconds(10))
		}
		if process.isRunning { Foundation.kill(pid, SIGKILL) }
		await waitUntilExit()
	}

	private func send(_ message: MsgPack) {
		let bytes = message.encoded()
		writeLock.withLock { _ in
			try? stdin.write(contentsOf: bytes)
		}
	}

	private func dispatch(_ message: MsgPack, _ onNotification: NotificationHandler) {
		guard let parts = message.array, let type = parts.first?.int else { return }
		switch type {
		case 1 where parts.count == 4:
			guard let id = parts[1].int.map(UInt32.init) else { return }
			guard let entry = calls.withLock({ $0.pending.removeValue(forKey: id) }) else { return }
			if parts[2].isNil {
				entry.continuation.resume(returning: parts[3])
			} else {
				entry.continuation.resume(throwing: NeovimRPCError(method: entry.method, payload: parts[2]))
			}
		case 2 where parts.count == 3:
			onNotification(parts[1].string ?? "", parts[2].array ?? [])
		case 0 where parts.count == 4:
			// An `rpcrequest()` from Neovim waits for an answer: answer every one with an error, since the host serves
			// none, rather than hang the editor.
			send(.array([.uint(1), parts[1], .string("Devora serves no requests"), .nil]))
		default:
			break
		}
	}

	private func failAllPending() {
		let pending = calls.withLock { calls in
			calls.closed = true
			defer { calls.pending.removeAll() }
			return calls.pending
		}
		for entry in pending.values {
			entry.continuation.resume(throwing: NeovimRPCError(method: entry.method, payload: "nvim exited"))
		}
	}
}
