import XCTest

extension XCUIApplication {
	/// The app every UI test launches: it traces the input it receives (the app's `InputTrace`) to a fresh file of its own,
	/// which the test's first failure attaches, so that a click, hover or key that "did nothing" shows whether the app got it.
	/// `scripts/ci/lint-ui-launches.sh` refuses a bare `XCUIApplication()`, whose failure would show nothing of the kind.
	///
	/// It also runs without AppKit's AutoFill heuristics. With them, a text field taking the focus starts macOS's AutoFill
	/// helper, whose hidden window holds the keyboard focus for an instant now and then, and a key XCUITest posts then
	/// goes to that helper instead of the app: CI runners' logs showed WindowServer deliver an Escape and a Return to it,
	/// and the tests failed as if the app had ignored them. The keys are undocumented: AppKit reads `NSAutoFillHeuristicsEnabled`,
	/// and older AppKit `NSAutoFillHeuristicControllerEnabled`. The app a user runs still has the heuristics on, so the
	/// UI tests no longer cover that path.
	@MainActor
	static func underTest() -> XCUIApplication {
		let app = XCUIApplication()
		app.launchArguments += ["-NSAutoFillHeuristicsEnabled", "NO", "-NSAutoFillHeuristicControllerEnabled", "NO"]
		let trace = FileManager.default.temporaryDirectory.appending(path: "input-trace-\(UUID().uuidString).log")
		app.launchEnvironment["DEVORA_INPUT_TRACE"] = trace.path
		InputTraces.shared.add(trace)
		return app
	}

	/// The file the app traces its input to (`underTest()`); each launch of it appends, after a `launch:` line.
	var inputTrace: URL {
		URL(filePath: launchEnvironment["DEVORA_INPUT_TRACE"] ?? "/dev/null")
	}
}

/// The input traces of the running test's apps, attached, whole, when it records its first failure: at that moment rather
/// than in teardown, so that each holds what the app had received when the test failed, before teardown's quit.
/// Attached as `Input trace <n> of <count>`, in the order the test made the apps.
final class InputTraces: NSObject, XCTestObservation, @unchecked Sendable {
	@MainActor static let shared: InputTraces = {
		let traces = InputTraces()
		XCTestObservationCenter.shared.addTestObserver(traces)
		return traces
	}()

	private var traces: [URL] = []
	private var attached = false

	@MainActor
	fileprivate func add(_ trace: URL) {
		traces.append(trace)
	}

	func testCaseWillStart(_ testCase: XCTestCase) {
		traces = []
		attached = false
	}

	func testCase(_ testCase: XCTestCase, didRecord issue: XCTIssue) {
		// Not for a warning, which fails nothing: Xcode's thread checker records one in tests that pass.
		guard issue.isFailure, !attached, !traces.isEmpty else { return }
		attached = true
		for (index, trace) in traces.enumerated() {
			let text = (try? String(contentsOf: trace, encoding: .utf8)) ?? "(the app wrote no input trace: was it launched?)"
			let attachment = XCTAttachment(string: text)
			attachment.name = "Input trace \(index + 1) of \(traces.count)"
			attachment.lifetime = .keepAlways
			testCase.add(attachment)
		}
	}

	func testCaseDidFinish(_ testCase: XCTestCase) {
		for trace in traces { try? FileManager.default.removeItem(at: trace) }
		traces = []
	}
}
