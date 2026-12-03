import CoreBindings
import Foundation

/// An agent's GitHub identity, set by the user only (`devora-agent-space`'s `github_identity`): the store's side of the
/// GitHub identity sheet. Every rule is the core's; what these return is what the sheet shows.
extension Store {
	/// The agent `name` of `profile`'s identity; nil when it acts as the user, or when it couldn't be read (a banner says why).
	public func agentGitHubIdentity(profile: String, name: String) async -> AgentGitHubIdentity? {
		guard let core else { return nil }
		do {
			return try await core.agentGithubIdentity(profilePath: profile, name: name)
		} catch {
			_ = shown(error, of: "agent_github_identity")
			return nil
		}
	}

	/// Sets who the agent `name` of `profile` acts as on GitHub (nil: as the user), whatever it is doing; why not, when the
	/// core refused it.
	public func setAgentGitHubIdentity(profile: String, name: String, _ identity: AgentGitHubIdentity?) async -> String? {
		guard let core else { return "the core isn't running" }
		do {
			try await core.setAgentGithubIdentity(profilePath: profile, name: name, identity: identity)
			return nil
		} catch { return Self.describe(error) }
	}

	/// Why `secret` can't be read as the agent's polls will read it, asking GitHub nothing; nil when it can.
	public func checkGitHubSecret(_ secret: AgentSecret) async -> String? {
		guard let core else { return "the core isn't running" }
		do {
			try await core.checkGithubSecret(secret: secret)
			return nil
		} catch { return Self.describe(error) }
	}

	/// Who `identity` acts as on GitHub (its login), asked as an agent would; with `repo`, an App's installation there is
	/// checked too.
	public func checkGitHubIdentity(_ identity: AgentGitHubIdentity, repo: String?) async -> Result<String, GitHubCheckRefusal> {
		guard let core else { return .failure(.init(reason: "the core isn't running")) }
		do {
			let launch = try await core.resolveAgentLaunch(resourcesDir: Bundle.main.resourcePath)
			return .success(try await core.checkGithubIdentity(identity: identity, repo: repo, launch: launch))
		} catch { return .failure(.init(reason: Self.describe(error))) }
	}

	/// Stores a pasted secret in the keychain, for the agent named `account`, and answers the item it is in.
	public func storeGitHubSecret(account: String, secret: String) async -> Result<AgentSecret, GitHubCheckRefusal> {
		guard let core else { return .failure(.init(reason: "the core isn't running")) }
		do {
			return .success(try await Task.detached { try core.storeGithubSecret(account: account, secret: secret) }.value)
		} catch { return .failure(.init(reason: Self.describe(error))) }
	}

	/// Removes the keychain item `storeGitHubSecret` made for `account`, for an agent whose creation was given up.
	public func removeGitHubSecret(account: String) async {
		guard let core else { return }
		_ = try? await call("remove_github_secret", { try core.removeGithubSecret(account: account) })
	}
}

/// Why a GitHub identity can't act, as the core said it.
public struct GitHubCheckRefusal: Error, Equatable, Sendable {
	public let reason: String
}
