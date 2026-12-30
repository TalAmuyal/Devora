import CoreBindings

/// Quick Open's search and what a Little Dev window shows of a file.
extension Store {
	/// The space the active tab's Quick Open searches: its workspace, or its agent space; nil for any other tab, or
	/// none.
	public func quickOpenSpaceOfActiveTab() -> QuickOpenSpace? {
		let window = app.window
		guard let tab = window.tabs.first(where: { $0.id == window.activeTab }) else { return nil }
		switch tab.session.kind {
		case .workspace(let path): return .workspace(path: path)
		case .agentSpace(let name):
			guard let profile = tab.session.profilePath else { return nil }
			return .agentSpace(profilePath: profile, name: name)
		default: return nil
		}
	}

	/// What `query` finds (`DevoraCore.quickOpen`); nil when the call failed, which has its banner.
	public func quickOpen(space: QuickOpenSpace?, query: String, showIgnored: Bool) async -> QuickOpenAnswer? {
		guard let core else { return nil }
		do {
			return try await core.quickOpen(space: space, query: query, showIgnored: showIgnored)
		} catch {
			_ = shown(error, of: "quick_open")
			return nil
		}
	}

	/// The file as a Little Dev window shows it; nil when the call failed, which has its banner.
	public func readViewedFile(path: String) async -> ViewedFile? {
		guard let core else { return nil }
		return try? await call("read_viewed_file") { try core.readViewedFile(path: path) }
	}

	/// The file's changes until the subscription is closed; nil when it can't be watched, which has its banner.
	public func watchViewedFile(path: String) -> ViewedFileSubscription? {
		guard let core else { return nil }
		return try? call("watch_viewed_file") { try core.watchViewedFile(path: path) }
	}
}
