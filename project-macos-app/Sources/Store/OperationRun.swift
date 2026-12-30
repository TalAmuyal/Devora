import CoreBindings
import Observation

/// One cancellable operation the core runs (a task creation, an add-repo or a clone, an Agent Space creation), from its start until it ends: its progress, folded from its events, then its outcome.
///
/// It ends once: events after the end are ignored, as is a cancel. A cancel asked for before the core has returned the operation's id is held until it has.
@MainActor
@Observable
public final class OperationRun<ID: Sendable, Event, Progress, Outcome: Equatable> {
	public private(set) var progress: Progress
	/// Nil while it runs.
	public private(set) var outcome: Outcome?

	@ObservationIgnored private var id: ID?
	@ObservationIgnored private var cancelRequested = false
	@ObservationIgnored private let cancelOperation: @MainActor (ID) -> Void
	/// Folds an event into the progress; the last event returns the outcome.
	@ObservationIgnored private let fold: (inout Progress, Event) -> Outcome?
	/// What the progress shows of the outcome.
	@ObservationIgnored private let ended: (inout Progress, Outcome) -> Void

	init(
		progress: Progress,
		fold: @escaping (inout Progress, Event) -> Outcome?,
		ended: @escaping (inout Progress, Outcome) -> Void = { _, _ in },
		cancel: @escaping @MainActor (ID) -> Void
	) {
		self.progress = progress
		self.fold = fold
		self.ended = ended
		cancelOperation = cancel
	}

	public var isRunning: Bool { outcome == nil }
	/// Whether the core has returned its id.
	var hasStarted: Bool { id != nil }

	/// Asks the core to stop it.
	public func cancel() {
		guard isRunning else { return }
		if let id { cancelOperation(id) } else { cancelRequested = true }
	}

	func started(id: ID) {
		self.id = id
		if cancelRequested, isRunning { cancelOperation(id) }
	}

	func progressed(_ events: [Event]) {
		for event in events {
			guard isRunning else { return }
			if let outcome = fold(&progress, event) { end(outcome) }
		}
	}

	func end(_ outcome: Outcome) {
		guard isRunning else { return }
		ended(&progress, outcome)
		self.outcome = outcome
	}
}

/// How a task creation, an add-repo or a clone ended.
public enum CreationOutcome: Equatable, Sendable {
	/// Done: the workspace created or added to, or the clone (`path` and `name`).
	case done(CreatedWorkspace)
	/// Cancelled, once the core has undone the work.
	case cancelled
	/// Failed with this message, which also has its banner.
	case failed(String)
	/// The core refused to start it; the failed call has its banner.
	case notStarted
}

/// A task creation, an add-repo or a clone, whose progress is `CreationProgress`.
public typealias CreationRun = OperationRun<UInt32, CreationEvent, CreationProgress, CreationOutcome>

extension OperationRun where ID == UInt32, Event == CreationEvent, Progress == CreationProgress, Outcome == CreationOutcome {
	convenience init(cancel: @escaping @MainActor (UInt32) -> Void) {
		self.init(
			progress: CreationProgress(),
			fold: { progress, event in
				progress.apply(event)
				return switch event {
				case .done(let workspace): .done(workspace)
				case .failed(let message): .failed(message)
				case .cancelled: .cancelled
				case .step, .log: nil
				}
			},
			ended: { progress, outcome in
				if case .failed(let message) = outcome { progress.fail(message) }
			},
			cancel: cancel
		)
	}
}

/// How an Agent Space creation ended.
public enum AgentCreationOutcome: Equatable, Sendable {
	case done(name: String)
	case failed(String)
	case cancelled
}

/// An Agent Space creation, whose progress is its steps' labels.
public typealias AgentCreationRun = OperationRun<UInt64, AgentCreationEvent, [String], AgentCreationOutcome>

extension OperationRun where ID == UInt64, Event == AgentCreationEvent, Progress == [String], Outcome == AgentCreationOutcome {
	convenience init(cancel: @escaping @MainActor (UInt64) -> Void) {
		self.init(
			progress: [],
			fold: { steps, event in
				switch event {
				case .step(let label):
					steps.append(label)
					return nil
				case .log: return nil
				case .done(let name, _): return .done(name: name)
				case .failed(let message): return .failed(message)
				case .cancelled: return .cancelled
				}
			},
			cancel: cancel
		)
	}

	public var steps: [String] { progress }
}
