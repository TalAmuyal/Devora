import CoreBindings
import Foundation
import Store
import Testing

@Test func agentFacadeBindingsCreateListAndDeleteWithoutOpeningAProcess() async throws {
	let fixture = try Fixture()
	let profile = try fixture.makeProfile("agents")
	let core = try DevoraCore(configPath: fixture.configPath, statePath: nil, log: fixture.log())
	let chatEvents = try core.subscribeAgentChats()
	let snapshot = try await chatEvents.nextBatch(max: 100)
	guard case .snapshot(let chats, _, _) = snapshot.first else {
		Issue.record("Expected an initial chat snapshot")
		return
	}
	#expect(chats.isEmpty)
	try chatEvents.close()
	#expect(try await chatEvents.nextBatch(max: 100).isEmpty)

	let creation = try core.createAgentSpace(
		profilePath: profile,
		form: AgentCreationForm(name: "Delta", role: "Developer", repos: [], inputs: [:], keepCodingInstructions: true, model: nil, githubIdentity: nil, introEntry: nil, sections: []),
		launchInputs: [:])
	var finished = false
	while !finished {
		let batch = try await creation.events.nextBatch(max: 100)
		#expect(!batch.isEmpty)
		for event in batch {
			switch event {
			case .done(let name, _):
				#expect(name == "Delta")
				finished = true
			case .failed(let message):
				Issue.record("Agent creation failed \(message)")
				return
			case .cancelled:
				Issue.record("Agent creation was cancelled")
				return
			case .step, .log:
				break
			}
		}
	}
	try creation.events.close()
	let spaces = try core.listAgentSpaces(profilePath: profile)
	#expect(spaces.count == 1)
	#expect(spaces.first?.role == "Developer")
	#expect(spaces.first?.error == nil)
	let history = try await core.agentHistory(profilePath: profile, name: "Delta", after: 0, limit: 50)
	#expect(history.isEmpty)
	let tail = try await core.agentHistoryBefore(profilePath: profile, name: "Delta", before: nil, limit: 50)
	#expect(tail.isEmpty)
	try await core.deleteAgentSpace(profilePath: profile, name: "Delta")
	#expect(try core.listAgentSpaces(profilePath: profile).isEmpty)
	try await core.shutdownAgents()
}

// An agent's GitHub identity through the store: given at creation, read back, refused with the core's reason when its
// secret can't be read, and removed. Only file secrets: these tests run outside the app's test mode, where a keychain
// item would be the login keychain's.
@Test func anAgentsGitHubIdentityIsCreatedWithItReadChangedAndRemovedThroughTheStore() async throws {
	let fixture = try Fixture()
	let profile = try fixture.makeProfile("agents")
	let store = await Store(configPath: fixture.configPath, state: .inMemory, log: try fixture.log())
	let core = try DevoraCore(configPath: fixture.configPath, statePath: nil, log: fixture.log())
	let token = fixture.root.appending(path: "token")
	try "ghp_x\n".write(to: token, atomically: true, encoding: .utf8)
	try FileManager.default.setAttributes([.posixPermissions: 0o644], ofItemAtPath: token.path)
	let identity = AgentGitHubIdentity.token(secret: .file(path: token.path))
	let creation = try core.createAgentSpace(
		profilePath: profile,
		form: AgentCreationForm(
			name: "Delta", role: nil, repos: [], inputs: [:], keepCodingInstructions: true, model: nil, githubIdentity: identity, introEntry: nil, sections: []),
		launchInputs: [:])
	while !(try await creation.events.nextBatch(max: 100)).contains(where: { if case .done = $0 { true } else { false } }) {}
	try creation.events.close()
	#expect(await store.agentGitHubIdentity(profile: profile, name: "Delta") == identity)

	let refused = await store.checkGitHubSecret(.file(path: token.path))
	#expect(refused?.contains("chmod 600") == true, "\(refused ?? "nothing")")
	try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: token.path)
	#expect(await store.checkGitHubSecret(.file(path: token.path)) == nil)

	let app = AgentGitHubIdentity.app(appId: 7, secret: .file(path: token.path))
	#expect(await store.setAgentGitHubIdentity(profile: profile, name: "Delta", app) == nil)
	#expect(await store.agentGitHubIdentity(profile: profile, name: "Delta") == app)
	#expect(await store.setAgentGitHubIdentity(profile: profile, name: "Delta", nil) == nil)
	#expect(await store.agentGitHubIdentity(profile: profile, name: "Delta") == nil)
	try await core.shutdownAgents()
}
