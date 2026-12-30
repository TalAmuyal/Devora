import AppKit
import Testing

@testable import TranscriptKit

/// What the transcript shows accessibility (`TranscriptTable`), and that its rows show their own items whatever is
/// exposed.
@MainActor
struct TranscriptTableTests {
	/// A prompt and a reply long enough to wrap, for each of `turns`.
	private func items(_ turns: Range<UInt64>) -> [TranscriptItem] {
		turns.flatMap { turn -> [TranscriptItem] in
			[
				TranscriptItem(
					sequence: turn * 2 + 1, cliSession: "s", parentToolUseId: nil, state: .complete,
					content: .user(text: "Question \(turn)", error: nil, delivery: nil), createdAt: nil),
				TranscriptItem(
					sequence: turn * 2 + 2, cliSession: "s", parentToolUseId: nil, state: .complete,
					content: .assistant(text: String(repeating: "A reply that wraps. ", count: 20), model: nil), createdAt: nil),
			]
		}
	}

	/// 120 rows: 60 turns.
	private func shown() async -> (NSWindow, TranscriptScrollView) {
		let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 600, height: 400), styleMask: [.titled], backing: .buffered, defer: false)
		window.isReleasedWhenClosed = false
		let view = TranscriptScrollView(anchor: nil)
		view.hasVerticalScroller = false
		view.frame = window.contentView!.bounds
		window.contentView!.addSubview(view)
		window.layoutIfNeeded()
		view.apply(items(0..<60))
		await settle(view)
		return (window, view)
	}

	private func settle(_ view: TranscriptScrollView) async {
		var steps = 0
		while !view.isSettled && steps < 2000 {
			view.measureIdle()
			steps += 1
			await Task.yield()
		}
	}

	/// The children that are rows, by their place in `rows`.
	private func exposedRowIndices(_ table: TranscriptTable) -> [Int] {
		let rows = (table.perform(#selector(NSTableView.accessibilityRows))?.takeUnretainedValue() as? [Any]) ?? []
		let children = table.accessibilityChildren() ?? []
		return rows.indices.filter { index in children.contains { ($0 as AnyObject).isEqual(rows[index]) } }
	}

	/// This fails, rather than the transcript, should an OS stop making AppKit's row elements equal: every child then
	/// stays, and the transcript is as slow as before.
	@Test func onlyTheRowsNearTheViewAreChildrenWhileRowsListsThemAll() async throws {
		let (window, view) = await shown()
		defer { window.close() }
		let table = view.table
		let exposed = table.exposedRows
		#expect(exposed.count < table.numberOfRows / 2, "a screen each way of 120 rows: \(exposed)")
		#expect(exposed.upperBound == table.numberOfRows, "at the bottom")
		#expect(exposedRowIndices(table) == Array(exposed))
		let rows = (table.perform(#selector(NSTableView.accessibilityRows))?.takeUnretainedValue() as? [Any]) ?? []
		#expect(rows.count == table.numberOfRows, "rows still lists every row, for VoiceOver's table navigation")
	}

	/// Scrolled to the top, the oldest rows are the exposed ones, and accessibility is told once per change of the range,
	/// not per scroll tick.
	@Test func theExposedRowsFollowAScroll() async throws {
		let (window, view) = await shown()
		defer { window.close() }
		let table = view.table
		view.noteExposure()
		let told = view.exposureAnnouncements
		view.noteExposure()
		#expect(view.exposureAnnouncements == told, "the same range isn't announced again")

		view.contentView.scroll(to: .zero)
		view.reflectScrolledClipView(view.contentView)
		await settle(view)
		#expect(table.exposedRows.lowerBound == 0)
		#expect(exposedRowIndices(table).first == 0, "the oldest row is a child once in view")
		view.noteExposure()
		#expect(view.exposureAnnouncements == told + 1)
	}

	/// Rows that arrive while the view stays at the bottom move the exposed range's end, and accessibility hears of it
	/// from the arrival itself.
	@Test func rowsThatArriveAtTheBottomAreAnnounced() async throws {
		let (window, view) = await shown()
		defer { window.close() }
		view.noteExposure()
		let told = view.exposureAnnouncements
		view.apply(items(0..<65))
		await settle(view)
		var looks = 0
		// At least one notice: the follow to the bottom may move the range's start in a later task, a second honest one.
		while (view.exposureAnnouncements == told || view.table.exposedRows.upperBound != 130) && looks < 100 {
			looks += 1
			await Task.yield()
		}
		#expect(view.exposureAnnouncements > told)
		#expect(view.table.exposedRows.upperBound == 130, "the new rows are exposed: \(view.table.exposedRows)")
	}

	/// What the UI test's whole-transcript checks saw before only the near rows were exposed: after a scroll through the
	/// chat reuses cells, every row AppKit holds shows its own item, and no item shows twice.
	@Test func afterAScrollEveryRowShowsItsOwnItemOnce() async throws {
		let (window, view) = await shown()
		defer { window.close() }
		for top in stride(from: view.contentView.bounds.minY, through: 0, by: -300) {
			view.contentView.scroll(to: NSPoint(x: 0, y: top))
			view.reflectScrolledClipView(view.contentView)
			window.layoutIfNeeded()
		}
		await settle(view)
		var shown: [UInt64] = []
		var misplaced: [String] = []
		view.table.enumerateAvailableRowViews { rowView, row in
			guard case .row(let model)? = (rowView.view(atColumn: 0) as? TranscriptCell)?.entry?.model else { return }
			shown.append(model.item.sequence)
			if model.item.sequence != view.items[row].sequence { misplaced.append("row \(row) shows #\(model.item.sequence)") }
		}
		#expect(!shown.isEmpty)
		#expect(misplaced.isEmpty, "\(misplaced)")
		#expect(Set(shown).count == shown.count, "no item twice: \(shown.sorted())")
	}
}
