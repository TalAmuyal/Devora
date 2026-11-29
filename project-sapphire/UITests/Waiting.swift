import XCTest

/// Waits until `condition` holds, checking it at once and then every 0.1 s (a check takes as long as its queries of the app, and the next one follows it), and fails with `message` when it doesn't within `timeout`; returns whether it held.
/// Every UI test waits on a condition through this, never `XCTNSPredicateExpectation` (nor `expectation(for:evaluatedWith:)`, which makes one): its first check comes about a second after the wait starts, however soon the condition holds.
@MainActor
@discardableResult
func waitUntil(_ message: @autoclosure () -> String, timeout: TimeInterval, file: StaticString = #filePath, line: UInt = #line,
	_ condition: () -> Bool) -> Bool {
	let deadline = Date.now.addingTimeInterval(timeout)
	while !condition() {
		guard Date.now < deadline else {
			XCTFail("\(message()) (not within \(timeout) s)", file: file, line: line)
			return false
		}
		Thread.sleep(forTimeInterval: 0.1)
	}
	return true
}

extension XCUIElement {
	/// Whether the element meets `format`, an `NSPredicate` over its attributes (`hasKeyboardFocus`, `value`), as a `waitUntil` condition.
	func matches(_ format: String) -> Bool {
		NSPredicate(format: format).evaluate(with: self)
	}
}
