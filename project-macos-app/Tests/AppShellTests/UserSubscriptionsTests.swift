@testable import AppShell
import CoreBindings
import Foundation
import Store
import Testing

@MainActor
struct UserSubscriptionsTests {
	private func model() throws -> UserSubscriptionsModel {
		let log = try AppLog.open(path: FileManager.default.temporaryDirectory.appending(path: "subscriptions-\(UUID()).log").path)
		return UserSubscriptionsModel(store: Store(configPath: "/nonexistent/config.json", state: .inMemory, log: log))
	}

	@Test func theFormAsksForWhatItsKindNeeds() throws {
		let model = try model()
		model.form.profile = "/profiles/work"
		#expect(!model.canSubscribe, "a subject first")
		model.form.subject = "Nightly build"
		#expect(!model.canSubscribe, "and the pull request")
		model.form.pullRequest = "o/r#7"
		#expect(model.canSubscribe)
		#expect(model.source == .pullRequest(pull: "o/r#7"))
		model.form.kind = .command
		#expect(!model.canSubscribe, "a command needs its command line")
		model.form.command = "/bin/check --quiet"
		model.form.everySeconds = "600"
		model.form.once = true
		#expect(model.canSubscribe)
		#expect(model.source == .command(command: "/bin/check --quiet", everySeconds: 600, once: true, structured: false))
		model.form.structured = true
		#expect(model.source == .command(command: "/bin/check --quiet", everySeconds: 600, once: true, structured: true))
		model.form.everySeconds = "ten"
		#expect(model.source == nil, "not a number of seconds")
		model.form.kind = .timer
		model.form.at = Date(timeIntervalSince1970: 1_800_000_000)
		#expect(model.source == .timer(atMs: 1_800_000_000_000))
		model.form.profile = nil
		#expect(!model.canSubscribe, "and a profile")
	}

	@Test func aConversationKnowsItsSubscriptionBySender() throws {
		let model = try model()
		#expect(model.subscription(sentAs: "Subscription #3") == nil, "nothing read yet")
	}

	@Test func cancellingTheFormGoesBackToTheListOrClosesTheSheetWhenThereIsNone() throws {
		let model = try model()
		model.managing = true
		model.startSubscribing()
		model.cancelForm()
		#expect(!model.managing, "with no subscriptions, the sheet closes")
	}

	@Test func aSubscribeInFlightCantBeCancelledAndDisablesSubscribe() async throws {
		let model = try model()
		model.managing = true
		model.startSubscribing()
		model.form.profile = "/profiles/work"
		model.form.subject = "Review"
		model.form.kind = .timer
		// The core's answer waits until the test releases it, as the first subscribe of a run waits for the login shell.
		var release: CheckedContinuation<Void, Never>?
		model.subscribeUser = { _, _, _ in
			await withCheckedContinuation { release = $0 }
			return nil
		}
		let subscribing = Task { await model.subscribe() }
		for _ in 0..<1000 where release == nil { await Task.yield() }
		let answer = try #require(release, "the subscribe must reach the core")
		#expect(model.busy)
		#expect(!model.canSubscribe, "no second subscribe meanwhile")
		model.cancelForm()
		#expect(model.subscribing && model.managing, "Cancel does nothing while it's in flight")
		answer.resume()
		await subscribing.value
		#expect(!model.busy)
		#expect(!model.subscribing, "once subscribed, the sheet goes back to its list")
	}
}
