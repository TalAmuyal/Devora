import Store
import SwiftUI
import TranscriptKit

/// An agent's rendered instructions as it gets them, its Markdown highlighted (`MarkdownSourceHighlight`), in a
/// scrolling pane; or why they didn't render, or a spinner while they do. The New Agent dialog, the Agent settings card
/// and the Instructions sheet show it.
struct InstructionsPreview: View {
	let preview: AgentPreview?
	/// The height of the text's scrolling area, inside the pane's padding; nil to fill what the pane is given.
	var textHeight: CGFloat?
	var textIdentifier: String?
	var errorIdentifier: String?

	var body: some View {
		ScrollView {
			switch preview {
			case .text(let text):
				HighlightedText(source: text).identified(textIdentifier)
			case .failure(let error):
				Text(error).font(.callout).foregroundStyle(.red).textSelection(.enabled)
					.frame(maxWidth: .infinity, alignment: .leading)
					.identified(errorIdentifier)
			case nil:
				ProgressView().controlSize(.small)
			}
		}
		.frame(height: textHeight)
		.padding(8)
		.background(.background.secondary, in: .rect(cornerRadius: 6))
	}
}

/// `source` highlighted once each time it changes, not at each redraw: instructions run to thousands of characters, and
/// the panes redraw often.
private struct HighlightedText: View {
	let source: String
	@State private var cache = HighlightCache()

	var body: some View {
		Text(cache.highlighted(source)).font(.callout.monospaced()).textSelection(.enabled)
			.frame(maxWidth: .infinity, alignment: .leading)
	}
}

/// The last source highlighted and its highlight, so that a redraw with the same text reuses it, and the first draw
/// already has it.
private final class HighlightCache {
	private var source: String?
	private var highlight = AttributedString()

	func highlighted(_ source: String) -> AttributedString {
		if source != self.source {
			self.source = source
			highlight = MarkdownSourceHighlight.highlighted(source)
		}
		return highlight
	}
}

private extension View {
	@ViewBuilder func identified(_ identifier: String?) -> some View {
		if let identifier { accessibilityIdentifier(identifier) } else { self }
	}
}
