import AppKit
import SwiftUI

/// How a link in what an agent wrote opens, wherever it's drawn (the transcript's rows, the inbox's `MarkdownText` and
/// `LinkedText`): only if `TranscriptRow.opensLink` allows it, by the system.
struct LinkOpening {
	/// Opens a link the rule allowed.
	var open: @MainActor (URL) -> Void

	/// The app's: the system opens the link. A test run (`DEVORA_TEST_MODE`) that names a file (`DEVORA_TEST_OPENED_LINKS`)
	/// has each link appended to it, a line each, in place of opening it, so a test sees what a click opened and no test
	/// opens a browser on whoever's Mac it runs on.
	static func app(environment: [String: String]) -> LinkOpening {
		guard let named = recordingFile(environment: environment) else { return LinkOpening { NSWorkspace.shared.open($0) } }
		return recording(to: named)
	}

	/// The file a test run names for the links it opens, if this is a test run that names one.
	static func recordingFile(environment: [String: String]) -> String? {
		environment["DEVORA_TEST_MODE"] == "1" ? environment["DEVORA_TEST_OPENED_LINKS"].flatMap { $0.isEmpty ? nil : $0 } : nil
	}

	/// Appends each link to the file at `named`, a line each.
	static func recording(to named: String) -> LinkOpening {
		LinkOpening { url in
			let path = URL(fileURLWithPath: named)
			if !FileManager.default.fileExists(atPath: named) { FileManager.default.createFile(atPath: named, contents: nil) }
			guard let file = try? FileHandle(forWritingTo: path) else { return }
			defer { try? file.close() }
			_ = try? file.seekToEnd()
			try? file.write(contentsOf: Data((url.absoluteString + "\n").utf8))
		}
	}

	/// Opens `url` if the rule allows it; whether it did.
	@MainActor
	@discardableResult
	func openIfAllowed(_ url: URL) -> Bool {
		guard TranscriptRow.opensLink(url) else { return false }
		open(url)
		return true
	}

	/// The views' `openURL`: a link the rule doesn't allow is dropped.
	var action: OpenURLAction {
		OpenURLAction { url in
			MainActor.assumeIsolated { openIfAllowed(url) } ? .handled : .discarded
		}
	}
}

extension EnvironmentValues {
	@Entry var linkOpening: LinkOpening = LinkOpening.app(environment: ProcessInfo.processInfo.environment)
}
