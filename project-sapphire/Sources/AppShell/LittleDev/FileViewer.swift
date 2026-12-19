import CoreBindings
import Store
import SwiftUI
import WebKit

/// A file shown in a Little Dev window: its text, highlighted by its extension's language, read again whenever it
/// changes on disk.
@MainActor
@Observable
final class FileViewerModel {
	/// The largest text highlighted: a larger one shows as plain text, so that a window is never blank for long. In
	/// JavaScriptCore, highlight.js took 76 ms for 512 KB of Rust and 183 ms for 512 KB of JSON on one line (the worst
	/// case), and 611 ms for 1.6 MB of that JSON.
	static let mostHighlighted = 512 * 1024

	enum Shown: Equatable {
		case loading
		case text(String)
		/// Why there's no text to show.
		case message(String)
	}

	let path: String
	private(set) var shown: Shown = .loading
	/// It was deleted or moved away; the last text stays shown.
	private(set) var gone = false
	/// Bumped on every read, so the web view shows the text again.
	private(set) var revision = 0
	@ObservationIgnored private let store: Store
	@ObservationIgnored private var changes: ViewedFileSubscription?
	@ObservationIgnored private var watching: Task<Void, Never>?

	init(store: Store, path: String) {
		self.store = store
		self.path = path
	}

	var name: String { (path as NSString).lastPathComponent }
	var language: String { Self.language(of: path) }

	var highlighted: Bool {
		guard case .text(let text) = shown else { return false }
		return text.utf8.count <= Self.mostHighlighted
	}

	func start() {
		guard changes == nil else { return }
		changes = store.watchViewedFile(path: path)
		Task { await read() }
		guard let changes else { return }
		watching = Task { [weak self] in
			while true {
				guard let batch = try? await changes.nextBatch(max: 100), !batch.isEmpty else { return }
				guard let self else { return }
				// A batch's last change is what the file is now.
				if batch.last == .gone {
					gone = true
				} else {
					gone = false
					await read()
				}
			}
		}
	}

	func renderFailed(_ error: any Error) {
		store.showError("Little Dev couldn't show \(name): \(error.localizedDescription)")
	}

	func stop() {
		try? changes?.close()
		watching?.cancel()
		changes = nil
	}

	private func read() async {
		guard let file = await store.readViewedFile(path: path) else { return }
		switch file {
		case .text(let text): shown = .text(text)
		case .tooLarge(let size):
			shown = .message("Too large to show (\(ByteCountFormatter.string(fromByteCount: Int64(size), countStyle: .file)); the most is 10 MB).")
		case .notText: shown = .message("This file isn't text (UTF-8), so it can't be shown.")
		case .gone: gone = true
		case .unreadable(let reason): shown = .message("Can't read it: \(reason)")
		}
		revision += 1
	}

	/// highlight.js's language for a file, by its extension (or name); empty for none, which shows it as plain text.
	static func language(of path: String) -> String {
		let name = (path as NSString).lastPathComponent.lowercased()
		switch name {
		case "makefile", "gnumakefile": return "makefile"
		case "dockerfile": return "dockerfile"
		default: break
		}
		switch (name as NSString).pathExtension {
		case "md", "markdown": return "markdown"
		case "py", "pyi": return "python"
		case "js", "mjs", "cjs", "jsx": return "javascript"
		case "ts", "mts", "cts", "tsx": return "typescript"
		case "css": return "css"
		case "scss": return "scss"
		case "html", "htm", "xml", "svg", "plist": return "xml"
		case "rs": return "rust"
		case "sql": return "sql"
		case "csv": return "csv"
		case "json", "jsonl": return "json"
		case "swift": return "swift"
		case "sh", "bash", "zsh": return "bash"
		case "yml", "yaml": return "yaml"
		case "toml", "ini", "cfg": return "ini"
		case "go": return "go"
		case "java": return "java"
		case "kt", "kts": return "kotlin"
		case "rb": return "ruby"
		case "c", "h": return "c"
		case "cpp", "cc", "cxx", "hpp", "hh": return "cpp"
		case "m", "mm": return "objectivec"
		case "lua": return "lua"
		case "diff", "patch": return "diff"
		default: return ""
		}
	}
}

struct FileViewerView: View {
	let model: FileViewerModel

	var body: some View {
		VStack(spacing: 0) {
			if model.gone {
				note("The file was deleted or moved: this is its last text.", color: .orange)
			} else if case .text = model.shown, !model.highlighted {
				note("Too large to highlight: shown as plain text.", color: .secondary)
			}
			switch model.shown {
			case .loading:
				Color.clear
			case .message(let message):
				Text(message).foregroundStyle(.secondary).frame(maxWidth: .infinity, maxHeight: .infinity)
					.accessibilityIdentifier("little-dev-message")
			case .text(let text):
				WebContentView(
					content: { text }, onError: { model.renderFailed($0) }, onView: { _ in }, revision: "\(model.revision)",
					code: .init(language: model.language, highlight: model.highlighted)
				)
				.accessibilityIdentifier("little-dev-content")
			}
		}
		.frame(minWidth: 360, minHeight: 240)
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier("little-dev")
	}

	private func note(_ text: String, color: Color) -> some View {
		Text(text).font(.callout).foregroundStyle(color)
			.frame(maxWidth: .infinity, alignment: .leading)
			.padding(.horizontal, 12).padding(.vertical, 6)
			.background(.bar)
			.accessibilityIdentifier("little-dev-note")
	}
}
