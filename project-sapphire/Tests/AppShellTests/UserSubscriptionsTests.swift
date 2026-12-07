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
		#expect(model.source == .command(command: "/bin/check --quiet", everySeconds: 600, once: true))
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
		let subscribing = Task { await model.subscribe() }
		// Once it's busy, the subscribe waits for the core, and resumes only after this test gives up the main actor.
		for _ in 0..<1000 where !model.busy { await Task.yield() }
		try #require(model.busy, "the subscribe must be in flight")
		#expect(!model.canSubscribe, "no second subscribe meanwhile")
		model.cancelForm()
		#expect(model.subscribing && model.managing, "Cancel does nothing while it's in flight")
		await subscribing.value
		#expect(!model.busy)
	}
}
