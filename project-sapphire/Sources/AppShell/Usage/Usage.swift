import CoreBindings
import Layers
import Observation
import Store
import SwiftUI

/// One row of the Usage page: a palette command, and how often it was run.
struct UsageRow: Equatable, Identifiable {
	let key: String
	let icon: String
	let title: String
	let last3Days: UInt64
	let last7Days: UInt64
	let last21Days: UInt64
	/// "2026-12-18", or "" for a command never run.
	let lastDay: String
	/// "Today", "Dec 18" or "Never".
	let lastUsed: String
	var id: String { key }

	/// Every palette command, once (one row for every profile switch, one for Pause and Resume), with its counts,
	/// or zeros for one never run. Counts of a key that no longer names a command aren't shown.
	/// The most run over 21 days come first; ties go to the most recently run, then to the palette's order.
	static func rows(_ usage: [CommandUsage]) -> [UsageRow] {
		let counts = Dictionary(usage.map { ($0.key, $0) }, uniquingKeysWith: { first, _ in first })
		let commands = PaletteCommand.commands(profiles: [], active: nil) + [
			PaletteCommand(id: PaletteCommand.switchProfileKey, title: "Switch Profile", description: "", icon: "⇄", action: .switchProfile("")),
		]
		let rows = commands.map { command in
			let title = command.action == .toggleGlobalPause ? "Pause / Resume Devora" : command.title
			let count = counts[command.usageKey]
			return UsageRow(
				key: command.usageKey, icon: command.icon, title: title,
				last3Days: count?.last3Days ?? 0, last7Days: count?.last7Days ?? 0, last21Days: count?.last21Days ?? 0,
				lastDay: count?.lastDay ?? "", lastUsed: count?.lastUsed ?? "Never")
		}
		return rows.enumerated().sorted { a, b in
			if a.element.last21Days != b.element.last21Days { return a.element.last21Days > b.element.last21Days }
			if a.element.lastDay != b.element.lastDay { return a.element.lastDay > b.element.lastDay }
			return a.offset < b.offset
		}.map(\.element)
	}
}

/// The Usage page: how often each palette command was run, from the core's counts on this Mac.
@MainActor
@Observable
final class UsageModel {
	static let layerName = "usage"
	let store: Store
	var scroll = VimScroll()
	private(set) var rows: [UsageRow]?
	@ObservationIgnored var confirm: (Confirmation, @escaping () -> Void) -> Void = { _, _ in }
	@ObservationIgnored private var generation = 0

	init(store: Store) { self.store = store }

	func load() {
		generation += 1
		let token = generation
		Task { [weak self, store] in
			let usage = await store.commandUsage()
			guard let self, generation == token else { return }
			// A failed read, which has its banner, keeps what was shown: zeros would say no command was ever run.
			if let usage { rows = UsageRow.rows(usage) }
		}
	}

	static let resetConfirmation = Confirmation(
		title: "Reset usage?", intro: "Every command's count goes back to 0, and when each was last used is forgotten.",
		confirmLabel: "Reset")

	/// Asks first, since the counts can't be brought back; its key is `x`, Vim's delete, as `r` re-runs or refreshes on the other pages.
	func reset() {
		confirm(Self.resetConfirmation) { [weak self] in
			guard let self else { return }
			Task {
				_ = await self.store.resetCommandUsage()
				self.load()
			}
		}
	}

	func handleKey(_ key: Layers.KeyPress) -> Bool {
		if key.characters == "x", key.modifiers.isEmpty {
			reset()
			return true
		}
		return scroll.handle(key) || key.isUnusedOnAPage
	}
}

struct UsageView: View {
	@Bindable var model: UsageModel

	var body: some View {
		VStack(spacing: 0) {
			HStack {
				Text("Usage").font(.title2.weight(.semibold))
				Spacer()
				Button("Reset…") { model.reset() }.accessibilityIdentifier("usage-reset")
			}.padding()
			Divider()
			ScrollView {
				VStack(alignment: .leading, spacing: 12) {
					Text("How often you ran each Command Palette command. Commands run by a shortcut or a button aren't counted. The counts stay on this Mac and are never sent anywhere.")
						.foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
					if let rows = model.rows { table(rows) }
				}.padding().frame(maxWidth: .infinity, alignment: .leading)
			}
			.scrollPosition($model.scroll.position)
			.onScrollGeometryChange(for: VimScroll.Geometry.self) { geometry in
				VimScroll.Geometry(offset: geometry.contentOffset.y + geometry.contentInsets.top,
								   contentHeight: geometry.contentSize.height, viewportHeight: geometry.containerSize.height)
			} action: { _, geometry in model.scroll.geometry = geometry }
			Divider()
			KeyHintBar(hints: [("j/k · Ctrl+D/U · gg/G", "scroll"), ("x", "reset"), ("q/Esc", "close")])
		}
		.background(.windowBackground)
		.accessibilityIdentifier(UsageModel.layerName)
	}

	private func table(_ rows: [UsageRow]) -> some View {
		VStack(spacing: 0) {
			HStack {
				Text("Command").frame(maxWidth: .infinity, alignment: .leading)
				Text("3 days").frame(width: 64, alignment: .trailing)
				Text("7 days").frame(width: 64, alignment: .trailing)
				Text("21 days").frame(width: 72, alignment: .trailing)
				Text("Last used").frame(width: 110, alignment: .trailing)
			}
			.font(.caption.weight(.semibold)).foregroundStyle(.secondary)
			.padding(.horizontal, 10).padding(.vertical, 6)
			Divider()
			ForEach(Array(rows.enumerated()), id: \.element.id) { index, row in
				HStack {
					Text(row.icon).frame(width: 20)
					Text(row.title).frame(maxWidth: .infinity, alignment: .leading)
					count(row.last3Days).frame(width: 64, alignment: .trailing)
					count(row.last7Days).frame(width: 64, alignment: .trailing)
					count(row.last21Days).frame(width: 72, alignment: .trailing)
					Text(row.lastUsed).foregroundStyle(row.lastDay.isEmpty ? .tertiary : .secondary)
						.frame(width: 110, alignment: .trailing)
				}
				.padding(.horizontal, 10).padding(.vertical, 5)
				.background(index.isMultiple(of: 2) ? Color.primary.opacity(0.035) : .clear)
				.accessibilityElement(children: .combine)
				.accessibilityIdentifier("usage-row-\(row.key)")
			}
		}
		.background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 8))
	}

	private func count(_ value: UInt64) -> some View {
		Text("\(value)").monospacedDigit().foregroundStyle(value == 0 ? .tertiary : .primary)
	}
}
