import CoreBindings
import Observation

/// An operation on a profile's repos, which streams its progress in the dialog that started it, as Ember's `driveCreationDialog` does.
public enum RepoOperationRequest: Equatable, Sendable {
	/// Adds a worktree of the repo at `sourceRepoPath` to the workspace, as `worktreeDirName` (`add_repo_to_workspace`).
	case addRepo(workspacePath: String, sourceRepoPath: String, worktreeDirName: String)
	/// Clones the repo at `url` into the profile's `repos/`, detached (`clone_repo_into_profile`).
	case cloneRepo(profilePath: String, url: String)
}

/// The workspace an Add Repo adds to, and the profile whose repos it offers: the workspace's own, whichever profile is selected.
public struct AddRepoTarget: Equatable, Sendable {
	public let workspacePath: String
	public let profilePath: String

	public init(workspacePath: String, profilePath: String) {
		self.workspacePath = workspacePath
		self.profilePath = profilePath
	}

	public init(_ workspace: Workspace) {
		self.init(workspacePath: workspace.path, profilePath: workspace.profilePath)
	}

	/// The worktree's directory name in the workspace: the repo's name, then `-<postfix>` when the postfix, trimmed, isn't empty, as Ember names it.
	public static func worktreeDirName(repo: String, postfix: String) -> String {
		let postfix = postfix.trimmingCharacters(in: .whitespacesAndNewlines)
		return postfix.isEmpty ? repo : "\(repo)-\(postfix)"
	}
}
