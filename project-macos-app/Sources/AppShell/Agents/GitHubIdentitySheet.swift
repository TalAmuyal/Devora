import AppKit
import CoreBindings
import Store
import SwiftUI

/// The keychain items pasted secrets went into (`store_github_secret`, each a new account) that no agent uses yet. Whoever
/// opens the GitHub identity sheet owns one: the New Agent dialog for as long as it is open, an agent's chat for each
/// sheet. An item an agent comes to use is kept (`keep`); every other one goes when its owner is done (`release`), so a
/// paste the user gave up leaves nothing behind, and the item in force stays until the identity changes.
@MainActor
final class PastedGitHubSecrets {
	/// Removes the item of an account; the store's `removeGitHubSecret`.
	private let remove: (String) async -> Void
	private(set) var accounts: Set<String> = []

	init(remove: @escaping (String) async -> Void) {
		self.remove = remove
	}

	convenience init(store: Store) {
		self.init(remove: { await store.removeGitHubSecret(account: $0) })
	}

	func add(_ account: String) { accounts.insert(account) }

	/// The item `identity` uses, if it is one of these, is an agent's now, and stays.
	func keep(_ identity: AgentGitHubIdentity?) {
		if case .keychain(GitHubIdentitySheetModel.devorasService, let account)? = identity.map(\.secret) {
			accounts.remove(account)
		}
	}

	/// Removes every item no agent uses. The removal runs on its own, so it also runs from a teardown.
	func release() {
		let unused = accounts
		accounts = []
		guard !unused.isEmpty else { return }
		Task { [remove] in
			for account in unused { await remove(account) }
		}
	}
}

extension AgentGitHubIdentity {
	var secret: AgentSecret {
		switch self {
		case .token(let secret), .app(_, let secret): secret
		}
	}
}

/// The GitHub identity sheet (`devora-agent-space`'s `github_identity`): who the agent acts as on GitHub, set by the user
/// only, from the New Agent dialog (for the agent to be created) or an agent's More menu.
///
/// Every rule is the core's: Save refuses an identity whose secret can't be read, with the core's reason
/// (`check_github_secret`, asking GitHub nothing); Check asks GitHub as the identity (`check_github_identity`). A pasted
/// secret goes straight to a keychain item of its own (`store_github_secret`), which its opener's `PastedGitHubSecrets`
/// holds until an agent uses it: the secure field is cleared once it is stored, and only the item's reference is kept, in
/// the sheet and in what it saves.
@MainActor
@Observable
final class GitHubIdentitySheetModel: Identifiable {
	enum Kind: String, CaseIterable, Identifiable {
		case you, token, app
		var id: String { rawValue }
	}

	enum Home: String, CaseIterable, Identifiable {
		case file, keychain
		var id: String { rawValue }
	}

	enum Checked: Equatable {
		case checking
		case actsAs(String)
		case refused(String)
	}

	let id = UUID()
	/// The agent's name: what a pasted secret's keychain account starts with, and what the sheet's heading names.
	let agent: String
	/// Whether the agent is running, whose pushes take a new identity only from its next launch.
	let running: Bool
	var kind: Kind { didSet { if kind != oldValue { forget() } } }
	var appID = "" { didSet { if appID != oldValue { forget() } } }
	var home: Home { didSet { if home != oldValue { forget() } } }
	var path = "" { didSet { if path != oldValue { forget() } } }
	/// The keychain item the secret is in: one the sheet stored, or one the user names.
	var keychainService = "" { didSet { if keychainService != oldValue { forget() } } }
	var keychainAccount = "" { didSet { if keychainAccount != oldValue { forget() } } }
	/// What is being pasted, until it is stored; never kept past that.
	var pasting = ""
	/// The repository an App's Check also checks its installation for, optional.
	var repo = ""
	private(set) var checked: Checked?
	/// Which Check is the latest: one still answering when the sheet changed has nothing to say about it.
	@ObservationIgnored private var checking = 0
	/// Why Save was refused.
	private(set) var refused: String?
	private(set) var saving = false
	/// What a paste couldn't store, under the field.
	private(set) var pasteRefused: String?
	/// Whether the identity it started with is in a keychain item Devora made, which removing it leaves in place.
	let startedInDevorasKeychainItem: Bool

	@ObservationIgnored let store: Store
	/// Where a pasted secret's item is recorded, for its opener to keep or remove.
	@ObservationIgnored let pasted: PastedGitHubSecrets
	/// Saves the identity (nil: as the user); why not, when it was refused.
	@ObservationIgnored let onSave: (AgentGitHubIdentity?) async -> String?
	@ObservationIgnored var close: () -> Void = {}

	init(
		agent: String, running: Bool, current: AgentGitHubIdentity?, store: Store, pasted: PastedGitHubSecrets,
		onSave: @escaping (AgentGitHubIdentity?) async -> String?
	) {
		self.agent = agent
		self.running = running
		self.store = store
		self.pasted = pasted
		self.onSave = onSave
		var secret: AgentSecret?
		switch current {
		case nil: kind = .you
		case .token(let held):
			kind = .token
			secret = held
		case .app(let id, let held):
			kind = .app
			appID = String(id)
			secret = held
		}
		switch secret {
		case .keychain(let service, let account):
			home = .keychain
			keychainService = service
			keychainAccount = account
		case .file(let held):
			home = .file
			path = held
		case nil:
			home = .keychain
		}
		if case .keychain(let service, _) = secret {
			startedInDevorasKeychainItem = service == GitHubIdentitySheetModel.devorasService
		} else {
			startedInDevorasKeychainItem = false
		}
	}

	/// The keychain service a pasted secret goes under (the core's `GITHUB_SECRET_SERVICE`).
	static let devorasService = "devora-github"

	/// Where the secret is, once enough of it is given.
	var secret: AgentSecret? {
		switch home {
		case .file:
			let path = path.trimmingCharacters(in: .whitespaces)
			return path.isEmpty ? nil : .file(path: path)
		case .keychain:
			let (service, account) = (
				keychainService.trimmingCharacters(in: .whitespaces), keychainAccount.trimmingCharacters(in: .whitespaces))
			return service.isEmpty || account.isEmpty ? nil : .keychain(service: service, account: account)
		}
	}

	/// The identity as the sheet stands; nil for "You". Incomplete is `.none` in `canSave`.
	var identity: AgentGitHubIdentity? {
		switch kind {
		case .you: return nil
		case .token: return secret.map { .token(secret: $0) }
		case .app:
			guard let id = UInt64(appID.trimmingCharacters(in: .whitespaces)), let secret else { return nil }
			return .app(appId: id, secret: secret)
		}
	}

	/// An identity whose secret is still in the paste field can be saved: Save stores it first.
	var canSave: Bool {
		guard !saving else { return false }
		switch kind {
		case .you: return true
		case .token: return identity != nil || (home == .keychain && canPaste)
		case .app: return identity != nil || (home == .keychain && canPaste && UInt64(appID.trimmingCharacters(in: .whitespaces)) != nil)
		}
	}
	var canCheck: Bool { identity != nil && checked != .checking }
	var canPaste: Bool { !pasting.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

	/// The step numbers as drawn: the App's ID is a step of its own.
	var secretStep: Int { kind == .app ? 3 : 2 }
	var checkStep: Int { kind == .app ? 4 : 3 }

	/// Stores what was pasted in a keychain item of its own, then forgets it; false when it couldn't be stored.
	@discardableResult
	func paste() async -> Bool {
		let secret = pasting
		pasting = ""
		guard !secret.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return true }
		switch await store.storeGitHubSecret(agent: agent, secret: secret) {
		case .success(.keychain(let service, let account)):
			pasted.add(account)
			keychainService = service
			keychainAccount = account
			pasteRefused = nil
			return true
		case .success(.file):
			return true
		case .failure(let refusal):
			pasteRefused = refusal.reason
			return false
		}
	}

	func check() async {
		guard let identity else { return }
		checking += 1
		let this = checking
		checked = .checking
		let repo = repo.trimmingCharacters(in: .whitespaces)
		let answer = await store.checkGitHubIdentity(identity, repo: repo.isEmpty ? nil : repo)
		guard this == checking else { return }
		switch answer {
		case .success(let login): checked = .actsAs(login)
		case .failure(let refusal): checked = .refused(refusal.reason)
		}
	}

	/// Saves once the secret reads as the polls will read it; the sheet closes when saved. A paste not yet stored is
	/// stored first, so that Return, which saves, never leaves it behind.
	func save() async {
		guard canSave else { return }
		saving = true
		defer { saving = false }
		if kind != .you, home == .keychain, canPaste, !(await paste()) { return }
		if let secret, kind != .you, let reason = await store.checkGitHubSecret(secret) {
			refused = reason
			return
		}
		if let reason = await onSave(identity) {
			refused = reason
			return
		}
		close()
	}

	func cancel() { close() }

	/// A change makes the last Check and refusal stale, and the answer of one still running.
	private func forget() {
		checking += 1
		checked = nil
		refused = nil
	}

	/// A choice's one-line summary and its guide, worded from what the core does.
	static func summary(of kind: Kind) -> String {
		switch kind {
		case .you: "The agent's gh is your gh."
		case .token: "gh runs with the token."
		case .app: "Devora mints the App's installation token for each repository's owner."
		}
	}

	static func guide(of kind: Kind) -> [String] {
		switch kind {
		case .you:
			[
				"Everything the agent does on GitHub is yours: its gh calls, its pushes, the pull requests it opens and its subscriptions.",
				"What it posts with gh is recorded as its own, so it still hears your comments.",
			]
		case .token:
			[
				"A personal access token (fine-grained or classic) of the account the agent should act as; gh runs with it.",
				"It needs, on the repositories the agent works in: contents and pull requests (read and write), issues (read and write), checks, commit statuses and actions (read).",
				"Pull requests are opened by the token's account; commits stay yours as their author.",
			]
		case .app:
			[
				"The App's ID and its private key: a PEM file you download once from the App's settings page.",
				"Devora mints an installation token for each repository's owner, keeps it in memory for the hour it lasts, and renews it before it expires.",
				"Pull requests are opened by the App (as your-app[bot]); commits stay yours as their author.",
				"The App must be installed on the owner of every repository the agent works in.",
			]
		}
	}

	static func title(of kind: Kind) -> String {
		switch kind {
		case .you: "You"
		case .token: "A personal access token"
		case .app: "A GitHub App"
		}
	}
}

/// The sheet's view, in numbered steps: who the agent acts as (you, a token, or a GitHub App, each with its guide), the
/// App's ID, where the secret is (a file, or a keychain item), and Check. A native sheet is a window of its own, so
/// Return saves and Escape cancels there, past the layer router. The bridge's `POST /test/github-identity` drives the
/// open one, and the state's `githubIdentitySheet` reports it.
struct GitHubIdentitySheet: View {
	@Bindable var model: GitHubIdentitySheetModel

	var body: some View {
		VStack(alignment: .leading, spacing: 14) {
			VStack(alignment: .leading, spacing: 2) {
				Text("GitHub identity").font(.title3.weight(.semibold))
				Text("Who the agent \(model.agent) acts as on GitHub").font(.callout).foregroundStyle(.secondary)
			}
			ScrollView {
				VStack(alignment: .leading, spacing: 14) { steps }
					.padding(.horizontal, 4)
			}
			.scrollBounceBehavior(.basedOnSize)
			footer
		}
		.padding(20)
		.frame(width: 560)
		.frame(minHeight: 320, idealHeight: 700)
		.accessibilityElement(children: .contain)
		.accessibilityIdentifier("github-identity")
	}

	@ViewBuilder private var steps: some View {
		step(1, "Who it acts as") {
			VStack(alignment: .leading, spacing: 8) {
				Picker("Who it acts as", selection: $model.kind) {
					ForEach(GitHubIdentitySheetModel.Kind.allCases) { kind in
						VStack(alignment: .leading, spacing: 1) {
							Text(GitHubIdentitySheetModel.title(of: kind))
							Text(GitHubIdentitySheetModel.summary(of: kind)).font(.caption).foregroundStyle(.secondary)
						}
						.tag(kind)
					}
				}
				.pickerStyle(.radioGroup)
				.labelsHidden()
				.accessibilityIdentifier("github-identity-kind")
				VStack(alignment: .leading, spacing: 4) {
					ForEach(GitHubIdentitySheetModel.guide(of: model.kind), id: \.self) { line in
						HStack(alignment: .top, spacing: 6) {
							Text("•").foregroundStyle(.tertiary)
							Text(line).fixedSize(horizontal: false, vertical: true)
						}
					}
					if model.kind == .you && model.startedInDevorasKeychainItem {
						Text("The keychain item Devora stored for it stays; remove it in Keychain Access if you no longer need it.")
							.fixedSize(horizontal: false, vertical: true)
							.accessibilityIdentifier("github-identity-item-stays")
					}
				}
				.font(.caption).foregroundStyle(.secondary)
				.padding(.leading, 20)
				.accessibilityIdentifier("github-identity-guide")
			}
		}
		if model.kind == .app {
			step(2, "The App's ID") {
				TextField("e.g. 1182044", text: $model.appID)
					.textFieldStyle(.roundedBorder)
					.accessibilityIdentifier("github-identity-app-id")
					.accessibilityLabel("App ID")
			}
		}
		if model.kind != .you {
			step(model.secretStep, model.kind == .app ? "Where the private key is" : "Where the token is") { secretHome }
			step(model.checkStep, "Check it") { check }
		}
	}

	private var secretHome: some View {
		VStack(alignment: .leading, spacing: 8) {
			Picker("Where", selection: $model.home) {
				Text("A file").tag(GitHubIdentitySheetModel.Home.file)
				Text("A keychain item").tag(GitHubIdentitySheetModel.Home.keychain)
			}
			.pickerStyle(.segmented)
			.labelsHidden()
			.frame(maxWidth: 260)
			.accessibilityIdentifier("github-identity-home")
			switch model.home {
			case .file:
				HStack(spacing: 8) {
					TextField("~/keys/agent.pem", text: $model.path)
						.textFieldStyle(.roundedBorder).font(.callout.monospaced())
						.accessibilityIdentifier("github-identity-path")
						.accessibilityLabel("Path")
					Button("Choose…", action: choose).accessibilityIdentifier("github-identity-choose")
				}
				Text("Must be yours and readable by no one else: chmod 600.")
					.font(.caption).foregroundStyle(.secondary)
			case .keychain:
				HStack(spacing: 8) {
					SecureField("Paste the \(model.kind == .app ? "private key" : "token") here", text: $model.pasting)
						.textFieldStyle(.roundedBorder)
						.accessibilityIdentifier("github-identity-paste")
						.accessibilityLabel(model.kind == .app ? "Private key" : "Token")
					Button("Store in Keychain") { Task { await model.paste() } }
						.disabled(!model.canPaste)
						.accessibilityIdentifier("github-identity-store")
				}
				if let refused = model.pasteRefused {
					Label(refused, systemImage: "exclamationmark.triangle").font(.caption).foregroundStyle(.orange)
				}
				HStack(spacing: 8) {
					TextField("service", text: $model.keychainService).textFieldStyle(.roundedBorder)
						.accessibilityIdentifier("github-identity-service")
						.accessibilityLabel("Keychain service")
					TextField("account", text: $model.keychainAccount).textFieldStyle(.roundedBorder)
						.accessibilityIdentifier("github-identity-account")
						.accessibilityLabel("Keychain account")
				}
				.font(.callout.monospaced())
				Text("Pasting stores it in a new item, \(GitHubIdentitySheetModel.devorasService) (\(model.agent)-…), as Save does with what is still pasted; or name an item you already have. Reading one Devora didn't make asks you once, from macOS.")
					.font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
			}
		}
	}

	private var check: some View {
		VStack(alignment: .leading, spacing: 8) {
			if model.kind == .app {
				TextField("owner/name (optional: checks the App is installed there)", text: $model.repo)
					.textFieldStyle(.roundedBorder).font(.callout)
					.accessibilityIdentifier("github-identity-repo")
					.accessibilityLabel("Repository")
			}
			HStack(spacing: 10) {
				Button("Check") { Task { await model.check() } }
					.disabled(!model.canCheck)
					.accessibilityIdentifier("github-identity-check")
				Text("Asks GitHub, as this identity, for the login it is.").font(.caption).foregroundStyle(.secondary)
			}
			switch model.checked {
			case .checking:
				ProgressView().controlSize(.small)
			case .actsAs(let login):
				Label("Acts as \(login)", systemImage: "checkmark.circle.fill").foregroundStyle(.green)
					.accessibilityIdentifier("github-identity-checked")
			case .refused(let reason):
				Label(reason, systemImage: "exclamationmark.triangle.fill").foregroundStyle(.orange)
					.fixedSize(horizontal: false, vertical: true)
					.accessibilityIdentifier("github-identity-checked")
			case nil:
				EmptyView()
			}
		}
	}

	private var footer: some View {
		VStack(alignment: .leading, spacing: 8) {
			if let refused = model.refused {
				Label(refused, systemImage: "exclamationmark.triangle.fill").foregroundStyle(.orange)
					.fixedSize(horizontal: false, vertical: true)
					.accessibilityIdentifier("github-identity-refused")
			}
			Text("The secret, and any token minted from it, never lands in the transcript, a notification, a tool's answer, the agent's database or the log, and the agent can't change its identity through Devora. It runs as you, though, so it could still obtain the token or read the secret itself.")
				.font(.caption).foregroundStyle(.tertiary).fixedSize(horizontal: false, vertical: true)
			if model.running {
				Text("Pushes use it from the agent's next launch.")
					.font(.caption).foregroundStyle(.secondary)
					.accessibilityIdentifier("github-identity-next-launch")
			}
			HStack(spacing: 10) {
				Spacer()
				Button("Cancel", action: model.cancel)
					.keyboardShortcut(.cancelAction)
					.accessibilityIdentifier("github-identity-cancel")
				Button("Save") { Task { await model.save() } }
					.keyboardShortcut(.defaultAction)
					.disabled(!model.canSave)
					.accessibilityIdentifier("github-identity-save")
			}
		}
	}

	private func step<Content: View>(_ number: Int, _ title: String, @ViewBuilder content: () -> Content) -> some View {
		HStack(alignment: .top, spacing: 10) {
			Text("\(number)")
				.font(.caption.weight(.bold)).foregroundStyle(.secondary)
				.frame(width: 18, height: 18)
				.background(.quaternary, in: .circle)
				.accessibilityHidden(true)
			VStack(alignment: .leading, spacing: 6) {
				Text(title).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
				content()
			}
		}
	}

	private func choose() {
		let panel = NSOpenPanel()
		panel.canChooseDirectories = false
		panel.allowsMultipleSelection = false
		panel.showsHiddenFiles = true
		if panel.runModal() == .OK, let url = panel.url {
			model.path = (url.path as NSString).abbreviatingWithTildeInPath
		}
	}
}

/// What an agent's GitHub identity is, in a line: "Acts as you", or the kind and where its secret is.
enum GitHubIdentitySummary {
	static func text(_ identity: AgentGitHubIdentity?) -> String {
		switch identity {
		case nil: "Acts as you"
		case .token(let secret): "A token, \(place(secret))"
		case .app(let id, let secret): "GitHub App \(id), \(place(secret))"
		}
	}

	private static func place(_ secret: AgentSecret) -> String {
		switch secret {
		case .file(let path): "from \(path)"
		case .keychain(let service, let account): "from the keychain (\(service), \(account))"
		}
	}
}
