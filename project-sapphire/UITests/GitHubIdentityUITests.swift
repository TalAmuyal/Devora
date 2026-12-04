import XCTest

/// The GitHub identity sheet with real clicks and keys, from an agent's More menu: Escape cancels it with nothing saved,
/// the path field takes the typing, and Return saves, after which the menu names the identity.
///
/// Its radio buttons and segments are clicked: on macOS, Tab and Space reach them only with the system's keyboard
/// navigation setting on, which neither CI's runners nor a default Mac have.
final class GitHubIdentityUITests: XCTestCase {
	@MainActor
	func testEscapeCancelsAndReturnSavesWhatWasTyped() throws {
		continueAfterFailure = false
		let (app, _, scratch) = try launchWithANewAgent(self, scratchName: "sapphire-github-identity")
		let token = scratch.appending(path: "token")
		try "ghp_ui_test\n".write(to: token, atomically: true, encoding: .utf8)
		try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: token.path)

		let more = app.descendants(matching: .any)["agent-more"].firstMatch
		XCTAssertTrue(more.waitForExistence(timeout: 20), "The widget bar starts with the more widget")
		let sheet = app.descendants(matching: .any)["github-identity"].firstMatch
		let open = {
			more.click()
			let entry = app.menuItems["GitHub identity…"].firstMatch
			XCTAssertTrue(entry.waitForExistence(timeout: 10), "The more menu offers the GitHub identity")
			entry.click()
			XCTAssertTrue(sheet.waitForExistence(timeout: 10), "The menu item opens the sheet")
		}
		let current = { () -> String in
			more.click()
			let line = app.menuItems.matching(NSPredicate(format: "title BEGINSWITH %@", "Currently: ")).firstMatch
			XCTAssertTrue(line.waitForExistence(timeout: 10), "The menu says what the identity is")
			let title = line.title
			app.typeKey(.escape, modifierFlags: [])
			XCTAssertTrue(line.waitForNonExistence(timeout: 5), "Escape closes the menu")
			return title
		}

		open()
		app.typeKey(.escape, modifierFlags: [])
		XCTAssertTrue(sheet.waitForNonExistence(timeout: 10), "Escape cancels the sheet")
		XCTAssertEqual(current(), "Currently: Acts as you", "A cancelled sheet saves nothing")

		open()
		// The options are you, a token and an App, in that order; each option's label carries its summary too.
		let choices = app.descendants(matching: .any)["github-identity-kind"].firstMatch.radioButtons
		let tokenChoice = choices.element(boundBy: 1)
		XCTAssertTrue(tokenChoice.waitForExistence(timeout: 10), "The first step offers a token")
		XCTAssertEqual(choices.count, 3, "You, a token and an App: \(choices.allElementsBoundByIndex.map(\.label))")
		tokenChoice.click()
		// A segment is a radio button or a button, depending on the macOS release; it is found by its label.
		let fileHome = app.descendants(matching: .any)["github-identity-home"].firstMatch
			.descendants(matching: .any).matching(NSPredicate(format: "label == %@", "A file")).firstMatch
		XCTAssertTrue(fileHome.waitForExistence(timeout: 10), "Choosing a token shows where it is")
		fileHome.click()
		let path = app.textFields["github-identity-path"].firstMatch
		XCTAssertTrue(path.waitForExistence(timeout: 10), "Choosing a file shows its path field")
		path.click()
		path.typeText(token.path)
		app.typeKey(.return, modifierFlags: [])
		XCTAssertTrue(sheet.waitForNonExistence(timeout: 15), "Return saves a secret the core can read, and the sheet closes")
		XCTAssertEqual(current(), "Currently: A token, from \(token.path)")
	}
}
