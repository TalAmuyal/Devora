import Layers

/// What the Workspace Hub lists: the agents (ADR-012), or the workspaces of a category; `a`, `1`, `2` and `3` pick one.
enum HubKind {
	case agents
	case workspaces
}

/// The Workspace Hub's rows of one kind, with everything that differs by kind: the rows under its filter, their cursor,
/// how they are listed, and what `Enter`, `n` and the kind's own keys do. The hub keeps the rest for both kinds.
@MainActor
protocol HubSection: AnyObject {
	/// The filter field's text while this kind is shown; switching kinds clears it, so that a filter typed for one kind can't empty the other's list unseen.
	var filter: String { get set }
	var cursor: ListCursor { get set }
	/// The rows under the filter.
	var count: Int { get }
	/// False until the first listing of this opening is done, while the list shows its loading placeholder.
	var loaded: Bool { get }
	/// Lists the rows, selecting `profile` first when it is given; `fresh` drops what was loaded about them (the workspaces' statuses).
	/// Returns false when a call failed, which has its banner.
	func list(selecting profile: String?, fresh: Bool) async -> Bool
	/// Back to the loading placeholder, for a listing that starts over.
	func reset()
	func openFocused()
	/// What `n` and the list's "New" button do.
	func create()
	/// The kind's own keys, after the hub's; false for a key it has no use for.
	func handleKey(_ key: Layers.KeyPress) -> Bool
	/// The kind's own key hints, between the hub's.
	var hints: [(keys: String, description: String)] { get }
}
