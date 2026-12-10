import CoreBindings
import Observation
import Store
import SwiftUI

/// One scope's prompt sections in its Settings detail (a profile's, or the global ones in User Defaults): a table of the
/// entries, whose Add and Edit open the Prompt Sections page there.
@MainActor
@Observable
final class PromptSectionsCardModel {
	let profilePath: String?
	private(set) var sections: [PromptSection]?
	var selectedName: String?
	let budget: UInt64

	@ObservationIgnored let store: Store
	/// Opens the page on this scope: on the entry named, or adding one.
	@ObservationIgnored var open: (_ select: String?, _ adding: PromptSectionsModel.Adding?) -> Void = { _, _ in }

	init(store: Store, profilePath: String?) {
		self.store = store
		self.profilePath = profilePath
		budget = store.promptSectionLimits()?.budget ?? 8 * 1024
	}

	func reload() async {
		if let sections = await store.promptSections(profilePath: profilePath) { self.sections = sections }
	}
}

struct PromptSectionsCard: View {
	@Bindable var model: PromptSectionsCardModel

	var body: some View {
		SettingsCard(title: "Prompt Sections") {
			Text(model.profilePath == nil
				? "Sections every profile's agents can use in their instructions: an intro, or a section after Devora's part. Write one, or link a file you keep."
				: "Sections this profile's agents can use in their instructions: an intro, or a section after Devora's part. Write one, or link a file you keep. The global ones are in User Defaults.")
				.font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
			if let sections = model.sections {
				table(sections)
				HStack(spacing: 8) {
					Menu {
						Button("Write a Section…") { model.open(nil, .write) }
						Button("Link a File…") { model.open(nil, .link) }
					} label: { Label("Add", systemImage: "plus") }
						.fixedSize()
						.accessibilityIdentifier("prompt-sections-card-add")
					Button("Edit…") { model.open(model.selectedName, nil) }
						.disabled(model.selectedName == nil)
						.accessibilityIdentifier("prompt-sections-card-edit")
					Button("Open Page") { model.open(nil, nil) }
						.accessibilityIdentifier("prompt-sections-card-open")
				}
			} else {
				Text("Loading…").foregroundStyle(.secondary)
			}
		}
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier("prompt-sections-card")
		.task { await model.reload() }
	}

	private func table(_ sections: [PromptSection]) -> some View {
		VStack(spacing: 0) {
			row(nil)
			Divider()
			if sections.isEmpty {
				Text("No prompt sections").foregroundStyle(.secondary).padding(.vertical, 10)
			}
			ForEach(sections, id: \.name) { section in
				VStack(alignment: .leading, spacing: 2) {
					row(section)
					if let problem = section.problem {
						Text(section.usedBy.isEmpty ? problem : "\(problem) Its agents keep its last text.")
							.font(.caption).foregroundStyle(.red)
							.padding(.horizontal, 10).padding(.bottom, 6)
					}
				}
				.background(model.selectedName == section.name ? Color.accentColor.opacity(0.22) : .clear)
				.contentShape(.rect)
				.onTapGesture(count: 2) { model.open(section.name, nil) }
				.onTapGesture { model.selectedName = section.name }
				.accessibilityElement(children: .combine)
				.accessibilityAddTraits(model.selectedName == section.name ? [.isButton, .isSelected] : .isButton)
				.accessibilityIdentifier("prompt-sections-card-row-\(section.name)")
				.accessibilityAction(named: "Edit") { model.open(section.name, nil) }
			}
		}
		.background(.background, in: .rect(cornerRadius: 6))
		.overlay(RoundedRectangle(cornerRadius: 6).stroke(.separator))
	}

	private func row(_ section: PromptSection?) -> some View {
		let header = section == nil
		return HStack(spacing: 12) {
			Text(section?.name ?? "Name").frame(width: 170, alignment: .leading)
			Text(section.map { $0.linkedFile ?? "Stored in Devora" } ?? "Content")
				.lineLimit(1).truncationMode(.middle)
				.font(header ? .caption : .callout.monospaced())
				.foregroundStyle(section?.linkedFile == nil && !header ? .secondary : .primary)
				.frame(maxWidth: .infinity, alignment: .leading)
			Group {
				if let section { SectionSizeLabel(size: section.size, budget: model.budget) } else { Text("Size") }
			}
			.frame(width: 80, alignment: .trailing)
			Text(section.map { $0.usedBy.count == 1 ? "1 agent" : "\($0.usedBy.count) agents" } ?? "Used by")
				.frame(width: 70, alignment: .trailing)
				.foregroundStyle(.secondary)
		}
		.font(header ? .caption.weight(.semibold) : .body)
		.foregroundStyle(header ? .secondary : .primary)
		.padding(.horizontal, 10).padding(.vertical, 6)
	}
}
