import CoreBindings

extension Store {
	/// Starts the app-owned artifact watch after launch, as the repo updates. Operational failures stay in the log.
	public func startArtifactWatch() async {
		guard let core else { return }
		do { try await Task.detached { try core.startArtifactWatch() }.value }
		catch { logWarning("start_artifact_watch failed: \(error)") }
	}

	public func artifactWatchWoke() async {
		guard let core else { return }
		do { try await Task.detached { try core.artifactWatchWoke() }.value }
		catch { logWarning("artifact_watch_woke failed: \(error)") }
	}
}
