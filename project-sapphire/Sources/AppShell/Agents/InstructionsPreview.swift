import Store
import SwiftUI
import TranscriptKit

/// An agent's rendered instructions as it gets them, its Markdown highlighted (`MarkdownSourceHighlight`), in a
/// scrolling pane; or why they didn't render, or a spinner while they do. The New Agent dialog, the Agent settings card
/// and the Instructions sheet show it.
struct InstructionsPreview: View {
	let preview: AgentPreview?
	var textIdentifier: String?
	var errorIdentifier: String?

	var body: some View {
		ScrollView {
			switch preview {
			case .text(let text):
				HighlightedText(source: text).accessibilityIdentifier(textIdentifier ?? "")
			case .failure(let error):
				Text(error).font(.callout).foregroundStyle(.red).textSelection(.enabled)
					.frame(maxWidth: .infinity, alignment: .leading)
					.accessibilityIdentifier(errorIdentifier ?? "")
			case nil:
				ProgressView().controlSize(.small)
			}
		}
		.padding(8)
		.background(.background.secondary, in: .rect(cornerRadius: 6))
	}
}

/// `source` highlighted once each time it changes, not at each redraw: instructions run to thousands of characters, and
/// the panes redraw often.
private struct HighlightedText: View {
	let source: String
	@State private var highlighted = AttributedString()

	var body: some View {
		Text(highlighted).font(.callout.monospaced()).textSelection(.enabled)
			.frame(maxWidth: .infinity, alignment: .leading)
			.onChange(of: source, initial: true) { highlighted = MarkdownSourceHighlight.highlighted(source) }
	}
}
