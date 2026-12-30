import CoreBindings
import Layers
import Store
import SwiftUI

/// Quick Open: a file search over the focused tab's workspace or agent space (fuzzy), or, for a query starting with
/// `/` or `~`, a path, a directory at a time. Picking a file opens it in a Little Dev window.
@MainActor
@Observable
final class QuickOpenModel {
	static let layerName = "quick-open"

	/// The space a fuzzy query searches; nil when the focused tab has none, and then only a path query finds anything.
	let space: QuickOpenSpace?
	var query = "" { didSet { if query != oldValue { search() } } }
	/// Whether what git ignores, and hidden entries, are listed too (⌘I).
	private(set) var showIgnored = false
	private(set) var hits: [QuickOpenHit] = []
	/// The space has more files than Quick Open lists, so some can't be found.
	private(set) var cut = false
	/// Whether the hits are for the query as it is now.
	private(set) var answered = false
	var fieldFocused = false
	private(set) var cursor = ListCursor()
	/// The number of the latest query asked; an answer to an older one is dropped.
	@ObservationIgnored private var asked = 0
	@ObservationIgnored let find: (QuickOpenSpace?, String, Bool) async -> QuickOpenAnswer?
	@ObservationIgnored var open: (String) -> Void = { _ in }
	@ObservationIgnored var close: () -> Void = {}
	@ObservationIgnored var isEditingText: () -> Bool = { true }

	init(space: QuickOpenSpace?, find: @escaping (QuickOpenSpace?, String, Bool) async -> QuickOpenAnswer?) {
		self.space = space
		self.find = find
	}

	/// What the space is called on the page: the workspace's folder, or the agent's name.
	var spaceName: String? {
		switch space {
		case .workspace(let path): (path as NSString).lastPathComponent
		case .agentSpace(_, let name): name
		case nil: nil
		}
	}

	var isPathQuery: Bool { query.hasPrefix("/") || query.hasPrefix("~") }

	/// Why the list is empty, when it is.
	var emptyNote: String? {
		guard hits.isEmpty else { return nil }
		if space == nil && !isPathQuery { return "No workspace in focus: type a path starting with / or ~" }
		guard answered else { return nil }
		return isPathQuery ? "No such file or folder" : "No file matches"
	}

	var selected: QuickOpenHit? { cursor.position(in: hits.count).map { hits[$0] } }

	/// What ⌘I does now, for the legend: in a space, it shows what git ignores (and hidden files); for a path, a
	/// folder's hidden entries (no git there); nil when nothing is searched (no space, and no path typed yet).
	var ignoredToggle: String? {
		if isPathQuery { return showIgnored ? "Hide hidden" : "Show hidden" }
		guard space != nil else { return nil }
		return showIgnored ? "Hide ignored" : "Show ignored"
	}

	func start() { search() }

	func toggleIgnored() {
		showIgnored.toggle()
		search()
	}

	func select(_ index: Int) { cursor.select(index) }

	/// Opens the selected file, or goes into the selected directory.
	func execute() {
		guard let selected else { return }
		if selected.directory {
			query = selected.shown
		} else {
			close()
			open(selected.path)
		}
	}

	/// Asks for the query's hits; only the answer to the latest query asked is taken.
	private func search() {
		asked += 1
		let number = asked
		answered = false
		let (space, query, ignored) = (space, query, showIgnored)
		Task { [weak self] in
			guard let self else { return }
			let found = await find(space, query, ignored)
			guard number == asked else { return }
			hits = found?.hits ?? []
			cut = found?.cut ?? false
			answered = true
			cursor.select(0)
		}
	}

	func handleKey(_ key: Layers.KeyPress) -> Bool {
		switch (key.keyCode, key.modifiers.intersection([.control, .option, .command, .shift])) {
		case (KeyCode.escape, []): close()
		case (KeyCode.returnKey, []), (KeyCode.keypadEnter, []): execute()
		case (KeyCode.downArrow, []), (KeyCode.n, [.control]): cursor.move(by: 1, in: hits.count)
		case (KeyCode.upArrow, []), (KeyCode.p, [.control]): cursor.move(by: -1, in: hits.count)
		case (KeyCode.i, [.command]): toggleIgnored()
		default:
			guard key.modifiers.isDisjoint(with: [.control, .option, .command]) else { return false }
			// SwiftUI mounts the field after the layer is pushed: early typing is kept here until the field owns the
			// focus, as the Command Palette does.
			if !isEditingText(), !key.characters.isEmpty, key.characters.rangeOfCharacter(from: .controlCharacters) == nil {
				query += key.characters
				return true
			}
			return false
		}
		return true
	}
}

struct QuickOpenView: View {
	@Bindable var model: QuickOpenModel
	@FocusState private var fieldFocused: Bool

	var body: some View {
		ZStack(alignment: .top) {
			Color.black.opacity(0.38).ignoresSafeArea().onClick { model.close() }
			VStack(spacing: 0) {
				TextField(placeholder, text: $model.query)
					.textFieldStyle(.plain).font(.title3).padding(16)
					.focused($fieldFocused).accessibilityIdentifier("quick-open-query")
				Divider()
				list
				Divider()
				legend
			}
			.frame(width: 680).background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12))
			.padding(.top, 70)
			.accessibilityElement(children: .contain)
			.accessibilityIdentifier("quick-open")
		}
		.syncedFocus($model.fieldFocused, $fieldFocused)
	}

	private var placeholder: String {
		model.spaceName.map { "Search files in \($0), or type a path…" } ?? "Type a path starting with / or ~…"
	}

	private var list: some View {
		ScrollViewReader { proxy in
			ScrollView {
				LazyVStack(spacing: 0) {
					ForEach(Array(model.hits.enumerated()), id: \.element.path) { index, hit in
						Button { model.select(index); model.execute() } label: {
							HStack(spacing: 10) {
								Image(systemName: hit.directory ? "folder" : "doc.text").foregroundStyle(.secondary).frame(width: 18)
								matched(hit).lineLimit(1).truncationMode(.head)
								Spacer()
							}
							.padding(.horizontal, 12).padding(.vertical, 7).contentShape(Rectangle())
							.background(model.selected?.path == hit.path ? Color.accentColor.opacity(0.18) : .clear)
						}
						.buttonStyle(.plain)
						.accessibilityIdentifier("quick-open-hit-\(hit.shown)")
					}
					if let note = model.emptyNote {
						Text(note).foregroundStyle(.secondary).padding(16).accessibilityIdentifier("quick-open-note")
					}
					if model.cut {
						Text("This space has more than 200,000 files: Quick Open lists only that many, so some can't be found.")
							.font(.caption).foregroundStyle(.secondary).padding(12)
							.accessibilityIdentifier("quick-open-cut")
					}
				}
			}
			.frame(maxHeight: 420)
			.onChange(of: model.selected?.path) { _, path in
				if let path { proxy.scrollTo(path, anchor: .center) }
			}
		}
	}

	/// The hit's path, with the characters the query matched in bold.
	private func matched(_ hit: QuickOpenHit) -> Text {
		let bold = Set(hit.matched.map(Int.init))
		var text = AttributedString()
		for (index, character) in hit.shown.enumerated() {
			var part = AttributedString(String(character))
			if bold.contains(index) { part.font = .body.bold() }
			text += part
		}
		return Text(text)
	}

	private var legend: some View {
		HStack(spacing: 16) {
			key("↑↓ or ⌃P ⌃N", "Move")
			key("↩", "Open")
			key("⌘I", model.ignoredToggle ?? "Show ignored").opacity(model.ignoredToggle == nil ? 0.4 : 1)
			key("Esc", "Close")
			Spacer()
		}
		.font(.caption).foregroundStyle(.secondary)
		.padding(.horizontal, 16).padding(.vertical, 8)
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier("quick-open-legend")
	}

	private func key(_ keys: String, _ action: String) -> some View {
		HStack(spacing: 4) {
			Text(keys).font(.caption.monospaced())
			Text(action)
		}
	}
}
