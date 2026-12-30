import CoreBindings
import SwiftUI

/// What the model widget shows for an agent: the model its latest reply came from (the core's `ChatModel`), grayed
/// while that's pending or the agent is paused, with an orange glyph when the reply isn't from what it's set to.
///
/// After a pick, until a reply comes from it (`ChatModel.awaiting_change`), it shows the chosen model in orange; a pick
/// Claude Code refused (`change_not_taken`) leaves the label on the model still answering and says what was refused on
/// the glyph, the pick staying stored for the next launch. Neither mark survives a relaunch.
struct AgentModelPresentation: Equatable {
	/// The model's name, else its ID as it is; "Pending" before a reply is known.
	let label: String
	/// Whether the label is a name the core gave the model, which the widget's width must always fit (an ID may be cut).
	let named: Bool
	let grayed: Bool
	let mismatch: Bool
	/// Whether the label is a model the user just picked, which no reply has come from yet: it shows in orange.
	let changed: Bool
	/// The widget's tooltip: the full ID and what the agent is set to.
	let tooltip: String
	/// The glyph's own tooltip, explaining a mismatch: what answered, what it's set to, and Claude Code's sentence.
	let glyphTooltip: String?
	/// What VoiceOver reads: the same, in words, since it can't see the glyph or its color.
	let accessibilityValue: String

	static let pending = "Pending"

	init(model: ChatModel?, paused: Bool) {
		let setTo = model.map { Self.setting($0) }
		if let model, model.awaitingChange, let name = model.label {
			label = name
			named = true
			grayed = paused
			mismatch = true
			changed = true
			let since = model.latest.map { "last reply from \($0)" }
			tooltip = ["Set to \(setTo ?? model.setTo)", since, paused ? "paused" : nil].compactMap { $0 }.joined(separator: " · ")
			glyphTooltip = "Set to \(name); no reply from it yet."
			accessibilityValue = [name, "no reply from it yet", paused ? "paused" : nil].compactMap { $0 }.joined(separator: ", ")
			return
		}
		if let model, let refused = model.changeNotTaken {
			// The agent goes on with the model it had, which the label names; the glyph says what was refused.
			label = model.latest == nil ? Self.pending : model.label ?? model.latest ?? Self.pending
			named = model.latest != nil && model.label != nil && model.label != model.latest
			grayed = paused || model.latest == nil
			mismatch = true
			changed = false
			tooltip = [
				model.latest.map { paused ? "Last reply: \($0)" : $0 } ?? "Waiting for the first reply", "set to \(setTo ?? model.setTo)",
				paused ? "paused" : nil,
			].compactMap { $0 }.joined(separator: " · ")
			glyphTooltip = "Claude Code didn't take \(model.setTo) (\(refused)). The agent will try it again at its next launch."
			accessibilityValue = [label, "Claude Code didn't take \(model.setTo)", paused ? "paused" : nil].compactMap { $0 }
				.joined(separator: ", ")
			return
		}
		guard let model, let latest = model.latest else {
			label = Self.pending
			named = false
			grayed = true
			mismatch = false
			changed = false
			tooltip = ["Waiting for the first reply", setTo.map { "set to \($0)" }].compactMap { $0 }.joined(separator: " · ")
			glyphTooltip = nil
			accessibilityValue = ["Pending", setTo.map { "set to \($0)" }].compactMap { $0 }.joined(separator: ", ")
			return
		}
		let name = model.label ?? latest
		label = name
		named = model.label != nil && model.label != latest
		grayed = paused
		mismatch = model.differs
		changed = false
		let reply = paused ? "Last reply: \(latest)" : latest
		tooltip = [reply, setTo.map { "set to \($0)" }, paused ? "paused" : nil].compactMap { $0 }.joined(separator: " · ")
		glyphTooltip = model.differs
			? (["Answered by \(name) (\(latest)), set to \(setTo ?? model.setTo)."] + [model.fallback].compactMap { $0 })
				.joined(separator: " ")
			: nil
		accessibilityValue = [
			name, model.differs ? "not the model it's set to, \(setTo ?? model.setTo)" : nil, paused ? "paused" : nil,
		].compactMap { $0 }.joined(separator: ", ")
	}

	/// What the agent is set to, with what that resolves to when it's an alias: "opus (claude-opus-5-5)".
	private static func setting(_ model: ChatModel) -> String {
		guard let resolved = model.setToResolved, resolved != model.setTo else { return model.setTo }
		return "\(model.setTo) (\(resolved))"
	}
}

/// The model widget in an agent's widget bar: a glyph and the model's label, as wide as the label, except an unnamed model's
/// ID, which can be long: it is cut at its tail to the widest of `names` (the models Claude Code offers the agent's profile)
/// and "Pending", with the full ID in the tooltip. In a bar too narrow for it, the glyph alone (`CompactWidgets`).
struct AgentModelWidget: View {
	let presentation: AgentModelPresentation
	let names: [String]
	@Environment(\.compactWidgets) private var compact

	/// The labels an unnamed model's ID is cut to the widest of: the profile's model names and "Pending"; none for a name or
	/// "Pending", which show whole, even before the names arrive or when Claude Code couldn't be asked.
	static func cutTo(names: [String], presentation: AgentModelPresentation) -> [String] {
		guard !presentation.named, presentation.label != AgentModelPresentation.pending else { return [] }
		var widths = names + [AgentModelPresentation.pending]
		var seen = Set<String>()
		widths.removeAll { !seen.insert($0).inserted }
		return widths
	}

	private var label: some View {
		Text(presentation.label).lineLimit(1).truncationMode(.tail)
			.foregroundStyle(presentation.changed ? AnyShapeStyle(.orange) : AnyShapeStyle(presentation.grayed ? .secondary : .primary))
	}

	var body: some View {
		HStack(spacing: 5) {
			Image(systemName: presentation.mismatch ? "arrow.triangle.swap" : "cpu")
				.foregroundStyle(presentation.mismatch ? AnyShapeStyle(.orange) : AnyShapeStyle(.secondary))
				.help(presentation.glyphTooltip ?? presentation.tooltip)
			if !compact.contains(.model) {
				let cutTo = Self.cutTo(names: names, presentation: presentation)
				if cutTo.isEmpty {
					label
				} else {
					ZStack(alignment: .leading) {
						ForEach(cutTo, id: \.self) { Text($0).hidden() }
					}
					.overlay(alignment: .leading) { label }
				}
			}
		}
		.font(.callout)
		.foregroundStyle(presentation.grayed ? .secondary : .primary)
		.fixedSize()
		// Its button is plain, which takes clicks only where the label draws: the gap after the glyph would ignore them.
		.contentShape(.rect)
		.help(presentation.tooltip)
		.accessibilityElement(children: .combine)
		.accessibilityLabel("Agent model")
		.accessibilityValue(presentation.accessibilityValue)
		.accessibilityIdentifier("agent-model")
	}
}
