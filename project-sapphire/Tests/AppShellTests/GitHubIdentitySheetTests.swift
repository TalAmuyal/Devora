@testable import AppShell
import CoreBindings
import Foundation
import Store
import Testing

/// The GitHub identity sheet's model: what it builds from its steps, when it can save, and that Save goes through the
/// core's check of the secret. Only file secrets here: these tests run outside the app's test mode, so a keychain item
/// would be the login keychain's (the acceptance scenarios cover the keychain, in memory).
@MainActor
@Suite(.timeLimit(.minutes(2)))
struct GitHubIdentitySheetTests {
	let store: Store
	let directory = FileManager.default.temporaryDirectory.appending(path: "github-identity-\(UUID())")

	init() throws {
		let log = try AppLog.open(path: FileManager.default.temporaryDirectory.appending(path: "github-identity-\(UUID()).log").path)
		store = Store(configPath: "/nonexistent/config.json", state: .inMemory, log: log)
		try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
	}

	func sheet(_ current: AgentGitHubIdentity? = nil, saved: @escaping (AgentGitHubIdentity?) -> Void = { _ in }) -> GitHubIdentitySheetModel {
		GitHubIdentitySheetModel(agent: "Delta", running: false, current: current, store: store) { identity in
			saved(identity)
			return nil
		}
	}

	func secretFile(mode: Int) throws -> String {
		let file = directory.appending(path: "secret-\(UUID())")
		try "ghp_secret\n".write(to: file, atomically: true, encoding: .utf8)
		try FileManager.default.setAttributes([.posixPermissions: mode], ofItemAtPath: file.path)
		return file.path
	}

	@Test func theStepsBuildTheIdentityAndOnlyAWholeOneCanBeSaved() {
		let model = sheet()
		#expect(model.kind == .you && model.identity == nil && model.canSave, "acting as you needs nothing")
		model.kind = .token
		#expect(!model.canSave, "a token needs to say where it is")
		model.home = .file
		model.path = "  ~/keys/token  "
		#expect(model.identity == .token(secret: .file(path: "~/keys/token")))
		model.kind = .app
		#expect(model.identity == nil && !model.canSave, "an App needs its ID too")
		#expect((model.secretStep, model.checkStep) == (3, 4), "the App's ID is a step of its own")
		model.appID = "not a number"
		#expect(model.identity == nil)
		model.appID = "1182044"
		#expect(model.identity == .app(appId: 1_182_044, secret: .file(path: "~/keys/token")))
		model.home = .keychain
		model.keychainService = "devora-github"
		model.keychainAccount = "Delta"
		#expect(model.identity == .app(appId: 1_182_044, secret: .keychain(service: "devora-github", account: "Delta")))
	}

	@Test func itStartsFromTheIdentityTheAgentHasAndSaysWhenRemovingItLeavesDevorasItem() {
		let held = sheet(.app(appId: 7, secret: .keychain(service: "devora-github", account: "Delta")))
		#expect(held.kind == .app && held.appID == "7" && held.home == .keychain && held.keychainAccount == "Delta")
		#expect(held.startedInDevorasKeychainItem)
		let file = sheet(.token(secret: .file(path: "~/t")))
		#expect(file.kind == .token && file.home == .file && file.path == "~/t" && !file.startedInDevorasKeychainItem)
	}

	@Test func saveRefusesASecretTheCoreCantReadWithItsReasonAndSavesOneItCan() async throws {
		var saved: [AgentGitHubIdentity?] = []
		var closed = false
		let model = sheet { saved.append($0) }
		model.close = { closed = true }
		model.kind = .token
		model.home = .file
		model.path = try secretFile(mode: 0o644)
		await model.save()
		#expect(model.refused?.contains("chmod 600") == true, "\(model.refused ?? "nothing")")
		#expect(saved.isEmpty && !closed)
		model.path = try secretFile(mode: 0o600)
		#expect(model.refused == nil, "a change makes the refusal stale")
		await model.save()
		#expect(saved == [.token(secret: .file(path: model.path))])
		#expect(closed)
	}

	@Test func removingTheIdentitySavesNoneWithoutCheckingAnything() async {
		var saved: [AgentGitHubIdentity?] = [.token(secret: .file(path: "unused"))]
		let model = sheet(.token(secret: .file(path: "/nowhere/at/all"))) { saved = [$0] }
		model.kind = .you
		await model.save()
		#expect(saved == [nil])
	}
}
