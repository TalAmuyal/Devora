import AppKit

/// The system's open panel, as a sheet of the window in use.
@MainActor
enum FilePicker {
	static func folder() async -> String? {
		await choose(prompt: "Choose") {
			$0.canChooseDirectories = true
			$0.canChooseFiles = false
			$0.canCreateDirectories = true
		}
	}

	static func file(prompt: String) async -> String? {
		await choose(prompt: prompt) {
			$0.canChooseDirectories = false
			$0.canChooseFiles = true
		}
	}

	private static func choose(prompt: String, configure: (NSOpenPanel) -> Void) async -> String? {
		let panel = NSOpenPanel()
		panel.allowsMultipleSelection = false
		panel.prompt = prompt
		configure(panel)
		let response = if let window = NSApp.keyWindow {
			await panel.beginSheetModal(for: window)
		} else {
			panel.runModal()
		}
		return response == .OK ? panel.url?.path : nil
	}
}
