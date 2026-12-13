import CoreGraphics
import XCTest

/// What a real Shift-Shift that hasn't opened the palette yet calls for.
/// XCUITest sometimes loses a Shift release, relaunch or not: the system still has Shift down, or the app's trace never shows
/// the release (it came too late or not at all), so the app never saw the gesture end.
/// Only those measured cases are XCUITest's, and get the one retry; a gesture whose releases all reached the app and didn't
/// open the palette is the app's failure.
enum ShiftShiftCheck: Equatable {
	case opened, retry, failed

	static func after(opened: Bool, releasesArrived: Bool, systemShiftDown: Bool, retried: Bool) -> Self {
		if opened { return .opened }
		return (systemShiftDown || !releasesArrived) && !retried ? .retry : .failed
	}

	/// How many Shift releases (left or right) the app's input trace (`InputTrace`) records in `lines`.
	static func releases(in lines: some Sequence<Substring>) -> Int {
		lines.filter { $0.contains(#/^\S+ flags (56|60) 0 at /#) }.count
	}
}

extension XCTestCase {
	/// Taps Shift twice with real modifier events, waits until the app's input trace shows both releases, types `text`, and
	/// fails with `failure` unless `field` appears. The wait is what makes it real input: XCUITest returns before the app has
	/// the release, and text typed before a late release resets the gesture.
	/// When a release never reached the app, or the system still has Shift down, the gesture is sent once more (without the
	/// text, which would go elsewhere), which posts a missing release first; the retry is printed and attached ("Shift retry: …"),
	/// so a runner that needs it often shows.
	/// On failure, it attaches what the app made of the taps (`DEVORA_INPUT_TRACE`): whether they arrived, for which window, and how the double tap read them, with whether the system still has Shift down.
	@MainActor
	func shiftShift(in app: XCUIApplication, typing text: String, opens field: XCUIElement, inputTrace: URL, failure: String, file: StaticString = #filePath, line: UInt = #line) {
		func traceLines() -> [Substring] {
			((try? String(contentsOf: inputTrace, encoding: .utf8)) ?? "").split(separator: "\n")
		}
		var retried = false
		while true {
			let mark = traceLines().count
			XCUIElement.perform(withKeyModifiers: .shift) {}
			XCUIElement.perform(withKeyModifiers: .shift) {}
			let releasesArrived = poll(timeout: 5) { ShiftShiftCheck.releases(in: traceLines().dropFirst(mark)) >= 2 }
			var opened = false
			if releasesArrived {
				if !text.isEmpty { app.typeText(text) }
				opened = field.waitToExist(timeout: 5)
			}
			let shiftDown = CGEventSource.flagsState(.combinedSessionState).contains(.maskShift)
			let appTrace = (try? String(contentsOf: inputTrace, encoding: .utf8)) ?? "(no input trace)"
			switch ShiftShiftCheck.after(opened: opened, releasesArrived: releasesArrived, systemShiftDown: shiftDown, retried: retried) {
			case .opened:
				return
			case .retry:
				let why = shiftDown
					? "the system still had Shift down, so XCUITest never posted a release"
					: "the app saw \(ShiftShiftCheck.releases(in: traceLines().dropFirst(mark))) of the gesture's 2 Shift releases within 5 s"
				let note = "Shift retry: \(failure): \(why)"
				print(note)
				let attachment = XCTAttachment(string: "\(note)\n\(appTrace)")
				attachment.name = note
				attachment.lifetime = .keepAlways
				add(attachment)
				retried = true
			case .failed:
				let trace = XCTAttachment(string: "\(appTrace)system now: Shift down \(shiftDown)\n")
				trace.name = "The app's shortcut decisions"
				trace.lifetime = .keepAlways
				add(trace)
				XCTFail("\(failure)\n\(app.debugDescription)", file: file, line: line)
				return
			}
		}
	}
}

/// The retry rule alone, without the app.
final class ShiftShiftCheckTests: XCTestCase {
	func testOnlyAReleaseTheAppNeverSawIsRetriedAndOnlyOnce() {
		XCTAssertEqual(ShiftShiftCheck.after(opened: true, releasesArrived: true, systemShiftDown: true, retried: false), .opened)
		XCTAssertEqual(ShiftShiftCheck.after(opened: true, releasesArrived: true, systemShiftDown: false, retried: true), .opened)
		XCTAssertEqual(ShiftShiftCheck.after(opened: false, releasesArrived: true, systemShiftDown: true, retried: false), .retry)
		XCTAssertEqual(ShiftShiftCheck.after(opened: false, releasesArrived: false, systemShiftDown: false, retried: false), .retry, "a release the app never saw")
		XCTAssertEqual(ShiftShiftCheck.after(opened: false, releasesArrived: true, systemShiftDown: false, retried: false), .failed, "every release arrived: the app's failure")
		XCTAssertEqual(ShiftShiftCheck.after(opened: false, releasesArrived: false, systemShiftDown: true, retried: true), .failed, "one retry")
	}

	/// A CI failure's trace: the second release came after the typed key (key 12), so the gesture shows one release.
	func testTheReleasesAreCountedFromTheAppsTrace() {
		let lateRelease = """
			392.934 flags 56 1 at 392.923: palette available true, fired false; before: held none
			392.935 flags 56 0 at 392.927: palette available true, fired false; before: held 56
			393.041 flags 56 1 at 392.989: palette available true, fired false; before: held none
			393.086 key 12 0: the Shift tap resets
			"""
		XCTAssertEqual(ShiftShiftCheck.releases(in: lateRelease.split(separator: "\n")), 1)
		let rightShift = """
			10.000 flags 60 1 at 9.990: palette available true, fired false
			10.010 flags 60 0 at 10.000: palette available true, fired false
			10.100 flags 60 1 at 10.090: palette available true, fired false
			10.110 flags 60 0 at 10.100: palette available true, fired true
			10.120 flags 56 ignored: its window 3, ours 4, key 4
			"""
		XCTAssertEqual(ShiftShiftCheck.releases(in: rightShift.split(separator: "\n")), 2)
	}
}
