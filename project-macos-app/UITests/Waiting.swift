import XCTest

/// Waits until `condition` holds, checking it at once and then every 0.1 s (a check takes as long as its queries of the app, and the next one follows it), and fails with `message` when it doesn't within `timeout`; returns whether it held.
/// Every UI test waits on a condition through this, never `XCTNSPredicateExpectation` (nor `expectation(for:evaluatedWith:)`, which makes one): its first check comes about a second after the wait starts, however soon the condition holds.
@MainActor
@discardableResult
func waitUntil(_ message: @autoclosure () -> String, timeout: TimeInterval, file: StaticString = #filePath, line: UInt = #line,
	_ condition: () -> Bool) -> Bool {
	if poll(timeout: timeout, condition) { return true }
	XCTFail("\(message()) (not within \(timeout) s)", file: file, line: line)
	return false
}

/// Checks `condition` at once and then every 0.1 s until it holds or `timeout` passes; returns whether it held, without
/// recording a failure: for a wait whose running out is a case the caller handles (`shiftShift`'s missing release).
@MainActor
func poll(timeout: TimeInterval, _ condition: () -> Bool) -> Bool {
	let deadline = Date.now.addingTimeInterval(timeout)
	while !condition() {
		guard Date.now < deadline else { return false }
		Thread.sleep(forTimeInterval: 0.1)
	}
	return true
}

extension XCUIElement {
	/// Waits until the element exists, as `waitForExistence(timeout:)` does, and returns whether it did, without recording a failure.
	/// Every UI test waits through this rather than XCUITest's own, whose first check comes about a second after the wait starts even when the element is already there (`scripts/ci/lint-ui-waits.sh` fails on it).
	@MainActor
	@discardableResult
	func waitToExist(timeout: TimeInterval) -> Bool {
		poll(timeout: timeout) { exists }
	}

	/// Waits until the element no longer exists, as `waitForNonExistence(timeout:)` does, and returns whether it went, without recording a failure.
	@MainActor
	@discardableResult
	func waitToDisappear(timeout: TimeInterval) -> Bool {
		poll(timeout: timeout) { !exists }
	}

	/// Whether the element meets `format`, an `NSPredicate` over its attributes (`hasKeyboardFocus`, `value`), as a `waitUntil` condition.
	func matches(_ format: String) -> Bool {
		NSPredicate(format: format).evaluate(with: self)
	}
}
