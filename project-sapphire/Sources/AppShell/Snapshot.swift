import AppKit
import ScreenCaptureKit
import Store

@MainActor
enum Snapshot {
	/// ScreenCaptureKit needs no Screen Recording permission for the process's own windows.
	static func captureWindow(to path: String, store: Store) async {
		do {
			let content = try await SCShareableContent.currentProcess
			guard let window = content.windows.first(where: { $0.title?.hasPrefix("Devora Sapphire") == true && $0.windowLayer == 0 })
			else {
				store.logWarning("snapshot: no window found")
				return
			}
			let config = SCStreamConfiguration()
			config.width = Int(window.frame.width * 2)
			config.height = Int(window.frame.height * 2)
			let image = try await SCScreenshotManager.captureImage(
				contentFilter: SCContentFilter(desktopIndependentWindow: window), configuration: config)
			try NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])?.write(to: URL(filePath: path))
		} catch {
			store.logWarning("snapshot failed: \(error)")
		}
	}
}
