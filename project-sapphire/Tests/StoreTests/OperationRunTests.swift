import CoreBindings
import Foundation
import Testing
import TestSupport

@testable import Store

/// The rules every cancellable operation's run keeps, whichever operation it follows.
@MainActor
struct OperationRunTests {
	private final class Cancels {
		var ids: [UInt32] = []
	}

	private func run() -> (CreationRun, Cancels) {
		let cancels = Cancels()
		return (CreationRun { cancels.ids.append($0) }, cancels)
	}

	private let workspace = CreatedWorkspace(path: "/profile/workspaces/ws-1", name: "ws-1")

	@Test func aCancelBeforeTheIdIsHeldUntilItArrives() {
		let (run, cancels) = run()

		run.cancel()
		#expect(cancels.ids.isEmpty)
		run.started(id: 7)

		#expect(cancels.ids == [7])
	}

	@Test func itEndsOnceAndIgnoresEventsAfterTheEnd() {
		let (run, _) = run()
		run.started(id: 1)

		run.progressed([.step(label: "Cloning"), .done(workspace: workspace), .failed(message: "late"), .step(label: "late")])
		run.end(.failed("the progress stopped before the end"))

		#expect(run.outcome == .done(workspace))
		#expect(run.progress.steps.map(\.label) == ["Cloning"])
		#expect(run.progress.failure == nil)
	}

	@Test func aCancelAfterTheEndDoesNothing() {
		let (run, cancels) = run()
		run.started(id: 1)
		run.progressed([.cancelled])

		run.cancel()

		#expect(cancels.ids.isEmpty)
	}

	@Test func aHeldCancelIsDroppedWhenTheRunEndsBeforeItsId() {
		let (run, cancels) = run()
		run.cancel()
		run.end(.notStarted)

		run.started(id: 3)

		#expect(cancels.ids.isEmpty)
	}
}

/// Agent Space creation through the store, against the real core and real git repos.
@MainActor
@Suite(.timeLimit(.minutes(2)))
struct AgentCreationTests {
	private func form(repos: [String]) -> AgentCreationForm {
		AgentCreationForm(name: "Delta", role: "Developer", repos: repos, inputs: [:], keepCodingInstructions: true, model: nil, githubIdentity: nil, introEntry: nil, sections: [], template: nil)
	}

	@Test func aCreationStreamsItsStepsAndEndsDone() async throws {
		let fixture = try Fixture()
		let (profile, repo) = try await fixture.originBackedProfile(prepare: nil)
		let store = Store(configPath: fixture.configPath, state: .inMemory, log: try fixture.log())
		await store.dispatch(.load).value

		let outcome = await withCheckedContinuation { continuation in
			_ = store.startAgentCreation(form(repos: [repo])) { continuation.resume(returning: $0) }
		}

		#expect(outcome == .done(name: "Delta"))
		#expect(FileManager.default.fileExists(atPath: "\(profile)/agent-spaces/Delta/repo/file.txt"))
		#expect(store.scrapeErrors() == [])
	}

	@Test func aCancelWhilePreparingEndsCancelledAndRemovesTheSpace() async throws {
		let fixture = try Fixture()
		let (profile, repo) = try await fixture.originBackedProfile(prepare: "sleep 30")
		let store = Store(configPath: fixture.configPath, state: .inMemory, log: try fixture.log())
		await store.dispatch(.load).value

		var outcome: AgentCreationOutcome?
		let run = store.startAgentCreation(form(repos: [repo])) { outcome = $0 }
		try await eventually(looks: 3_000) { run.steps.contains { $0.hasPrefix("Preparing") } }
		run.cancel()

		try await eventually(looks: 2_000) { outcome != nil }
		#expect(outcome == .cancelled)
		#expect(!run.isRunning)
		#expect(!FileManager.default.fileExists(atPath: "\(profile)/agent-spaces/Delta"))
		#expect(store.scrapeErrors() == [])
	}
}
