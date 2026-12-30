import CoreBindings
import Foundation
import Store
import Testing

@testable import AppShell

/// A pasteboard of the test's own, so no test touches the user's clipboard.
private final class FakePasteboard: Pasteboard, @unchecked Sendable {
	var copied: [String] = []
	func copy(_ text: String) { copied.append(text) }
}

@MainActor
struct AgentInboxTests {
	@Test func aCopyWritesThroughTheInjectedPasteboardAndSaysWhatItCopied() {
		let pasteboard = FakePasteboard()
		#expect(CopyAction(pasteboard: pasteboard)("#5") == "Copied #5")
		#expect(pasteboard.copied == ["#5"])
	}

	@Test func theToastShowsForItsDefaultUnlessATestRunSetsAPositiveTime() {
		#expect(AgentInboxModel.toastSeconds(from: [:]) == 1.5)
		#expect(AgentInboxModel.toastSeconds(from: ["DEVORA_TEST_TOAST_SECONDS": "60"]) == 60)
		for value in ["0", "-1", "soon", "inf"] {
			#expect(AgentInboxModel.toastSeconds(from: ["DEVORA_TEST_TOAST_SECONDS": value]) == 1.5)
		}
	}

	// The widget's label and its dot are the core's words for the summary.
	@Test func theWidgetSaysWhatIsQueuedElseWhatIsSubscribedAndNothingForNeither() throws {
		let summary = { (subscriptions: UInt32, queued: UInt32, attention: UInt32) in
			InboxSummary(subscriptions: subscriptions, queued: queued, attention: attention)
		}
		#expect(try inboxWidgetLabel(summary: summary(0, 0, 0)) == nil)
		#expect(try inboxWidgetLabel(summary: summary(4, 0, 0)) == "4 subscribed")
		#expect(try inboxWidgetLabel(summary: summary(4, 1, 0)) == "1 queued")
		#expect(try inboxAttentionLabel(summary: summary(4, 1, 0)) == nil)
		#expect(try inboxAttentionLabel(summary: summary(4, 1, 2)) == "2 need attention")
	}

	@Test func removingStartsWithAnEmptyMessageAndCancellingLeavesTheSubscription() throws {
		let log = try AppLog.open(path: FileManager.default.temporaryDirectory.appending(path: "inbox-\(UUID()).log").path)
		let store = Store(configPath: "/nonexistent/config.json", state: .inMemory, log: log)
		let model = AgentInboxModel(store: store, profile: "/nowhere", name: "Delta")
		let subscription = InboxSubscription(
			id: 5, kind: .command, subject: "Nightly build", watches: "./check.sh", everySeconds: 60, once: false, dueAt: nil,
			lastRunAt: nil, failingSince: nil, failedRuns: 0, lastFailure: nil, health: .ok, structured: false)
		model.message = "left over"
		model.startRemoving(subscription)
		#expect(model.removing == subscription)
		#expect(model.message.isEmpty)
		model.removing = nil
		#expect(model.removing == nil)
	}
}
