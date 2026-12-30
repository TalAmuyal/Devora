import Foundation

/// A direction as Vim names it: Control+h/j/k/l's.
public enum NeovimDirection: String, Sendable {
	case left = "h", down = "j", up = "k", right = "l"
}

/// Neovim as a prompt editor: one prompt buffer whose text is mirrored to the host, sent with `:wq`, `ZZ`,
/// Control+Return or Command+Return, and discarded with `:q` (the host plugin, `host.lua`, tells them apart).
///
/// It starts on its first `resize`, the grid's first size. A Neovim that ends on its own (`:cq`, a crash) is started
/// again with the text it last had, and says so; one that keeps ending (`restartLimit` times within `restartWindow`,
/// as a crash the text itself provokes would) is given up, through `onFailure`.
@MainActor
public final class NeovimPromptEditor {
	public let model: NeovimEditorModel
	/// The prompt's text, as Neovim last reported it.
	public private(set) var text: String
	/// The user changed the text in the editor.
	public var onTextChange: ((String) -> Void)?
	/// The user sent the prompt, with its text. The editor keeps it until the host empties it with `setText("")`, so a
	/// prompt that can't be sent yet keeps its text.
	public var onSend: ((String) -> Void)?
	/// Control+h/j/k/l found no Neovim window that way: the focus may leave the editor for the host's view on that side.
	/// Without one the key is spent, silently.
	public var onEdge: ((NeovimDirection) -> Void)?
	/// Escape in Normal mode with no count, so nothing was left for Vim to cancel: the key is the host's.
	public var onEscape: (() -> Void)?
	/// Neovim couldn't start, or kept ending: the editor is unusable.
	public var onFailure: ((Error) -> Void)?
	public var pid: Int32? { session?.pid }
	/// Neovim has started and holds the prompt; false again while it starts once more.
	public private(set) var isReady = false
	/// The draft the prompt is, whose undo history and cursor Neovim keeps between runs (none: they aren't kept).
	public private(set) var draftKey: String?
	/// What the prompt completes `/` and `@` to; none completes nothing. Changing it closes a menu it opened.
	public var completionSource: PromptCompletionSource? {
		didSet { session?.notify("nvim_exec_lua", ["DevoraHost.complete_cancel()", []]) }
	}
	/// Where what the editor notices but the user needn't see goes (the app's log, once the app sets it).
	public static var logWarning: (String) -> Void = { NSLog("%@", $0) }
	/// Where this editor's warnings go instead, when set: a test's own, since tests running in parallel would race on
	/// the shared `logWarning`.
	public var onWarning: ((String) -> Void)?

	private let spec: NeovimSpawnSpec
	private(set) var session: NeovimSession?
	private var size: (cols: Int, rows: Int)?
	private var lines: [String] = []
	/// What `setText` last asked Neovim for, until Neovim has it.
	private var requestedText: String?
	private var stopped = false
	private let restartLimit: Int
	private let restartWindow: Duration
	/// When Neovim ended on its own, within the last `restartWindow`.
	private var recentEnds: [ContinuousClock.Instant] = []
	/// The word list `zg` adds to (none is the config's own), and the one the running Neovim has.
	public private(set) var spellFile: String?
	private var appliedSpellFile: String?
	/// The colours for the current appearance, and those the running Neovim has.
	public private(set) var palette: NeovimPalette?
	private var appliedPalette: NeovimPalette?

	public init(
		spec: NeovimSpawnSpec, text: String, draftKey: String?, noticeLifetime: NoticeLifetime, restartLimit: Int = 3,
		restartWindow: Duration = .seconds(60)
	) {
		model = NeovimEditorModel(noticeLifetime: noticeLifetime)
		self.spec = spec
		self.text = text
		self.draftKey = draftKey
		self.restartLimit = restartLimit
		self.restartWindow = restartWindow
	}

	/// Pastes `text` as Neovim pastes from a terminal (`nvim_paste`): into the text in insert mode, after the cursor
	/// in normal mode.
	public func paste(_ pasted: String) {
		session?.notify("nvim_paste", [.string(pasted), true, -1])
	}

	/// Where Neovim finds the palette it starts with: the host plugin applies it before Neovim's first redraw.
	static let paletteEnvironmentKey = "DEVORA_NVIM_PALETTE"

	/// The colours for the current appearance. Set before the first `resize`, Neovim starts with them, so its first
	/// redraw is already in them; a later one reaches Neovim as soon as it can take it, a restart included.
	public func setPalette(_ newPalette: NeovimPalette) {
		guard newPalette != palette else { return }
		palette = newPalette
		model.assumeDefaultColors(fg: newPalette.fg.packed, bg: newPalette.bg.packed)
		sendPaletteIfNeeded()
	}

	private func sendPaletteIfNeeded() {
		guard isReady, let palette, palette != appliedPalette else { return }
		appliedPalette = palette
		session?.notify("nvim_exec_lua", ["DevoraHost.apply_palette(vim.json.decode(...))", [.string(palette.json)]])
	}

	/// The word list `zg` adds to, already checked by the core; none is the config's own. Kept across a restart.
	public func setSpellFile(_ path: String?) {
		spellFile = path
		sendSpellFileIfNeeded()
	}

	private func sendSpellFileIfNeeded() {
		guard isReady, spellFile != appliedSpellFile else { return }
		appliedSpellFile = spellFile
		session?.notify("nvim_exec_lua", ["DevoraHost.set_spellfile(...)", [spellFile.map(MsgPack.string) ?? .nil]])
	}

	/// The grid's size in cells; the first starts Neovim.
	public func resize(cols: Int, rows: Int) {
		let first = size == nil
		size = (cols, rows)
		if first {
			Task { await start(notice: nil) }
		} else {
			session?.resize(cols: cols, rows: rows)
		}
	}

	/// Keys in Neovim's notation (`<C-x>`, `<lt>` for `<`). The key that closes the output panel may be spent on it.
	public func input(_ keys: String) {
		if model.keyPressed(keys) { return }
		session?.input(keys)
	}

	/// The focus comes into the editor from the host's view on `side`: it lands in the nearest window on that side.
	public func enter(from side: NeovimDirection) {
		session?.notify("nvim_exec_lua", ["DevoraHost.enter(...)", [.string(side.rawValue)]])
	}

	/// The text changed outside the editor (the prompt was sent and emptied, or its draft replaced): Neovim takes it as
	/// one change, which `u` undoes.
	///
	/// `text` follows once Neovim has it: keys typed meanwhile can reach it first, since Neovim takes input ahead of
	/// other requests.
	public func setText(_ newText: String) {
		guard newText != (requestedText ?? text) else { return }
		// Before the prompt is set up, it starts with the new text.
		guard isReady else {
			text = newText
			return
		}
		requestedText = newText
		// Its answer isn't needed: the lines event that follows is what tells it took.
		session?.notify("nvim_exec_lua", ["DevoraHost.set_text(...)", [.string(newText)]])
	}

	/// The prompt is now another draft, holding `newText` (its text is the host's to keep): the current draft's history
	/// is saved, and the new one starts with its own, not the previous draft's.
	public func switchDraft(to key: String?, text newText: String) {
		guard key != draftKey else { return setText(newText) }
		draftKey = key
		guard isReady else {
			text = newText
			return
		}
		requestedText = newText
		session?.notify("nvim_exec_lua", ["DevoraHost.switch_draft(...)", [key.map(MsgPack.string) ?? .nil, .string(newText)]])
	}

	public func shutdown() async {
		stopped = true
		// The draft's history and cursor, written while Neovim still has its buffer, which its exit unloads first.
		if isReady, draftKey != nil, let session { await Self.saveDraft(session, within: .milliseconds(500)) }
		isReady = false
		model.removeOverlays()
		await session?.shutdown()
		session = nil
	}

	/// Asks the host to save the draft, waiting at most `limit`: a Neovim stuck at a prompt answers nothing, and the
	/// shutdown that follows mustn't wait on it. The request left behind fails once Neovim is gone.
	private static func saveDraft(_ session: NeovimSession, within limit: Duration) async {
		await withCheckedContinuation { (finished: CheckedContinuation<Void, Never>) in
			var resumed = false
			func finish() {
				guard !resumed else { return }
				resumed = true
				finished.resume()
			}
			Task { @MainActor in
				_ = try? await session.request("nvim_exec_lua", ["DevoraHost.save_draft()", []])
				finish()
			}
			Task { @MainActor in
				try? await Task.sleep(for: limit)
				finish()
			}
		}
	}

	private func start(notice: String?) async {
		guard let size, !stopped else { return }
		var spec = spec
		appliedPalette = palette
		if let palette { spec.environment[Self.paletteEnvironmentKey] = palette.json }
		let session = NeovimSession(spec: spec)
		session.onRedraw = { [weak self] events in self?.model.apply(events) }
		session.onNotification = { [weak self] method, params in self?.received(method, params) }
		self.session = session
		model.removeOverlays()
		lines = []
		requestedText = nil
		do {
			try await session.start(cols: size.cols, rows: size.rows)
			_ = try await session.request("nvim_exec_lua", [
				"DevoraHost.setup_prompt(...)",
				[.string(text), notice.map(MsgPack.string) ?? .nil, draftKey.map(MsgPack.string) ?? .nil],
			])
			// Awaited, ahead of the first keys typed: Neovim takes input ahead of a notification.
			appliedSpellFile = spellFile
			if let spellFile {
				_ = try await session.request("nvim_exec_lua", ["DevoraHost.set_spellfile(...)", [.string(spellFile)]])
			}
			// `send_buffer` makes the first lines event the whole text, so the mirror starts in sync.
			_ = try await session.request("nvim_buf_attach", [0, true, .map([])])
			// Only once it has started: a Neovim that ends while starting would otherwise be started again forever.
			session.onExit = { [weak self] _ in self?.exited() }
			isReady = true
			// The appearance changed while Neovim was starting.
			sendPaletteIfNeeded()
			// The list changed while Neovim was starting.
			sendSpellFileIfNeeded()
		} catch {
			await session.kill()
			guard !stopped else { return }
			self.session = nil
			model.removeOverlays()
			onFailure?(error)
		}
	}

	private func exited() {
		session = nil
		isReady = false
		guard !stopped else { return }
		let now = ContinuousClock.now
		recentEnds = recentEnds.filter { now - $0 < restartWindow } + [now]
		guard recentEnds.count < restartLimit else {
			model.removeOverlays()
			onFailure?(NeovimRPCError(method: "start", payload: .string("nvim ended \(recentEnds.count) times within \(restartWindow)")))
			return
		}
		Task { await start(notice: "Neovim ended, and started again with your draft.") }
	}

	private func received(_ method: String, _ params: [MsgPack]) {
		switch method {
		case "nvim_buf_lines_event":
			applyLines(params)
		case "devora_send":
			onSend?(params.first?.string ?? text)
		case "devora_log":
			if let message = params.first?.string { (onWarning ?? Self.logWarning)("Neovim prompt editor: \(message)") }
		case "devora_complete":
			complete(params)
		case "devora_edge":
			if let direction = params.first?.string.flatMap(NeovimDirection.init(rawValue:)) { onEdge?(direction) }
		case "devora_escape":
			onEscape?()
		default:
			break
		}
	}

	/// `[id, kind, typed]`: answered with the source's completions, or none, as `DevoraHost.complete_answer(id, items)`;
	/// the host drops an answer that came too late.
	private func complete(_ params: [MsgPack]) {
		guard params.count >= 3, let id = params[0].int, let kindName = params[1].string,
			let kind = PromptCompletionRequest.Kind(rawValue: kindName), let typed = params[2].string
		else { return }
		let source = completionSource
		Task { [weak self] in
			let items = await source?(PromptCompletionRequest(kind: kind, typed: typed)) ?? []
			guard let session = self?.session else { return }
			let answer: [MsgPack] = items.map { item in
				.map([
					.init("word", .string(item.word)), .init("description", .string(item.description)),
					.init("hint", .string(item.hint)),
				])
			}
			session.notify("nvim_exec_lua", ["DevoraHost.complete_answer(...)", [.int(Int64(id)), .array(answer)]])
		}
	}

	/// `[buf, changedtick, firstline, lastline, linedata, more]`: lines `firstline..<lastline` (`-1`: to the end) are
	/// replaced with `linedata`.
	private func applyLines(_ params: [MsgPack]) {
		guard params.count >= 5, let first = params[2].int, let last = params[3].int else { return }
		let data = (params[4].array ?? []).map { $0.string ?? "" }
		let end = last == -1 ? lines.count : min(last, lines.count)
		lines.replaceSubrange(min(first, lines.count)..<end, with: data)
		let newText = lines.joined(separator: "\n")
		guard newText != text else { return }
		text = newText
		if newText == requestedText {
			requestedText = nil
		} else {
			onTextChange?(newText)
		}
	}
}
