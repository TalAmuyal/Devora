import AppKit
import WebRendering
import SwiftUI

/// The native agent transcript (ADR-014): an `NSTableView` of hosted SwiftUI rows, fed `AgentChat`'s items.
///
/// It follows the bottom while the reader is there, keeps the visible row in place otherwise (through streaming, older
/// pages and every height correction), asks for an older page near the top, and reports where the reader is, as the
/// web transcript does. Row heights are estimated until measured (`RowHeights`): the visible rows are measured at once,
/// and the rest a few milliseconds per frame, nearest first, until every row is exact; then the display link stops.
@MainActor
public final class TranscriptScrollView: NSScrollView, NSTableViewDataSource, NSTableViewDelegate {
	/// Distance from the bottom within which the reader is following it, and from the top that asks for older history.
	static let followSlack: CGFloat = 24
	static let olderSlack: CGFloat = 80
	/// The idle measurement's budget per frame.
	static let measureBudget: CFTimeInterval = 0.002

	let table = TranscriptTable()
	/// The rows accessibility was last told it sees (`TranscriptTable.exposedRows`).
	private var announcedExposure: Range<Int>?
	/// How many times accessibility was told the exposed rows changed; for tests.
	private(set) var exposureAnnouncements = 0
	/// The rows: the chat's items, with a card after each question's tool row (`TranscriptEntry.layout`).
	private(set) var entries: [TranscriptEntry] = []
	var items: [TranscriptItem] { entries.compactMap(\.item) }
	var hasOlder = false
	/// Where the reader is, 250 ms after a scroll: the top row and its offset, or nil at the bottom.
	var onScroll: (ChatScrollAnchor?) -> Void = { _ in }
	var onNeedsOlder: () -> Void = {}
	/// Answers a card's question: its request id, the action ("allow", "deny", "always") and the card's generation.
	var onAnswer: (String, String, UInt64) -> Void = { _, _, _ in }

	/// Stops the wheel trace's drawing heartbeat (`WheelTrace.noteDrawing`).
	private var stopNotingDrawing: (() -> Void)?
	private var heights = RowHeights()
	/// The height the table was last given for each row, which is what it lays the row out at: an estimate can change
	/// after the table took it (the calibration learns from every measurement), so a measurement is compared with this.
	private(set) var tableHeights: [TranscriptEntry.Key: CGFloat] = [:]
	private var documents: [UInt64: (text: String, document: MarkdownDocument)] = [:]
	/// The thinking and tool rows the reader expanded, by sequence: kept through updates, cell reuse and older pages.
	private var expanded: Set<UInt64> = []
	private var pending = IndexSet()
	private let measurer = NSHostingView(rootView: AnyView(EmptyView()))
	private var idle: CADisplayLink?
	private var following = true
	/// Set while the view moves itself, so that only the reader's scrolls count as theirs.
	private var adjusting = false
	/// Set while the table applies new heights. It resizes, and the clip view keeps its place, so the bounds change; that
	/// change is handled once the table is done, since measuring inside it would call `noteHeightOfRows` reentrantly,
	/// which AppKit warns will become an assert.
	private var notingHeights = false
	private var boundsChangedWhileNoting = false
	private var restoring: ChatScrollAnchor?
	private var olderRequested = false
	private var scrollReport: Task<Void, Never>?
	private var laidOutWidth: CGFloat = 0
	private var lastTop: CGFloat = 0
	private var wheelRouting = WheelRouting()
	private var wheelMonitor: Any?
	/// Draws the rows' Mermaid diagrams, in the web renderer, as the previews draw them.
	private let renderer: MermaidRenderer
	/// The diagrams' colors, the web renderer's CSS variables for the view's appearance (`WebPalette`, followed by `PaletteFollower`); the rows' own
	/// colors are the system's, which follow the appearance by themselves.
	var diagramTheme: [String: String] = [:] {
		didSet {
			guard diagramTheme != oldValue, !entries.isEmpty else { return }
			// The rows showing take the new drawings' keys at once; the others as they come into view.
			table.reloadData(forRowIndexes: IndexSet(integersIn: Range(table.rows(in: table.visibleRect)) ?? 0..<0), columnIndexes: [0])
			// Every diagram is drawn again in the new colors: their rows' heights are estimates until then.
			findPending()
			measureVisible()
			scheduleIdle()
		}
	}
	let colors = TranscriptTheme()
	/// What time it is, for the rows' times ("today" is the clock's day); a test sets it to change the day.
	var clock: () -> Date = Date.init
	private var diagramToken: UUID?
	private(set) var measurements = 0

	/// Drops the clicks on a permission card's buttons that come right after they appear.
	let clickGuard: PermissionClickGuard
	/// Whether the transcript is what the user sees: false in a tab that isn't showing, or under a page that covers the
	/// window, where the table still calls its rows visible. A card's delay starts only once it is really on screen.
	var isOnScreen = true {
		didSet { if isOnScreen, !oldValue { noteShownCardsSoon() } }
	}
	private var notingShownCards = false

	init(
		anchor: ChatScrollAnchor?, renderer: MermaidRenderer = .shared,
		clickGuard: PermissionClickGuard = PermissionClickGuard(environment: ProcessInfo.processInfo.environment)
	) {
		self.renderer = renderer
		self.clickGuard = clickGuard
		restoring = anchor
		following = anchor == nil
		super.init(frame: .zero)
		measurer.safeAreaRegions = []
		diagramToken = renderer.observe { [weak self] key in self?.diagramDrawn(key) }
		let column = NSTableColumn(identifier: .init("row"))
		column.resizingMask = .autoresizingMask
		table.addTableColumn(column)
		table.headerView = nil
		table.style = .plain
		table.selectionHighlightStyle = .none
		table.intercellSpacing = .zero
		table.backgroundColor = .clear
		table.usesAutomaticRowHeights = false
		table.columnAutoresizingStyle = .uniformColumnAutoresizingStyle
		table.dataSource = self
		table.delegate = self
		table.setAccessibilityLabel("Agent transcript")
		table.setAccessibilityIdentifier("agent-transcript")
		documentView = table
		setAccessibilityIdentifier("agent-transcript-scroll")
		hasVerticalScroller = true
		drawsBackground = false
		contentView.postsBoundsChangedNotifications = true
		contentView.postsFrameChangedNotifications = true
		NotificationCenter.default.addObserver(
			self, selector: #selector(boundsChanged), name: NSView.boundsDidChangeNotification, object: contentView)
		NotificationCenter.default.addObserver(
			self, selector: #selector(frameChanged), name: NSView.frameDidChangeNotification, object: contentView)
		// A row's measured height replacing its estimate moves the rows after it, with no scroll.
		table.postsFrameChangedNotifications = true
		NotificationCenter.default.addObserver(
			self, selector: #selector(tableFrameChanged), name: NSView.frameDidChangeNotification, object: table)
		paletteChanged()
		follower = PaletteFollower(self) { [weak self] in self?.paletteChanged() }
		// A new day shows yesterday's rows with their date, and a time zone or locale changes how every time reads.
		for name in [Notification.Name.NSCalendarDayChanged, .NSSystemTimeZoneDidChange, NSLocale.currentLocaleDidChangeNotification] {
			clockObservers.append(
				NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
					MainActor.assumeIsolated { self?.timesChanged() }
				})
		}
	}

	private var follower: PaletteFollower?
	private var clockObservers: [NSObjectProtocol] = []
	/// Bumped when the time zone or locale changes, or the day: how the rows' times read changed.
	private var timesRead = 0
	private var cachedDay: DateInterval?
	/// Today, by the clock, in the user's calendar.
	private var today: DateInterval {
		let now = clock()
		if let day = cachedDay, day.contains(now) { return day }
		let day = Calendar.autoupdatingCurrent.dateInterval(of: .day, for: now) ?? DateInterval(start: now, duration: 0)
		cachedDay = day
		return day
	}

	/// The rows' times read differently now: the visible rows are drawn and measured again at once, keeping the bottom or
	/// the reader's place, and the rest as they come into view, as after a diagram is drawn.
	func timesChanged() {
		timesRead += 1
		cachedDay = nil
		guard !entries.isEmpty else { return }
		let anchor = following ? nil : visiblePin
		findPending()
		let visible = visibleRows
		table.reloadData(forRowIndexes: visible, columnIndexes: [0])
		let changed = measure(visible)
		if !changed.isEmpty { noteHeights(changed, keeping: anchor) }
		scheduleIdle()
	}

	private func paletteChanged() {
		diagramTheme = WebPalette.variables(for: effectiveAppearance, page: .windowBackgroundColor)
	}

	required init?(coder: NSCoder) { fatalError("not used") }

	isolated deinit {
		if let diagramToken { renderer.stopObserving(diagramToken) }
		idle?.invalidate()
		scrollReport?.cancel()
		if let wheelMonitor { NSEvent.removeMonitor(wheelMonitor) }
		for observer in clockObservers { NotificationCenter.default.removeObserver(observer) }
	}

	var width: CGFloat { max(200, contentView.bounds.width) }

	var distanceFromBottom: CGFloat { max(0, table.bounds.height - contentView.bounds.maxY) }

	/// The first item row whose bottom is below the visible area's top, and how far its top is from that top. A card on
	/// top counts as the item row above it, since a saved position is an item's: the card is gone when it comes back.
	var visibleAnchor: ChatScrollAnchor? {
		guard let top = visibleRow else { return nil }
		let row = (0...top).reversed().first { entries[$0].item != nil } ?? entries.indices.first { entries[$0].item != nil }
		guard let row, let item = entries[row].item else { return nil }
		return ChatScrollAnchor(sequence: item.sequence, offset: Int32((table.rect(ofRow: row).minY - contentView.bounds.minY).rounded()))
	}

	/// A row kept in place across an update, with its exact offset: a rounded one would drift with every correction.
	private struct Pin {
		let key: TranscriptEntry.Key
		let offset: CGFloat
	}

	private func pin(_ row: Int) -> Pin {
		Pin(key: entries[row].key, offset: table.rect(ofRow: row).minY - contentView.bounds.minY)
	}

	private var visibleRow: Int? {
		let row = table.row(at: NSPoint(x: 1, y: contentView.bounds.minY + 0.5))
		return row >= 0 && row < entries.count ? row : nil
	}

	private var visiblePin: Pin? { visibleRow.map(pin) }

	/// The row to keep in place across an update to `new`: the top visible one, or, when the update drops it (a system
	/// message the reader hid), the nearest one above it that stays, else below it.
	private func keptPin(in new: [TranscriptEntry]) -> Pin? {
		guard let top = visibleRow else { return nil }
		let keys = Set(new.map(\.key))
		let rows = Array((0...top).reversed()) + Array((top + 1)..<entries.count)
		return rows.first { keys.contains(entries[$0].key) }.map(pin)
	}

	/// Whether the transcript shows its system messages (`TranscriptVisibility.system`); the chat's own setting.
	var showsSystem = false
	/// The setting the rows were last laid out with: a change is the reader's toggle, after which the position is saved.
	private var laidOutShowsSystem = false
	/// The first item the chat holds, shown or not: an older page arriving moves it back.
	private var firstHeld: UInt64?

	/// Whether every row has its measured height (the idle measurement has nothing left to do).
	var isSettled: Bool { pending.isEmpty && idle == nil }

	// MARK: Updates

	/// Shows `items` (those the chat shows: `TranscriptVisibility`, system messages only with `showsSystem`), with a
	/// card for each of `questions`, whose answers carry `generation`; cards always show. A row not shown isn't laid out,
	/// so it is never measured.
	func apply(_ items: [TranscriptItem], questions: [PermissionQuestion] = [], generation: UInt64 = 0) {
		noteShownCardsSoon()
		let olderArrived = items.first.map { first in firstHeld.map { first.sequence < $0 } ?? false } ?? false
		firstHeld = items.first?.sequence
		if olderArrived { olderRequested = false }
		let items = items.filter { $0.visibility == .always || ($0.visibility == .system && showsSystem) }
		let new = TranscriptEntry.layout(items, questions: questions, generation: generation)
		let toggled = showsSystem != laidOutShowsSystem
		laidOutShowsSystem = showsSystem
		let change = TranscriptChange(from: entries, to: new)
		guard change != .none else {
			askForOlderIfNeeded(emptyPage: olderArrived)
			return
		}
		let anchor = following ? nil : keptPin(in: new)
		let firstLoad = entries.isEmpty
		entries = new
		let sequences = Set(items.map(\.sequence))
		documents = documents.filter { sequences.contains($0.key) }
		adjusting = true
		defer { adjusting = false }
		let inserted: Range<Int>
		switch change {
		case .none: return
		case .prepended(let count):
			olderRequested = false
			table.insertRows(at: IndexSet(0..<count), withAnimation: [])
			inserted = 0..<count
		case .updated(let changed, let removedFromTop, let appended, let removedFromBottom):
			let oldCount = table.numberOfRows
			table.beginUpdates()
			if removedFromBottom > 0 {
				table.removeRows(at: IndexSet((oldCount - removedFromBottom)..<oldCount), withAnimation: [])
			}
			if removedFromTop > 0 { table.removeRows(at: IndexSet(0..<removedFromTop), withAnimation: []) }
			if !changed.isEmpty {
				let rows = IndexSet(changed)
				withoutAnimation { table.noteHeightOfRows(withIndexesChanged: rows) }
				table.reloadData(forRowIndexes: rows, columnIndexes: [0])
			}
			inserted = (new.count - appended)..<new.count
			if appended > 0 { table.insertRows(at: IndexSet(inserted), withAnimation: []) }
			table.endUpdates()
		case .reloaded:
			table.reloadData()
			inserted = new.indices
		}
		layOut(inserted)
		let keys = Set(new.map(\.key))
		heights.keep(only: keys)
		tableHeights = tableHeights.filter { keys.contains($0.key) }
		findPending()
		var kept: Pin?
		if firstLoad, let saved = restoring {
			// The saved position, once: at its row if the transcript has it, otherwise at the bottom, as the web one does.
			// Its row stays put while the rows around it are measured.
			// A position on a row now hidden is the nearest shown row's above it.
			restoring = nil
			let row = items.last { $0.sequence <= saved.sequence }
			following = row == nil
			kept = row.map { Pin(key: .item($0.sequence), offset: CGFloat(saved.offset)) }
			settle(kept)
		}
		measureVisible(keeping: kept)
		settle(anchor)
		scheduleIdle()
		// The reader's position is now on a row that stays shown; saved, so that it never names a hidden one.
		if toggled && !following { onScroll(visibleAnchor) }
		askForOlderIfNeeded(emptyPage: false)
	}

	// MARK: Heights

	public func numberOfRows(in tableView: NSTableView) -> Int { entries.count }

	public func tableView(_ tableView: NSTableView, heightOfRow row: Int) -> CGFloat {
		let height = heights.height(entries[row], expanded: isExpanded(row), width: width)
		tableHeights[entries[row].key] = height
		return height
	}

	/// Has the table take the inserted rows' heights now. After some batch updates `NSTableView` asks for only part of the
	/// inserted rows' heights and estimates the rest itself; when it asks for them later, at a layout of its own, the rows
	/// below move outside `settle`, and the hosted rows' accessibility frames stay where the rows were. Asking for a row's
	/// rect makes the table ask for its height; `noteHeightOfRows` doesn't, it estimates again. AppKit doesn't document
	/// either, so `TranscriptScrollViewTests` pins it.
	private func layOut(_ rows: Range<Int>) {
		for row in rows { _ = table.rect(ofRow: row) }
	}

	public func tableView(_ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int) -> NSView? {
		let identifier = NSUserInterfaceItemIdentifier("transcript-row")
		let cell = tableView.makeView(withIdentifier: identifier, owner: nil) as? TranscriptCell ?? TranscriptCell(identifier: identifier)
		cell.show(view(row))
		return cell
	}

	/// What row `row` draws, with its actions bound to this view.
	func view(_ row: Int) -> TranscriptEntryView {
		switch entries[row] {
		case .item(let item):
			let sequence = item.sequence
			return TranscriptEntryView(model: .row(model(row)), theme: colors, toggle: { [weak self] in self?.toggle(sequence) })
		case .card(let card):
			let id = card.question.requestId
			return TranscriptEntryView(
				model: .card(card), theme: colors,
				answer: { [weak self] action in
					guard let self, clickGuard.accepts(id) else { return }
					onAnswer(id, action, card.generation)
				})
		}
	}

	public func tableView(_ tableView: NSTableView, didRemove rowView: NSTableRowView, forRow row: Int) {
		// A row that scrolled away keeps its cell for reuse; until it shows another row, it shows (and exposes) nothing.
		(rowView.view(atColumn: 0) as? TranscriptCell)?.clear()
	}

	public func tableView(_ tableView: NSTableView, shouldSelectRow row: Int) -> Bool { false }

	private func isExpanded(_ row: Int) -> Bool { entries[row].item.map { expanded.contains($0.sequence) } ?? false }

	/// An item row's model (`row` must be an item's).
	private func model(_ row: Int) -> TranscriptRowModel {
		guard let item = entries[row].item else { preconditionFailure("row \(row) is a card") }
		let expanded = isExpanded(row)
		// A collapsed thought shows only its summary, so it isn't parsed until it opens.
		guard let text = TranscriptRowModel.markdown(of: item.content), expanded || RowHeights.Kind(item) != .thinking else {
			return TranscriptRowModel(item, document: nil, expanded: expanded, now: clock(), calendar: .autoupdatingCurrent)
		}
		let document: MarkdownDocument
		if let cached = documents[item.sequence], cached.text == text {
			document = cached.document
		} else {
			document = MarkdownDocument(text)
			documents[item.sequence] = (text, document)
		}
		return TranscriptRowModel(
			item, document: document, expanded: expanded, diagrams: diagrams(of: item, in: document, requesting: true),
			now: clock(), calendar: .autoupdatingCurrent)
	}

	// MARK: Diagrams

	/// The width a diagram is drawn at: a reply's, inside the row's margins (`TranscriptRow.replyInset`).
	private var diagramWidth: Int { Int(width - TranscriptRow.replyInset) }

	func diagramKey(_ source: String) -> DiagramKey {
		DiagramKey(source: source, width: diagramWidth, scale: window?.backingScaleFactor ?? 2, theme: diagramTheme)
	}

	/// The outcome of each of `document`'s diagrams, asking the renderer for those it hasn't drawn; nil while the item
	/// streams, since a diagram half written can't be drawn (the web transcript shows its source too).
	private func diagrams(of item: TranscriptItem, in document: MarkdownDocument, requesting: Bool) -> [String: DiagramOutcome]? {
		let sources = document.diagrams
		guard !sources.isEmpty, item.state != .streaming else { return nil }
		var outcomes: [String: DiagramOutcome] = [:]
		for source in sources {
			let key = diagramKey(source)
			if let outcome = renderer.outcome(key) {
				outcomes[source] = outcome
			} else {
				// A live resize asks for a drawing at every width it passes; it waits for the end of the resize instead.
				if requesting, !inLiveResize { renderer.request(key, theme: diagramTheme) }
				outcomes[source] = .pending
			}
		}
		return outcomes
	}

	/// A fingerprint of what the row draws beyond its item, its diagrams as drawn and how its time reads, so a measured
	/// height is exact only for them; 0 for a card. It runs for every row on every update, so it formats no time: a time
	/// reads differently only when its stamp leaves today, or the time zone or locale changes (`timesRead`).
	private func drawnPrint(_ row: Int) -> Int {
		guard let item = entries[row].item else { return 0 }
		var hasher = Hasher()
		if let createdAt = item.createdAt {
			hasher.combine(today.contains(createdAt))
			hasher.combine(timesRead)
		}
		guard let document = documents[item.sequence]?.document,
			let outcomes = diagrams(of: item, in: document, requesting: false)
		else { return hasher.finalize() }
		for source in document.diagrams {
			switch outcomes[source] {
			case .drawn(let drawn): hasher.combine(ObjectIdentifier(drawn.image))
			case .failed: hasher.combine(1)
			case .pending, nil: hasher.combine(0)
			}
		}
		return hasher.finalize()
	}

	/// A diagram the renderer finished: the rows showing it are measured again, the visible ones at once, as any height
	/// correction, keeping the bottom or the rows the reader already saw in place.
	private func diagramDrawn(_ key: DiagramKey) {
		guard key.width == diagramWidth, key.theme == DiagramKey.hash(diagramTheme) else { return }
		let rows = IndexSet(entries.indices.filter { row in
			guard let item = entries[row].item, item.state != .streaming else { return false }
			return documents[item.sequence]?.document.diagrams.contains(key.source) ?? false
		})
		guard !rows.isEmpty else { return }
		pending.formUnion(rows)
		let visible = visibleRows.intersection(rows)
		if !visible.isEmpty {
			let anchor = following ? nil : seenPin(visibleRows, besides: visible)
			table.reloadData(forRowIndexes: visible, columnIndexes: [0])
			let changed = measure(visible)
			if !changed.isEmpty { noteHeights(changed, keeping: anchor) }
		}
		scheduleIdle()
	}

	private func findPending() {
		let width = width
		pending = IndexSet(entries.indices.filter { !heights.isExact(entries[$0], expanded: isExpanded($0), drawn: drawnPrint($0), width: width) })
	}

	/// The item rows, as table rows.
	private var itemRows: [Int] { entries.indices.filter { entries[$0].item != nil } }

	// MARK: Expansion

	/// Expands or collapses a thinking or tool row, keeping its top where it is: its body opens or closes below it.
	func toggle(_ sequence: UInt64) {
		guard let row = entries.firstIndex(where: { $0.key == .item(sequence) }), model(row).collapsible else { return }
		if expanded.remove(sequence) == nil { expanded.insert(sequence) }
		// The row the reader clicked stays put, even at the bottom: its body opens below it, and following the bottom
		// resumes only if the bottom is still in view.
		let anchor = pin(row)
		following = false
		pending.insert(row)
		table.reloadData(forRowIndexes: [row], columnIndexes: [0])
		// The table has the other state's height, whatever the cache estimated for this one.
		_ = measure([row])
		noteHeights([row], keeping: anchor)
		following = distanceFromBottom < Self.followSlack
		reportScrollLater()
	}

	/// Whether the first row of `kind` is expanded (the test bridge's `thinkingOpen` and `toolOpen`).
	func isFirstExpanded(_ kind: TranscriptRowModel.Kind) -> Bool {
		itemRows.first { model($0).kind == kind }.map(isExpanded) ?? false
	}

	/// Toggles the first row of `kind`, as clicking its summary does (the test bridge's `toggleThinking` and `toggleTool`).
	public func toggleFirst(_ kind: TranscriptRowModel.Kind) {
		if let row = itemRows.first(where: { model($0).kind == kind }), let item = entries[row].item { toggle(item.sequence) }
	}

	/// Measures `rows` that aren't exact yet, and returns those whose height changed, for the table to be told.
	private func measure(_ rows: some Sequence<Int>) -> IndexSet {
		let width = width
		var changed = IndexSet()
		for row in rows where pending.contains(row) {
			let entry = entries[row]
			let expanded = isExpanded(row)
			measurer.rootView = AnyView(view(row).frame(width: width))
			measurements += 1
			let height = max(1, ceil(measurer.fittingSize.height))
			heights.record(entry, expanded: expanded, drawn: drawnPrint(row), width: width, height: height)
			pending.remove(row)
			if height != tableHeights[entry.key] { changed.insert(row) }
		}
		return changed
	}

	/// Makes the visible rows exact, at once: the reader never sees an estimated row settle. The corrections keep `kept`
	/// in place, or else the rows the reader already saw.
	private func measureVisible(keeping kept: Pin? = nil) {
		guard !pending.isEmpty else { return }
		for _ in 0..<3 {
			let visible = visibleRows
			let fresh = visible.intersection(pending)
			let anchor = kept ?? seenPin(visible, besides: fresh)
			let changed = measure(fresh)
			guard !changed.isEmpty else { return }
			noteHeights(changed, keeping: anchor)
		}
	}

	/// The strip at the bottom of a card's row where its buttons are, as tall as the buttons and the card's padding there.
	static let cardButtonsHeight: CGFloat = 44

	/// Starts the delay of every card whose buttons are on screen now. Called on the main actor's next turn after
	/// anything that can bring them there (a scroll, new rows, a resize, a row's height changing, the tab showing), since
	/// some of those happen while the table lays its rows out.
	func noteShownCardsSoon() {
		guard !notingShownCards else { return }
		notingShownCards = true
		Task { @MainActor [weak self] in
			self?.notingShownCards = false
			self?.noteShownCards()
			self?.noteExposure()
		}
	}

	/// Tells accessibility its rows changed when the rows near the view (`TranscriptTable.exposedRows`) did: once per
	/// change of the range, not per scroll tick, since each notice has assistive apps read the table again. Runs with
	/// `noteShownCards`, after whatever can move the range (a scroll, new rows, a resize, the tab showing).
	func noteExposure() {
		let exposed = table.exposedRows
		guard exposed != announcedExposure else { return }
		announcedExposure = exposed
		exposureAnnouncements += 1
		NSAccessibility.post(element: table, notification: .layoutChanged)
	}

	/// "On screen" is the table's to say, not SwiftUI's `onAppear` (the scroll view prepares rows beyond what shows), and
	/// it is the buttons', the last `cardButtonsHeight` of the card's row: a tall card with only its top showing hasn't
	/// appeared yet.
	func noteShownCards() {
		clickGuard.keep(Set(entries.compactMap { if case .card(let card) = $0 { card.question.requestId } else { nil } }))
		guard isOnScreen, window != nil else { return }
		let visible = contentView.bounds
		for row in visibleRows {
			guard case .card(let card) = entries[row] else { continue }
			let rect = table.rect(ofRow: row)
			let buttons = NSRect(x: rect.minX, y: max(rect.minY, rect.maxY - Self.cardButtonsHeight), width: rect.width, height: min(rect.height, Self.cardButtonsHeight))
			// Enough of the buttons to click: their middle line.
			if visible.contains(NSPoint(x: visible.midX, y: buttons.midY)) { clickGuard.noteShown(card.question.requestId) }
		}
	}

	@objc private func tableFrameChanged() { noteShownCardsSoon() }

	private var visibleRows: IndexSet {
		let visible = table.rows(in: contentView.bounds)
		return IndexSet(integersIn: visible.location..<(visible.location + visible.length))
	}

	/// The first visible row that was exact before `fresh` were measured, so a correction grows toward the side the reader
	/// hasn't seen: scrolling up, the row that just came into view at the top settles upward, and the rows below it stay.
	/// With no such row (a jump to rows never seen), the top visible row.
	private func seenPin(_ visible: IndexSet, besides fresh: IndexSet) -> Pin? {
		visible.subtracting(fresh).first.map(pin) ?? visiblePin
	}

	/// Applies new heights without moving what the reader sees: the bottom while following, otherwise `anchor`.
	private func noteHeights(_ rows: IndexSet, keeping anchor: Pin?) {
		assert(!notingHeights, "noteHeightOfRows must not be called while the table applies heights")
		let wasAdjusting = adjusting
		adjusting = true
		notingHeights = true
		withoutAnimation { table.noteHeightOfRows(withIndexesChanged: rows) }
		notingHeights = false
		if boundsChangedWhileNoting {
			boundsChangedWhileNoting = false
			boundsChanged()
		}
		settle(anchor)
		adjusting = wasAdjusting
	}

	/// `noteHeightOfRows` animates the rows to their new heights unless told not to; a correction must not show.
	private func withoutAnimation(_ change: () -> Void) {
		NSAnimationContext.runAnimationGroup { context in
			context.duration = 0
			context.allowsImplicitAnimation = false
			change()
		}
	}

	private func settle(_ anchor: Pin?) {
		// Only the geometry: the rows' rects and the table's height. The cells lay out when they draw.
		table.tile()
		if following {
			scrollToBottom()
		} else if let anchor, let row = entries.firstIndex(where: { $0.key == anchor.key }) {
			setTop(table.rect(ofRow: row).minY - anchor.offset)
		}
	}

	// MARK: Idle measurement

	private func scheduleIdle() {
		guard !pending.isEmpty, idle == nil, window != nil, !inLiveResize else { return }
		let link = displayLink(target: self, selector: #selector(measureIdle))
		link.add(to: .main, forMode: .common)
		idle = link
	}

	private func stopIdle() {
		idle?.invalidate()
		idle = nil
	}

	@objc func measureIdle() {
		guard !pending.isEmpty, !inLiveResize else { return stopIdle() }
		let start = CACurrentMediaTime()
		let visible = visibleRows
		let anchor = seenPin(visible, besides: visible.intersection(pending))
		let center = ((visible.first ?? 0) + (visible.last ?? 0)) / 2
		var changed = IndexSet()
		while CACurrentMediaTime() - start < Self.measureBudget, let row = nearestPending(to: center) {
			changed.formUnion(measure([row]))
		}
		if !changed.isEmpty { noteHeights(changed, keeping: anchor) }
		if pending.isEmpty { stopIdle() }
	}

	private func nearestPending(to row: Int) -> Int? {
		let below = pending.integerGreaterThanOrEqualTo(row)
		let above = pending.integerLessThan(row)
		switch (above, below) {
		case (let above?, let below?): return row - above <= below - row ? above : below
		case (let above?, nil): return above
		case (nil, let below): return below
		}
	}

	public override func viewDidMoveToWindow() {
		super.viewDidMoveToWindow()
		noteShownCardsSoon()
		if window == nil { stopIdle() } else { scheduleIdle() }
		watchWheel()
		stopNotingDrawing?()
		stopNotingDrawing = window == nil ? nil : WheelTrace.noteDrawing(in: self)
		paletteChanged()
	}

	// MARK: Wheel

	/// Takes the vertical scroll gestures over the transcript before what is under the pointer (a code block) can
	/// swallow them (`WheelRouting`).
	private func watchWheel() {
		if let wheelMonitor { NSEvent.removeMonitor(wheelMonitor) }
		wheelMonitor = nil
		guard window != nil else { return }
		wheelMonitor = NSEvent.addLocalMonitorForEvents(matching: .scrollWheel) { [weak self] event in
			let taken = MainActor.assumeIsolated { self?.takeWheel(event) ?? false }
			return taken ? nil : event
		}
	}

	/// A mouse wheel's scroll (XCUITest's too: no phase, no momentum) hasn't moved the view when `scrollWheel(with:)`
	/// returns: AppKit animates it over the next display frames (about 10 steps in 100–300 ms). Nothing the transcript
	/// does meanwhile cancels it (a height correction, `tile`, `reflectScrolledClipView`, a scroll to the same top, a
	/// layout); only `reloadData` cuts it short, by jumping to its end. A window that gets no display frames doesn't
	/// scroll at all (`WheelTrace`).
	private func takeWheel(_ event: NSEvent) -> Bool {
		guard let window, event.windowNumber == window.windowNumber, isUnderPointer(at: event.locationInWindow) else {
			if WheelTrace.isOn {
				WheelTrace.note(
					"wheel passed on: at \(event.locationInWindow), its window \(event.windowNumber), ours \(window?.windowNumber ?? -1), "
						+ "under the pointer \(isUnderPointer(at: event.locationInWindow))")
			}
			return false
		}
		let toTranscript = wheelRouting.toTranscript(
			phase: event.phase, momentumPhase: event.momentumPhase,
			deltaX: event.scrollingDeltaX, deltaY: event.scrollingDeltaY)
		WheelTrace.note(
			"wheel \(toTranscript ? "to the transcript" : "passed on"): at \(event.locationInWindow) (on \(hitView(at: event.locationInWindow).map { String(describing: type(of: $0)) } ?? "nothing")), phase \(event.phase.rawValue), "
				+ "momentum \(event.momentumPhase.rawValue), dx \(event.scrollingDeltaX), dy \(event.scrollingDeltaY), top \(contentView.bounds.minY)")
		guard toTranscript else { return false }
		scrollWheel(with: event)
		// The scroll view applies the scroll a moment later (the next "bounds" line): this is where it starts from, and how far
		// it can go.
		WheelTrace.note(
			"after the wheel: top \(contentView.bounds.minY), the furthest \(table.bounds.height - contentView.bounds.height) "
				+ "(document \(table.bounds.height), visible \(contentView.bounds.height)), following \(following)")
		WheelTrace.noteFramesAfterWheel(in: self)
		return true
	}

	/// Whether the window, hit-testing `point` (in its coordinates), lands in this transcript. Not when another tab is
	/// active (every tab stays in the view tree, invisible and not hit-testable), nor under a layer drawn over it (a hub,
	/// the palette): being inside its frame isn't enough.
	func isUnderPointer(at point: NSPoint) -> Bool {
		hitView(at: point)?.isDescendant(of: self) ?? false
	}

	private func hitView(at point: NSPoint) -> NSView? {
		guard let content = window?.contentView else { return nil }
		// `hitTest` takes a point in the receiver's superview's coordinates.
		return content.hitTest(content.superview?.convert(point, from: nil) ?? point)
	}

	// MARK: Width

	@objc private func frameChanged() {
		noteShownCardsSoon()
		// Something under the transcript coming or going (the chat's spinner, every turn) changes its height: a view
		// following the bottom keeps it in view.
		if following { scrollToBottom() }
		askForOlderIfNeeded(emptyPage: false)
		guard width != laidOutWidth else { return }
		laidOutWidth = width
		guard !entries.isEmpty else { return }
		// Every height is stale at a new width: estimates (the old heights) for all, measurements for the visible
		// rows now, and the rest after a live resize ends.
		let anchor = following ? nil : visiblePin
		findPending()
		adjusting = true
		withoutAnimation { table.noteHeightOfRows(withIndexesChanged: IndexSet(entries.indices)) }
		settle(anchor)
		adjusting = false
		measureVisible(keeping: anchor)
		scheduleIdle()
	}

	public override func viewDidEndLiveResize() {
		super.viewDidEndLiveResize()
		// The visible rows' diagrams, which waited for the resize to end, are drawn at the width it ended at.
		for row in visibleRows where entries[row].item != nil { _ = model(row) }
		scheduleIdle()
	}

	// MARK: Scrolling

	@objc private func boundsChanged() {
		noteShownCardsSoon()
		if notingHeights {
			boundsChangedWhileNoting = true
			return
		}
		let top = contentView.bounds.minY
		if top >= Self.olderSlack {
			// Away from the top again: a request that brought nothing (an error) may go again on the way back.
			olderRequested = false
		}
		// Only the reader's own scrolls count: not the view's adjustments, nor a resize or layout of the clip view. A view
		// that grew pulls its top back to the last one it can show, which the reader can't scroll past.
		if Self.isPulledBack(top: top, from: lastTop, end: max(0, table.bounds.height - contentView.bounds.height)) { lastTop = top }
		let byReader = !adjusting && top != lastTop
		if byReader {
			lastTop = top
			following = distanceFromBottom < Self.followSlack
		}
		WheelTrace.note(
			"bounds: top \(top), \(byReader ? "the reader's" : "the view's own (adjusting \(adjusting))"), "
				+ "following \(following), from the bottom \(distanceFromBottom)")
		// After `following` is the reader's: the rows coming into view settle around what they now look at.
		measureVisible()
		guard byReader else { return }
		reportScrollLater()
		if top < Self.olderSlack, hasOlder, !olderRequested, table.bounds.height > contentView.bounds.height {
			olderRequested = true
			// The anchor goes first: a chat reading older history keeps it, rather than trimming to its tail.
			onScroll(visibleAnchor)
			onNeedsOlder()
		}
	}

	/// Whether a top that moved from `from` to `top` was pulled back to `end`, the last top the view can show: up, and onto
	/// it, within half a point, since AppKit's top and a computed end can differ by a fraction (a fractional row height).
	static func isPulledBack(top: CGFloat, from: CGFloat, end: CGFloat) -> Bool {
		top < from && abs(top - end) < 0.5
	}

	private func reportScrollLater() {
		scrollReport?.cancel()
		scrollReport = Task { [weak self] in
			do { try await Task.sleep(for: .milliseconds(250)) } catch { return }
			guard let self else { return }
			self.onScroll(self.following ? nil : self.visibleAnchor)
		}
	}

	/// The rows' own height: the table is never shorter than the view.
	private var contentHeight: CGFloat {
		entries.isEmpty ? 0 : table.rect(ofRow: entries.count - 1).maxY
	}

	/// Asks for older history by itself while the shown rows don't fill the view, nothing then being there to scroll, or
	/// when a page the reader asked for at the top brought no row to show: with system messages hidden, the chat's whole
	/// tail, or an older page, can show little or nothing. The history bounds it: it stops once `hasOlder` does. It saves
	/// no position: at the bottom the chat keeps the pages asked for in its tail, and at the top the reader's own scroll
	/// saved one already.
	private func askForOlderIfNeeded(emptyPage: Bool) {
		guard hasOlder, !olderRequested else { return }
		let filled = contentHeight > contentView.bounds.height
		let atTop = contentView.bounds.minY < Self.olderSlack
		guard !filled || (emptyPage && atTop) else { return }
		olderRequested = true
		onNeedsOlder()
	}

	func scrollToBottom() {
		setTop(table.bounds.height - contentView.bounds.height)
	}

	/// Scrolls as the reader would, to the very top (the test bridge's `scrollTop`).
	public func scrollToTop() {
		contentView.scroll(to: .zero)
		reflectScrolledClipView(contentView)
	}

	private func setTop(_ y: CGFloat) {
		let top = min(max(0, table.bounds.height - contentView.bounds.height), max(0, y))
		guard top != contentView.bounds.minY else { return }
		let wasAdjusting = adjusting
		adjusting = true
		contentView.scroll(to: NSPoint(x: 0, y: top))
		reflectScrolledClipView(contentView)
		lastTop = top
		adjusting = wasAdjusting
	}

	/// What the test bridge reads: every item row's sequence, kind (the web transcript's `chat-<kind>` class), text, top
	/// relative to the visible area's top, the time it shows and its stamp in Unix ms (null for none), the cards, every row's text in order, how many diagrams are drawn, failed,
	/// pending or shown as their source while streaming, and the web transcript's other fields. Nothing native runs a row's content, so there are no scripts or unsafe attributes to count.
	/// The bridge's `GET /test/agent-chat` reports it under `dom`.
	public func observation() -> [String: Any] {
		let top = contentView.bounds.minY
		var rows: [[String: Any]] = []
		var texts: [String] = []
		var cards = 0
		var diagrams = ["drawn": 0, "failed": 0, "pending": 0, "source": 0]
		for row in entries.indices {
			switch entries[row] {
			case .item(let item):
				let model = model(row)
				rows.append([
					"sequence": String(item.sequence), "kind": "chat-item chat-\(model.kind.rawValue)",
					"text": model.plainText, "offset": Int((table.rect(ofRow: row).minY - top).rounded()),
					"time": model.time?.shown ?? NSNull(),
					"createdAt": item.createdAt.map { Int(($0.timeIntervalSince1970 * 1000).rounded()) as Any } ?? NSNull(),
				])
				texts.append(model.plainText)
				for source in model.document?.diagrams ?? [] {
					switch model.diagrams?[source] {
					case .drawn: diagrams["drawn", default: 0] += 1
					case .failed: diagrams["failed", default: 0] += 1
					case .pending: diagrams["pending", default: 0] += 1
					case nil: diagrams["source", default: 0] += 1
					}
				}
			case .card(let card):
				cards += 1
				texts.append(card.plainText)
			}
		}
		let verdict = items.lazy.compactMap { item -> String? in
			if case .tool(_, _, _, let verdict?, _) = item.content { return "Judgess \(verdict.kind)" }
			return nil
		}.first
		return [
			"rows": rows, "cards": cards, "text": texts.joined(separator: "\n"), "diagrams": diagrams,
			"thinkingOpen": isFirstExpanded(.thinking), "toolOpen": isFirstExpanded(.tool),
			"verdict": verdict ?? "",
			"top": Int(top.rounded()), "topSequence": visibleAnchor.map { String($0.sequence) as Any } ?? NSNull(),
			"settled": isSettled, "measurements": measurements,
		]
	}
}

/// What one table row draws: an item's row, or a permission card.
struct TranscriptEntryView: View {
	enum Model: Equatable {
		case row(TranscriptRowModel)
		case card(PermissionCard)
	}

	let model: Model
	var theme = TranscriptTheme()
	var toggle: () -> Void = {}
	var answer: (String) -> Void = { _ in }

	var body: some View {
		Group {
			switch model {
			case .row(let row): TranscriptRow(model: row, toggle: toggle)
			case .card(let card): PermissionCardView(card: card, answer: answer)
			}
		}
		.environment(\.transcriptTheme, theme)
		.foregroundStyle(theme.text)
		.tint(theme.link)
	}
}

/// A recycled table cell hosting one SwiftUI row, or nothing while it waits to be reused.
final class TranscriptCell: NSTableCellView {
	private let host = NSHostingView<TranscriptEntryView?>(rootView: nil)

	init(identifier: NSUserInterfaceItemIdentifier) {
		super.init(frame: .zero)
		self.identifier = identifier
		host.sizingOptions = []
		// A row has no safe area to keep clear, and tracking one costs every row on every scroll.
		host.safeAreaRegions = []
		host.frame = bounds
		host.autoresizingMask = [.width, .height]
		addSubview(host)
	}

	required init?(coder: NSCoder) { fatalError("not used") }

	/// The row it shows, if any.
	var entry: TranscriptEntryView? { host.rootView }

	func show(_ view: TranscriptEntryView) {
		guard view.model != host.rootView?.model || view.theme != host.rootView?.theme else { return }
		host.rootView = view
	}

	/// Shows nothing, so that a cell waiting for reuse exposes no stale row to accessibility.
	func clear() {
		host.rootView = nil
	}
}

/// The native transcript in SwiftUI: one `TranscriptScrollView` per chat panel.
public struct TranscriptView: NSViewRepresentable {
	let items: [TranscriptItem]
	var questions: [PermissionQuestion] = []
	var generation: UInt64 = 0
	let hasOlder: Bool
	let anchor: ChatScrollAnchor?
	/// Whether the chat shows its system messages.
	var showsSystem = false
	var onScroll: (ChatScrollAnchor?) -> Void
	var onNeedsOlder: () -> Void
	var onAnswer: (String, String, UInt64) -> Void = { _, _, _ in }
	var onView: (TranscriptScrollView) -> Void
	/// Whether the transcript is what the user sees (its tab is showing, and no page covers it): a permission card's
	/// buttons ignore clicks for a moment after they are really on screen.
	let isOnScreen: Bool

	public init(
		items: [TranscriptItem], questions: [PermissionQuestion] = [], generation: UInt64 = 0,
		hasOlder: Bool, anchor: ChatScrollAnchor?, showsSystem: Bool, onScroll: @escaping (ChatScrollAnchor?) -> Void,
		onNeedsOlder: @escaping () -> Void,
		onAnswer: @escaping (String, String, UInt64) -> Void = { _, _, _ in }, onView: @escaping (TranscriptScrollView) -> Void,
		isOnScreen: Bool
	) {
		self.isOnScreen = isOnScreen
		self.items = items
		self.questions = questions
		self.generation = generation
		self.hasOlder = hasOlder
		self.anchor = anchor
		self.showsSystem = showsSystem
		self.onScroll = onScroll
		self.onNeedsOlder = onNeedsOlder
		self.onAnswer = onAnswer
		self.onView = onView
	}

	public func makeNSView(context: Context) -> TranscriptScrollView {
		TranscriptScrollView(anchor: anchor)
	}

	public func updateNSView(_ view: TranscriptScrollView, context: Context) {
		view.onScroll = onScroll
		view.onNeedsOlder = onNeedsOlder
		view.onAnswer = onAnswer
		view.hasOlder = hasOlder
		view.showsSystem = showsSystem
		view.isOnScreen = isOnScreen
		view.apply(items, questions: questions, generation: generation)
		onView(view)
	}
}

/// The transcript's table, which shows accessibility only the rows near the view: `NSTableView` exposes every row it
/// has, and every read of the transcript's accessibility (each XCUITest query, an assistive app walking the window)
/// builds them all, which took 0.6 to 1 s for a 200-row tail and held the main thread meanwhile.
///
/// Only the children are narrowed: `rows` and the visible rows stay as AppKit reports them, so that VoiceOver's table
/// navigation, which may read `rows`, still reaches every row.
final class TranscriptTable: NSTableView {
	/// How far past the visible rows accessibility sees, in visible heights each way: a screen's worth for VoiceOver to
	/// move into before the next scroll exposes more.
	static let exposedMargin: CGFloat = 1

	/// The rows accessibility sees: those within `exposedMargin` of the visible ones.
	var exposedRows: Range<Int> {
		let near = rows(in: visibleRect.insetBy(dx: 0, dy: -visibleRect.height * Self.exposedMargin))
		return near.location..<(near.location + near.length)
	}

	/// AppKit's children without the far rows. A row element is new on every call, but equal (`isEqual`) to the same
	/// row's element in `rows`, so the far ones are found by equality. Should AppKit's elements stop being equal, nothing
	/// matches and every child stays: the transcript is only slower again, never empty (`TranscriptTableTests` fails then).
	override func accessibilityChildren() -> [Any]? {
		guard let children = super.accessibilityChildren() else { return nil }
		let exposed = exposedRows
		let far = Set(allRowElements.enumerated().compactMap { exposed.contains($0.offset) ? nil : $0.element as? NSObject })
		guard !far.isEmpty else { return children }
		return children.filter { !far.contains(($0 as AnyObject) as? NSObject ?? NSNull()) }
	}

	/// `rows`, read untyped: Swift's `accessibilityRows()` casts to `[NSAccessibilityRow]`, and AppKit's own row elements
	/// don't conform, so the cast traps.
	private var allRowElements: [Any] {
		(perform(#selector(NSTableView.accessibilityRows))?.takeUnretainedValue() as? [Any]) ?? []
	}
}
