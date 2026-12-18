import XCTest

/// The New Task dialog with real input: typing in its fields never reaches the hub's keys, Enter toggles the active repo in the filter and creates the task in the title, and Tab stays within the dialog.
final class NewTaskDialogUITests: XCTestCase {
	private var scratch: URL!
	private var app: XCUIApplication!

	override func setUpWithError() throws {
		continueAfterFailure = false
		scratch = FileManager.default.temporaryDirectory.appending(path: "sapphire-uitest-\(UUID().uuidString)")
		try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
	}

	override func tearDownWithError() throws {
		try? FileManager.default.removeItem(at: scratch)
	}

	/// A profile with the repos `api` and `web`, and no workspaces.
	@MainActor
	private func launchWithProfile() throws {
		// The runner's sandbox can't run git, so `scripts/test-ui.sh` makes the repo.
		let template = try XCTUnwrap(
			ProcessInfo.processInfo.environment["SAPPHIRE_GIT_REPO"], "run the XCUITests with scripts/test-ui.sh, which makes their git repo")
		let profile = scratch.appending(path: "Work")
		for repo in ["api", "web"] {
			try FileManager.default.createDirectory(at: profile.appending(path: "repos"), withIntermediateDirectories: true)
			try FileManager.default.copyItem(at: URL(filePath: template), to: profile.appending(path: "repos/\(repo)"))
		}
		try FileManager.default.createDirectory(at: profile.appending(path: "workspaces"), withIntermediateDirectories: true)
		try #"{"name": "Work"}"#.write(to: profile.appending(path: "config.json"), atomically: true, encoding: .utf8)
		let config = scratch.appending(path: "config.json")
		try #"{"repo-update":{"enabled":false},"profiles": ["\#(profile.path)"]}"#.write(to: config, atomically: true, encoding: .utf8)
		app = XCUIApplication.underTest()
		app.launchEnvironment["DEVORA_CONFIG_PATH"] = config.path
		app.launchEnvironment["DEVORA_STATE_DIR"] = scratch.appending(path: "state").path
		app.launch()
		addTeardownBlock { @MainActor [app] in app?.terminate() }
	}

	@MainActor
	func testTypingStaysInTheDialogEnterTogglesInTheFilterAndCreatesFromTheTitle() throws {
		try launchWithProfile()
		XCTAssertTrue(app.staticTexts["No workspaces found"].waitToExist(timeout: 10), "the hub shows its empty list at launch")

		app.typeText("n")
		let dialog = element("new-task-dialog")
		XCTAssertTrue(dialog.waitToExist(timeout: 5), "n opens the New Task dialog")
		let title = element("new-task-title")
		// The hub's keys: `n` would open another dialog, `q` close, `?` the cheatsheet, `f` focus its filter.
		app.typeText("nq?f")
		XCTAssertEqual(title.value as? String, "nq?f", "the title field has the keyboard as the dialog opens")
		XCTAssertFalse(element("hub-cheatsheet").exists, "typing in the title doesn't open the hub's cheat sheet")

		// "+ Clone Repo", then the filter.
		app.typeKey(.tab, modifierFlags: [])
		app.typeKey(.tab, modifierFlags: [])
		app.typeText("we")
		XCTAssertEqual(element("new-task-filter").value as? String, "we")
		let web = element("new-task-repo-web")
		XCTAssertFalse(element("new-task-repo-api").exists, "the filter hides the repos it doesn't match")
		app.typeKey(.return, modifierFlags: [])
		XCTAssertEqual(web.value as? Int, 1, "Enter in the filter checks the active repo")
		app.typeKey(.return, modifierFlags: [])
		XCTAssertEqual(web.value as? Int, 0, "and Enter again unchecks it")
		XCTAssertTrue(dialog.exists, "Enter in the filter leaves the dialog open")

		// Filter, Cancel, Create, then back to the title, whose text a field selects when tabbed into: the focus never leaves the dialog.
		for _ in 0..<3 { app.typeKey(.tab, modifierFlags: []) }
		app.typeText("Ship it")
		XCTAssertEqual(title.value as? String, "Ship it")
		XCTAssertEqual(element("hub-filter").value as? String ?? "", "", "no key reached the hub beneath")

		app.typeKey(.return, modifierFlags: [])
		XCTAssertTrue(dialog.waitToDisappear(timeout: 5), "Enter in the title creates the task and closes the dialog")
		XCTAssertTrue(app.hubHeader.waitToDisappear(timeout: 5), "creating the task closes the hub")
		XCTAssertTrue(app.staticTexts["Ship it"].waitToExist(timeout: 10), "the task's tab opens, named after it")
		XCTAssertTrue(
			FileManager.default.fileExists(atPath: scratch.appending(path: "Work/workspaces/ws-1/task.json").path),
			"the task's workspace is created")
	}

	@MainActor
	func testEscapeClosesTheDialogButNotTheHub() throws {
		try launchWithProfile()
		XCTAssertTrue(app.staticTexts["No workspaces found"].waitToExist(timeout: 10), "the hub shows its empty list at launch")

		app.buttons["+ New Task"].click()
		let dialog = element("new-task-dialog")
		XCTAssertTrue(dialog.waitToExist(timeout: 5), "+ New Task opens the dialog")
		app.typeKey(.escape, modifierFlags: [])

		XCTAssertTrue(dialog.waitToDisappear(timeout: 5), "Escape closes the dialog")
		XCTAssertTrue(app.hubHeader.exists, "Escape leaves the hub open")
	}

	/// The dimmed backdrop closes the dialog on a click, and only on a press that began on it: a press in the dialog dragged out and released on the backdrop (a text selection, say) leaves it open.
	@MainActor
	func testAClickOnTheBackdropClosesTheDialogButAPressDraggedOutOfItDoesNot() throws {
		try launchWithProfile()
		XCTAssertTrue(app.staticTexts["No workspaces found"].waitToExist(timeout: 10), "the hub shows its empty list at launch")
		app.buttons["+ New Task"].click()
		let dialog = element("new-task-dialog")
		XCTAssertTrue(dialog.waitToExist(timeout: 5), "+ New Task opens the dialog")
		let backdrop = app.windows.firstMatch.coordinate(withNormalizedOffset: CGVector(dx: 0.03, dy: 0.5))

		element("new-task-title").coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
			.click(forDuration: 0.2, thenDragTo: backdrop)
		XCTAssertTrue(dialog.exists, "a press that began in the dialog doesn't close it where it's released")

		backdrop.click()
		XCTAssertTrue(dialog.waitToDisappear(timeout: 5), "a click on the backdrop closes the dialog")
		XCTAssertTrue(app.hubHeader.exists, "closing the dialog leaves the hub open")
	}

	/// The Clone Repo dialog over the New Task dialog: its URL field has the keyboard, Escape closes it alone, and Enter clones, after which the New Task list has the clone, selected.
	@MainActor
	func testCloneRepoTakesTheKeysAndItsCloneJoinsTheNewTaskList() throws {
		try launchWithProfile()
		XCTAssertTrue(app.staticTexts["No workspaces found"].waitToExist(timeout: 10), "the hub shows its empty list at launch")
		app.typeText("n")
		let newTask = element("new-task-dialog")
		XCTAssertTrue(newTask.waitToExist(timeout: 5), "n opens the New Task dialog")

		// The title, then "+ Clone Repo", which Space presses.
		app.typeKey(.tab, modifierFlags: [])
		app.typeKey(.space, modifierFlags: [])
		let clone = element("clone-repo-dialog")
		XCTAssertTrue(clone.waitToExist(timeout: 5), "the clone key opens the Clone Repo dialog")
		let url = element("clone-repo-url")
		app.typeText("q")
		XCTAssertEqual(url.value as? String, "q", "the URL field has the keyboard as the dialog opens, and q types")
		app.typeKey(.escape, modifierFlags: [])
		XCTAssertTrue(clone.waitToDisappear(timeout: 5), "Escape closes the Clone Repo dialog")
		XCTAssertTrue(newTask.exists, "Escape closes the Clone Repo dialog alone")

		element("new-task-clone-repo").click()
		XCTAssertTrue(clone.waitToExist(timeout: 5), "Clone Repo… opens the dialog again")
		let template = try XCTUnwrap(ProcessInfo.processInfo.environment["SAPPHIRE_GIT_REPO"])
		app.typeText("file://\(template)")
		let hint = element("clone-repo-hint")
		XCTAssertTrue(hint.waitToExist(timeout: 5), "a URL shows where the clone goes")
		XCTAssertEqual(hint.value as? String, "Clones to:  \(scratch.appending(path: "Work/repos/repo").path)")

		app.typeKey(.return, modifierFlags: [])
		XCTAssertTrue(clone.waitToDisappear(timeout: 30), "the clone closes its dialog once done")
		let cloned = element("new-task-repo-repo")
		XCTAssertTrue(cloned.waitToExist(timeout: 5), "the clone joins the New Task list")
		XCTAssertEqual(cloned.value as? Int, 1, "the clone is checked")
		XCTAssertTrue(FileManager.default.fileExists(atPath: scratch.appending(path: "Work/repos/repo/.git").path), "the clone is on disk")
	}

	@MainActor
	private func element(_ identifier: String) -> XCUIElement {
		app.descendants(matching: .any)[identifier].firstMatch
	}
}
