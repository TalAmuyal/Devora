import Foundation

/// How a message reads: by its kind (`:help ui-messages`), not by its highlight, so it looks native beside the composer.
public enum MessageSeverity: Sendable {
	case info, warning, error

	init(kind: String) {
		switch kind {
		case "emsg", "echoerr", "lua_error", "rpc_error", "shell_err": self = .error
		case "wmsg": self = .warning
		default: self = .info
		}
	}
}

/// A short message shown for a while above the editor.
public struct Notice: Sendable, Equatable, Identifiable {
	public let id: Int
	/// Neovim's own id, which a later message replaces this one by.
	var neovimID: String?
	public var kind: String
	public var text: String
	public var severity: MessageSeverity { MessageSeverity(kind: kind) }
	/// A `confirm` message stays until the prompt that follows it is answered.
	var isSticky: Bool { kind == "confirm" }
}

/// Output too long for a notice (`:ls`, `:!cmd`, `:messages`), shown in a scrollable panel.
public struct MessageOutput: Sendable, Equatable {
	public struct Entry: Sendable, Equatable, Identifiable {
		public let id: Int
		var neovimID: String?
		public var kind: String
		public var text: String
		public var severity: MessageSeverity { MessageSeverity(kind: kind) }
	}

	public var entries: [Entry]
	/// Like Neovim's press-enter prompt, the next key closes it; a `confirm` list instead stays until it's answered.
	public var closesOnKey: Bool
}

/// How long notices stay after the last one arrived.
public struct NoticeLifetime: Sendable {
	public var info: Duration
	public var warningOrError: Duration

	public static let standard = NoticeLifetime(info: .seconds(4), warningOrError: .seconds(8))

	public init(info: Duration, warningOrError: Duration) {
		self.info = info
		self.warningOrError = warningOrError
	}

	func of(_ severity: MessageSeverity) -> Duration { severity == .info ? info : warningOrError }
}

/// Neovim's messages (`ext_messages`), as notices and a long-output panel, with their lifetimes.
public struct MessageArea: Sendable {
	public static let visibleNotices = 3
	static let longKinds: Set<String> = ["list_cmd", "shell_cmd", "shell_out", "shell_err", "shell_ret"]
	static let longLineCount = 3

	public private(set) var notices: [Notice] = []
	public private(set) var output: MessageOutput?
	let lifetime: NoticeLifetime
	private var lastArrival: ContinuousClock.Instant?
	private var nextID = 0
	/// Where the latest message went, for `append` and `replace_last`.
	private var latest: Latest?

	private enum Latest { case notice(Int), output(Int) }

	init(lifetime: NoticeLifetime) {
		self.lifetime = lifetime
	}

	public var visibleNotices: ArraySlice<Notice> { notices.suffix(Self.visibleNotices) }

	/// When the next notice fades, if one will.
	var nextDeadline: ContinuousClock.Instant? {
		guard let lastArrival else { return nil }
		return notices.filter { !$0.isSticky }.map { lastArrival + lifetime.of($0.severity) }.min()
	}

	/// `msg_show`.
	mutating func show(kind: String, text rawText: String, replaceLast: Bool, append: Bool, id: String?, at now: ContinuousClock.Instant) {
		let text = Self.cleaned(rawText)
		if let id, replace(neovimID: id, kind: kind, text: text) {
			lastArrival = now
			return
		}
		if append, let latest {
			switch latest {
			case .notice(let i): if let index = notices.firstIndex(where: { $0.id == i }) { notices[index].text += text }
			case .output(let i): if let index = output?.entries.firstIndex(where: { $0.id == i }) { output?.entries[index].text += text }
			}
			lastArrival = now
			return
		}
		if replaceLast, let latest {
			switch latest {
			case .notice(let i): notices.removeAll { $0.id == i }
			case .output(let i): output?.entries.removeAll { $0.id == i }
			}
		}
		guard !text.isEmpty else { return }
		let id = takeID(neovimID: id)
		let isLong = Self.longKinds.contains(kind) || text.split(separator: "\n", omittingEmptySubsequences: false).count > Self.longLineCount
		if isLong || output?.closesOnKey == true {
			let entry = MessageOutput.Entry(id: id.local, neovimID: id.neovim, kind: kind, text: text)
			if output == nil { output = MessageOutput(entries: [], closesOnKey: kind != "confirm") }
			output?.entries.append(entry)
			latest = .output(id.local)
		} else {
			notices.append(Notice(id: id.local, neovimID: id.neovim, kind: kind, text: text))
			latest = .notice(id.local)
		}
		lastArrival = now
	}

	/// `msg_history_show`: replaces any output shown.
	mutating func showHistory(_ entries: [(kind: String, text: String)]) {
		output = MessageOutput(
			entries: entries.map { entry in
				let id = takeID(neovimID: nil)
				return MessageOutput.Entry(id: id.local, neovimID: nil, kind: entry.kind, text: Self.cleaned(entry.text))
			},
			closesOnKey: true)
		latest = nil
	}

	/// `msg_clear`, or an `empty` message alone in its batch: the notices go, the output panel waits for its key.
	mutating func clearNotices() {
		notices.removeAll()
		if case .notice = latest { latest = nil }
	}

	/// The command line closed, so a prompt was answered or abandoned: its `confirm` message goes with it.
	mutating func promptEnded() {
		notices.removeAll { $0.isSticky }
		if output?.closesOnKey == false { output = nil }
	}

	/// A key on its way to Neovim closes the output panel; like Neovim's press-enter prompt, Return, Space and Escape
	/// are spent closing it, and any other key goes on as a command (`:help hit-enter`). Returns whether to swallow it.
	mutating func keyPressed(_ keys: String) -> Bool {
		guard let output, output.closesOnKey else { return false }
		self.output = nil
		latest = nil
		return ["<CR>", "<Esc>", " ", "<Space>"].contains(keys)
	}

	mutating func expire(at now: ContinuousClock.Instant) {
		guard let lastArrival else { return }
		let lifetime = lifetime
		notices.removeAll { !$0.isSticky && lastArrival + lifetime.of($0.severity) <= now }
	}

	mutating func removeAll() {
		notices.removeAll()
		output = nil
		latest = nil
		lastArrival = nil
	}

	private mutating func replace(neovimID: String, kind: String, text: String) -> Bool {
		if let index = notices.firstIndex(where: { $0.neovimID == neovimID }) {
			notices[index].kind = kind
			notices[index].text = text
			latest = .notice(notices[index].id)
			return true
		}
		if let index = output?.entries.firstIndex(where: { $0.neovimID == neovimID }) {
			output?.entries[index].kind = kind
			output?.entries[index].text = text
			latest = output.map { .output($0.entries[index].id) }
			return true
		}
		return false
	}

	private mutating func takeID(neovimID: String?) -> (local: Int, neovim: String?) {
		defer { nextID += 1 }
		return (nextID, neovimID)
	}

	/// Shell output ends lines with "\r\n" and messages often end with a newline, neither of which should show.
	static func cleaned(_ text: String) -> String {
		var lines = text.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "")
		while lines.hasSuffix("\n") { lines.removeLast() }
		return lines
	}
}
