import AppKit
import CoreBindings
import Foundation
import Layers
import Network
import WebKit
import SwiftUI
import TranscriptKit
import Store
import TerminalKit

/// The acceptance tests' way into the app, as Ember's test harness is: a loopback HTTP server, started only when `DEVORA_TEST_MODE=1`.
///
/// It dispatches the store's commands and reads back the store's state and the terminals' text; its routes are `respond`'s cases.
/// A 409 means what a route acts on isn't there, is disabled, or isn't ready yet, so that callers poll.
@MainActor
final class TestBridge {
	static var isEnabled: Bool { ProcessInfo.processInfo.environment["DEVORA_TEST_MODE"] == "1" }
	/// What the app copied in a test run, which the state reports as `copied`, in place of the user's clipboard.
	static let pasteboard = RecordingPasteboard()

	/// Keeps the bridge alive for the rest of the process.
	private static var running: TestBridge?

	private let store: Store
	private let terminals: Terminals
	private let surfaces: Surfaces
	private let appearance: AppAppearance
	private let listener: NWListener

	/// Starts the bridge, unless it is running, and prints its port to stderr, where the harness reads it, as Ember does.
	static func start(store: Store, terminals: Terminals, surfaces: Surfaces, appearance: AppAppearance) {
		guard running == nil else { return }
		do {
			let bridge = try TestBridge(store: store, terminals: terminals, surfaces: surfaces, appearance: appearance)
			running = bridge
			bridge.listen()
		} catch {
			NSLog("test bridge: failed to start: %@", String(describing: error))
		}
	}

	private init(store: Store, terminals: Terminals, surfaces: Surfaces, appearance: AppAppearance) throws {
		self.store = store
		self.terminals = terminals
		self.surfaces = surfaces
		self.appearance = appearance
		let parameters = NWParameters.tcp
		parameters.requiredLocalEndpoint = .hostPort(host: .ipv4(.loopback), port: .any)
		listener = try NWListener(using: parameters)
	}

	private func listen() {
		listener.stateUpdateHandler = { [listener] state in
			switch state {
			case .ready:
				if let port = listener.port?.rawValue {
					FileHandle.standardError.write(Data("Devora test harness on port \(port)\n".utf8))
				}
			case .failed(let error):
				NSLog("test bridge: %@", String(describing: error))
			default:
				break
			}
		}
		listener.newConnectionHandler = { [self] connection in
			connection.start(queue: .main)
			HTTPExchange(connection: connection).receive { request in await self.respond(to: request) }
		}
		listener.start(queue: .main)
	}

	private func respond(to request: HTTPRequest) async -> HTTPResponse {
		do {
			switch (request.method, request.path) {
			case ("GET", "/test/state"):
				return .init(status: 200, body: state())
			case ("GET", "/test/guide"):
				guard let model = surfaces.userGuide, let view = model.webView else { throw BridgeError(status: 409, "guide web view is not ready") }
				let text = try await view.evaluateJavaScript("document.body?.textContent ?? ''")
				let background = try await view.evaluateJavaScript("document.body ? getComputedStyle(document.body).backgroundColor : ''")
				return .init(status: 200, body: ["text": text as? String ?? "", "background": background as? String ?? "", "error": model.error ?? NSNull()])
			case ("GET", "/test/preview"):
				guard let id = request.query["pane"].flatMap(UInt64.init), let view = surfaces.previewModels[id]?.webView else { throw BridgeError(status: 409, "preview web view is not ready") }
				let rendered = try await view.evaluateJavaScript("""
					(() => { const svg = document.querySelector('.mermaid-diagram svg'); const shape = svg?.querySelector('.node rect, rect.basic, .node polygon, .node path'); return { heading: document.querySelector('h1')?.textContent ?? '', mermaid: svg?.textContent ?? '', fill: shape ? getComputedStyle(shape).fill : '', scriptRan: document.body?.dataset.scriptRan ?? '', fileStyle: getComputedStyle(document.body).getPropertyValue('--file-loaded').trim(), images: Array.from(document.images).map(i => ({ complete: i.complete, width: i.naturalWidth })) }; })()
					""")
				var observation = rendered as? [String: Any] ?? [:]
				observation["htmlSandbox"] = !view.configuration.websiteDataStore.isPersistent
					&& !view.configuration.defaultWebpagePreferences.allowsContentJavaScript
					&& view.configuration.urlSchemeHandler(forURLScheme: "devora-renderer") == nil
				observation["url"] = view.url?.absoluteString ?? ""
				return .init(status: 200, body: observation)
			case ("POST", "/test/preview/action"):
				let body = try request.json()
				let pane = try uint64(body, "pane")
				guard let view = surfaces.previewModels[pane]?.webView else { throw BridgeError(status: 409, "preview web view is not ready") }
				let actions = ["link": "document.getElementById('remote-link').click()", "popup": "document.getElementById('popup-link').click()", "file": "document.getElementById('file-link').click()", "renderer": "document.getElementById('renderer-link').click()", "form": "document.getElementById('remote-form').requestSubmit()"]
				guard let action = body["action"] as? String, let script = actions[action] else { throw BridgeError(status: 400, "unknown preview action") }
				_ = try await view.evaluateJavaScript(script)
				return .init(status: 200, body: [:])
			case ("POST", "/test/preview/close"):
				let body = try request.json()
				let pane = try uint64(body, "pane")
				guard let tab = store.app.window.tabs.first(where: { $0.previews.contains(where: { $0.id == pane }) }) else { throw BridgeError(status: 404, "preview not found") }
				await store.dispatch(.closePreview(tab: tab.id, pane: pane)).value
				surfaces.router.focusActiveTab()
				return .init(status: 200, body: [:])
			case ("POST", "/test/dispatch"):
				try await dispatch(request.json())
				return .init(status: 200, body: [:])
			case ("POST", "/test/quit"):
				// The app may exit before the response is out, so the harness waits for the exit instead.
				// `interrupt` quits as "Interrupt and quit" does, without waiting for agents still working (the teardown's quit).
				let interrupt = (try? request.json())?["interrupt"] as? Bool == true
				// AppKit doesn't quit while a window has a sheet up (the inbox's Manage sheet), so a scenario that ends with one
				// open closes it first, as the user would, and quits once it has gone.
				surfaces.userInbox?.subscriptions.done()
				Task {
					for _ in 0..<100 where NSApp.windows.contains(where: { $0.attachedSheet != nil }) {
						try? await Task.sleep(for: .milliseconds(50))
					}
					interrupt ? AppTermination.interruptAndQuit() : NSApp.terminate(nil)
				}
				return .init(status: 200, body: [:])
			case ("GET", "/test/terminal/text"):
				let session = try terminal(request.query["tab"].flatMap { UInt64($0) })
				return .init(status: 200, body: ["text": session.allText() ?? ""])
			case ("POST", "/test/terminal/type"):
				let body = try request.json()
				let session = try terminal((body["tab"] as? NSNumber)?.uint64Value)
				guard let line = body["line"] as? String else { throw BridgeError(status: 400, "missing line") }
				session.typeLine(line)
				return .init(status: 200, body: [:])
			case ("POST", "/test/key"):
				return .init(status: 200, body: ["consumed": try press(request.json())])
			case ("POST", "/test/palette"):
				try paletteAction(request.json())
				return .init(status: 200, body: [:])
			case ("POST", "/test/quick-open"):
				try quickOpenAction(request.json())
				return .init(status: 200, body: [:])
			case ("POST", "/test/repurpose"):
				try repurposeAction(request.json())
				return .init(status: 200, body: [:])
			case ("POST", "/test/hub"):
				try hubAction(request.json())
				return .init(status: 200, body: [:])
			case ("GET", "/test/agent-chat"):
				guard let tab = store.app.window.activeTab, let panel = surfaces.agentPanels[tab] else { throw BridgeError(status: 409, "agent chat is not ready") }
				guard let transcript = panel.transcript else { throw BridgeError(status: 409, "agent chat is not ready") }
				// `dom` keeps the name the scenarios read from the web transcript's page.
				var observation: [String: Any] = ["dom": transcript.observation(), "draft": panel.chat.draft, "canSend": panel.chat.canSend]
				// The items the chat holds, shown or not ("Turn completed" isn't a row).
				observation["items"] = panel.chat.items.count
				observation["showsSystem"] = panel.chat.showsSystem
				observation["phase"] = panel.chat.chat.map { String(describing: $0.phase) } ?? "opening"
				observation["context"] = panel.chat.chat?.context.map {
					[
						"used": String($0.usedTokens), "window": String($0.windowTokens), "threshold": $0.thresholdPercent,
						"defaultThreshold": $0.defaultThresholdPercent, "compaction": String(describing: $0.compaction),
					] as [String: Any]
				} ?? NSNull()
				let compaction = panel.contextPresentation
				observation["contextPopover"] = [
					"compactTitle": compaction.compactTitle, "compactEnabled": compaction.compactAction != .none,
					"compactsAt": compaction.compactsAt, "thresholdEnabled": compaction.unavailableReason == nil,
					"thresholdNote": compaction.unavailableReason ?? compaction.thresholdNote,
				] as [String: Any]
				observation["enterSends"] = panel.chat.composerSettings.enterSends
				observation["globallyPaused"] = panel.chat.globallyPaused
				observation["globallyHeld"] = panel.chat.pauseState?.globallyHeld ?? false
				observation["running"] = panel.chat.chat?.turnRunning ?? false
				observation["agentTurn"] = panel.chat.chat?.agentTurn ?? false
				let actions = AgentWidgetBar.actions(
					turnRunning: panel.chat.chat?.turnRunning ?? false, agentTurn: panel.chat.chat?.agentTurn ?? false)
				observation["actions"] = ["stop": actions.stop, "send": actions.send, "canSend": panel.chat.canSend]
				// The spinner's line under the transcript: the step's name and its start, or none without a turn.
				observation["turnStatus"] = panel.chat.chat?.step.map {
					["step": AgentTurnStatus.label($0.activity), "sinceMs": String($0.sinceMs)] as [String: Any]
				} ?? NSNull()
				let model = panel.modelPresentation
				observation["modelWidget"] = [
					"label": model.label, "grayed": model.grayed, "mismatch": model.mismatch, "tooltip": model.tooltip,
					"glyphTooltip": model.glyphTooltip ?? NSNull(),
				] as [String: Any]
				// The Plan widget and its popover, as they read now; null while hidden.
				observation["planWidget"] = panel.chat.chat.map { AgentPlanPresentation(plan: $0.plan, now: .now) }
					.flatMap { $0.shown ? $0 : nil }.map { plan in
						[
							"text": plan.text, "tint": String(describing: plan.tint),
							"subscription": plan.plan.subscription ?? NSNull(),
							"windows": plan.windows.map { ["label": $0.label, "percent": $0.percent.map { Int($0) as Any } ?? NSNull()] },
							"overage": plan.overage ?? NSNull(), "note": plan.note ?? NSNull(),
							"spend": plan.spend.map {
								[
									"agentToday": $0.agentToday, "agentMonth": $0.agentMonth, "agentsToday": $0.agentsToday,
									"agentsMonth": $0.agentsMonth, "basis": $0.basis,
								] as [String: Any]
							} ?? NSNull(),
						] as [String: Any]
					} ?? NSNull()
				let pause = panel.pausePresentation
				observation["pauseWidget"] = [
					"label": pause.label, "tooltip": pause.tooltip,
					"enabled": pause.action != .none, "keepPaused": pause.keepPaused, "keptPaused": pause.keptPaused,
				] as [String: Any]
				observation["anchor"] = panel.chat.anchor.map { String($0.sequence) as Any } ?? NSNull()
				observation["githubIdentity"] = GitHubIdentitySummary.text(panel.githubIdentity)
				observation["questions"] = panel.chat.chat?.questions.count ?? 0
				// The inbox widget: its label and what it says needs attention, as the core words the agent's summary; null while hidden.
				observation["copied"] = TestBridge.pasteboard.copied
				observation["inboxWidget"] = panel.inbox?.summary.flatMap { summary in
					(try? inboxWidgetLabel(summary: summary)).flatMap { $0 }.map { label in
						["label": label, "attention": ((try? inboxAttentionLabel(summary: summary)) ?? nil) ?? NSNull()] as [String: Any]
					}
				} ?? NSNull()
				observation["error"] = panel.chat.error.map { $0 as Any } ?? NSNull()
				// What the chat's failure line says, beside its Retry: a failed launch, or a failed call of the chat's own.
				observation["failure"] = (panel.chat.chat?.error ?? panel.chat.error).map { $0 as Any } ?? NSNull()
				// The agent's Claude Code command as the core says it: what it's set to, what its CLI still runs when that's
				// another (the restart line), its profile's, and what a failed resume can revert to (the failure line's choices).
				observation["command"] = panel.chat.chat?.command.map { command in
					[
						"setTo": command.setTo, "runs": command.runs ?? NSNull(), "profile": command.profile,
						"resumeFailedFrom": command.resumeFailedFrom ?? NSNull(),
					] as [String: Any]
				} ?? NSNull()
				// The instructions line: whether a change waits for the agent's next session, and why a render failed.
				observation["instructions"] = panel.chat.chat.map { chat in
					[
						"pending": chat.instructions.pending, "failure": chat.instructions.failure ?? NSNull(),
						"missing": chat.instructions.missing.map(\.name),
					] as [String: Any]
				} ?? NSNull()
				return .init(status: 200, body: observation)
			case ("POST", "/test/agent-chat"):
				guard let tab = store.app.window.activeTab, let panel = surfaces.agentPanels[tab] else { throw BridgeError(status: 409, "agent chat is not open") }
				let body = try request.json()
				switch body["action"] as? String {
				case "draft": panel.chat.draft = body["text"] as? String ?? ""; panel.chat.flushDraft()
				case "send": await panel.chat.send()
				case "stop": await panel.chat.stop()
				case "pause": panel.chat.pause()
				// What the Widget Bar's Messages only switch does, inverted: `value` is whether the chat shows its system messages.
				case "showSystem":
					guard let show = body["value"] as? Bool else { throw BridgeError(status: 400, "missing show value") }
					panel.chat.setShowsSystem(show)
				case "keepPaused":
					guard let keep = body["value"] as? Bool else { throw BridgeError(status: 400, "missing Keep paused value") }
					await panel.chat.setKeepPaused(keep)
				// What the context popover's Compact Now and threshold slider (and its Reset) do, refused while they're disabled.
				case "compactNow":
					guard panel.contextPresentation.compactAction != .none else { throw BridgeError(status: 409, "Compact Now is disabled") }
					await panel.chat.compactNow()
				// What the context popover's Ask Session Refresh does, refused while it's disabled.
				case "askSessionRefresh":
					guard panel.contextPresentation.unavailableReason == nil else { throw BridgeError(status: 409, "Ask Session Refresh is disabled") }
					await panel.chat.askSessionRefresh()
				case "compactThreshold":
					guard panel.contextPresentation.unavailableReason == nil else { throw BridgeError(status: 409, "the threshold slider is disabled") }
					await panel.chat.setCompactThreshold((body["value"] as? Int).map(UInt8.init))
				case "retry": await panel.chat.retry()
				// What the command card's Apply does: the answer says why the core refused it, as the card shows it, or, for a
				// command that doesn't offer the agent's model, the models it does (`offered`, their values in the card's order)
				// and those that keep the agent's effort.
				case "setCommand":
					switch await panel.chat.setCommand(body["text"] as? String ?? "") {
					case .applied: return .init(status: 200, body: ["refused": NSNull()])
					case .refused(let reason): return .init(status: 200, body: ["refused": reason])
					case .modelNotOffered(let models):
						return .init(status: 200, body: [
							"refused": NSNull(), "model": models.model, "effort": models.effort ?? NSNull(),
							"offered": models.offered.rows(for: .agentModel).map(\.completion),
							"keepsEffort": models.keepsEffort.sorted(),
						])
					}
				// The card's Switch (or Switch and Restart) after such an answer: `text` the command, `model` the one picked.
				case "switchCommand":
					let refused = await panel.chat.switchCommand(body["text"] as? String ?? "", model: body["model"] as? String ?? "")
					return .init(status: 200, body: ["refused": refused ?? NSNull()])
				// The More menu's GitHub identity…, which opens the sheet.
				case "githubIdentity": panel.editGitHubIdentity()
				// What the inbox popover shows once it has read the inbox: each subscription and each queued notification.
				case "inbox":
					guard let inbox = panel.inbox else { throw BridgeError(status: 409, "the agent has no inbox") }
					await inbox.load()
					guard let read = inbox.inbox, let wording = inbox.wording(at: AgentInboxModel.wallClock()) else {
						throw BridgeError(status: 409, "the inbox couldn't be read")
					}
					let subscriptions = read.subscriptions.enumerated().map { index, subscription in
						[
							"id": subscription.id, "subject": subscription.subject, "watches": subscription.watches,
							"health": "\(subscription.health)".components(separatedBy: "(").first ?? "", "status": wording.statuses[safe: index] ?? "",
						] as [String: Any]
					}
					return .init(status: 200, body: ["subscriptions": subscriptions, "queued": read.queued.map { ["subject": $0.subject, "line": $0.line] }])
				// The popover's Remove, then the form's Remove, with the message typed into it.
				case "removeSubscription":
					guard let inbox = panel.inbox, let id = body["id"] as? Int else { throw BridgeError(status: 400, "missing subscription id") }
					await inbox.load()
					guard let subscription = inbox.inbox?.subscriptions.first(where: { $0.id == Int64(id) }) else {
						throw BridgeError(status: 409, "no subscription #\(id)")
					}
					inbox.startRemoving(subscription)
					inbox.message = body["text"] as? String ?? ""
					await inbox.confirmRemoval()
				// The popover's drop button on the queued notification that says `text`.
				case "dropQueued":
					guard let inbox = panel.inbox else { throw BridgeError(status: 409, "the agent has no inbox") }
					await inbox.load()
					guard let queued = inbox.inbox?.queued.first(where: { $0.line == body["text"] as? String }) else {
						throw BridgeError(status: 409, "no queued notification says \(body["text"] ?? "")")
					}
					await inbox.drop(queued)
				// The restart line's Restart Now, and the failure line's Revert and (confirmed) Clear conversation.
				case "restart": await panel.chat.restart()
				case "revertCommand": await panel.chat.revertCommand()
				case "clearConversation": await panel.chat.clearConversation()
				case "toggleThinking": panel.transcript?.toggleFirst(.thinking)
				case "toggleTool": panel.transcript?.toggleFirst(.tool)
				case "scrollTop": panel.transcript?.scrollToTop()
				default: throw BridgeError(status: 400, "unknown chat action")
				}
				return .init(status: 200, body: [:])
			// What macOS would say of the Mac (`MacSystemMonitor`, which a test run doesn't start): online, and attended.
			case ("POST", "/test/system-state"):
				let body = try request.json()
				guard let online = body["online"] as? Bool else { throw BridgeError(status: 400, "missing online") }
				try setSystemState(state: SystemState(online: online, attended: body["attended"] as? Bool ?? true, awake: body["awake"] as? Bool ?? true))
				return .init(status: 200, body: [:])
			// A notification for an agent, as a source in the core would queue it; the agent needs no tab.
			case ("POST", "/test/agent-notify"):
				let body = try request.json()
				guard let name = body["name"] as? String, let subject = body["subject"] as? String, let line = body["line"] as? String
				else { throw BridgeError(status: 400, "a notification needs a name, a subject and a line") }
				guard await store.notifyAgent(name, subject: subject, line: line, pointer: body["pointer"] as? String)
				else { throw BridgeError(status: 409, "the core refused the notification") }
				return .init(status: 200, body: [:])
			// The user inbox, every profile's conversations not archived, newest first, each with its messages.
			case ("GET", "/test/user-inbox"):
				return .init(status: 200, body: try await userInboxState())
			// What the user does in the inbox (`userInboxAction`).
			case ("POST", "/test/user-inbox"):
				return .init(status: 200, body: try await userInboxAction(request.json()))
			case ("POST", "/test/hub-agents"):
				try hubAgentsAction(request.json())
				return .init(status: 200, body: [:])
			case ("POST", "/test/github-identity"):
				return .init(status: 200, body: try await githubIdentityAction(request.json()))
			case ("POST", "/test/prompt-sections"):
				try promptSectionsAction(request.json())
				return .init(status: 200, body: [:])
			case ("POST", "/test/new-agent"):
				try newAgentAction(request.json())
				return .init(status: 200, body: [:])
			case ("POST", "/test/dialog"):
				try dialogButton(request.json())
				return .init(status: 200, body: [:])
			case ("POST", "/test/pause-progress"):
				try pauseProgressAction(request.json())
				return .init(status: 200, body: [:])
			case ("POST", "/test/window/close"):
				// As the main window's close button does; the window may close, and the app quit, before this answers.
				guard let window = NSApp.windows.first(where: { $0.isVisible && $0.contentView != nil && !($0 is LittleDevWindow) }) else {
					throw BridgeError(status: 409, "no window")
				}
				window.performClose(nil)
				return .init(status: 200, body: [:])
			case ("POST", "/test/new-task"):
				try newTaskAction(request.json())
				return .init(status: 200, body: [:])
			case ("POST", "/test/add-repo"):
				try addRepoAction(request.json())
				return .init(status: 200, body: [:])
			case ("POST", "/test/clone-repo"):
				try cloneRepoAction(request.json())
				return .init(status: 200, body: [:])
			case ("POST", "/test/profile-form"):
				try profileFormAction(request.json())
				return .init(status: 200, body: [:])
			case ("POST", "/test/settings"):
				let body = try request.json()
				try settingsAction(body)
				// A write the action queued has landed, and its scope has read its settings again, before the step goes on: a
				// check that follows could otherwise pass before the write had even run.
				if !["selectRow", "type"].contains(body["action"] as? String ?? ""), let settings = surfaces.settings {
					await settings.scope?.settled()
					await settings.appScope?.settled()
				}
				return .init(status: 200, body: [:])
			case ("POST", "/test/layers/clear"):
				// Teardown, as Ember's `__test.layers.clear()`: it closes even the first-run welcome, which refuses `q` and Escape.
				surfaces.windowStack.clear()
				surfaces.littleDev.closeAll()
				surfaces.router.focusActiveTab()
				return .init(status: 200, body: [:])
			case ("POST", "/test/progress"):
				try progressAction(request.json())
				return .init(status: 200, body: [:])
			case ("POST", "/test/terminal/focus"):
				let body = try request.json()
				try terminal((body["tab"] as? NSNumber)?.uint64Value).focus()
				return .init(status: 200, body: [:])
			case ("POST", "/test/snapshot"):
				guard let path = try request.json()["path"] as? String else { throw BridgeError(status: 400, "missing path") }
				await Snapshot.captureWindow(to: path, store: store)
				return .init(status: 200, body: [:])
			case ("POST", "/test/errors/scrape"):
				return .init(status: 200, body: ["errors": store.scrapeErrors()])
			default:
				return .init(status: 404, body: ["error": "no route \(request.method) \(request.path)"])
			}
		} catch let error as BridgeError {
			return .init(status: error.status, body: ["error": error.message])
		} catch {
			return .init(status: 500, body: ["error": String(describing: error)])
		}
	}

	private func paletteAction(_ body: [String: Any]) throws {
		switch body["action"] as? String {
		case "shiftShift":
			let now = ProcessInfo.processInfo.systemUptime
			for (offset, flags): (Double, KeyModifiers) in [(0, .shift), (0.05, []), (0.1, .shift), (0.15, [])] {
				surfaces.shortcuts.handleFlags(keyCode: KeyCode.leftShift, modifiers: flags, at: now + offset)
			}
		case "filter":
			guard let palette = surfaces.palette, let value = body["value"] as? String else { throw BridgeError(status: 409, "palette or value missing") }
			palette.filter = value
		case "blur":
			guard let palette = surfaces.palette else { throw BridgeError(status: 409, "palette is not open") }
			palette.fieldFocused = false
			surfaces.router.clearFocus()
		default: throw BridgeError(status: 400, "unknown palette action")
		}
	}

	/// Types a query into Quick Open as its field does; its keys go through `/test/key`.
	private func quickOpenAction(_ body: [String: Any]) throws {
		guard let model = surfaces.quickOpen else { throw BridgeError(status: 409, "Quick Open is not open") }
		switch body["action"] as? String {
		case "query":
			guard let value = body["value"] as? String else { throw BridgeError(status: 400, "missing value") }
			model.query = value
		default: throw BridgeError(status: 400, "unknown Quick Open action")
		}
	}

	private func repurposeAction(_ body: [String: Any]) throws {
		guard let dialog = surfaces.repurposeDialog else { throw BridgeError(status: 409, "repurpose dialog is not open") }
		switch body["action"] as? String {
		case "title":
			guard let value = body["value"] as? String else { throw BridgeError(status: 400, "missing title") }
			dialog.title = value
		case "confirm": dialog.confirm()
		case "cancel": dialog.close()
		default: throw BridgeError(status: 400, "unknown repurpose action")
		}
	}

	private func dispatch(_ body: [String: Any]) async throws {
		let command: Command
		switch body["command"] as? String {
		case "setGlobalPaused":
			guard let paused = body["paused"] as? Bool else { throw BridgeError(status: 400, "missing paused boolean") }
			command = .setGlobalPaused(paused)
		case "openShell": command = .openShell
		case "openWorkspace":
			let id = body["id"] as? String
			guard let workspace = store.workspaces.first(where: { $0.id == id }) else {
				throw BridgeError(status: 404, "no workspace \(id ?? "nil") in the selected profile")
			}
			command = .openWorkspace(workspace)
		case "activateTab": command = .activateTab(id: try uint64(body, "id"))
		case "closeTab": command = .closeTab(id: try uint64(body, "id"))
		case "resizePreview": command = .resizePreview(tab: try uint64(body, "tab"), pane: try uint64(body, "pane"), width: UInt32(clamping: try uint64(body, "width")))
		case "startFresh": command = .startFresh
		case "dismissError": command = .dismissError(id: try uint64(body, "id"))
		default:
			throw BridgeError(status: 400, "unknown command \(String(describing: body["command"]))")
		}
		await store.dispatch(command).value
	}

	private func uint64(_ body: [String: Any], _ key: String) throws -> UInt64 {
		guard let value = (body[key] as? NSNumber)?.uint64Value else { throw BridgeError(status: 400, "missing \(key)") }
		return value
	}

	/// The terminal of the tab with this id (the active tab by default); a 409 until the tab has one, so that callers poll.
	private func terminal(_ id: UInt64?) throws -> TerminalSession {
		let window = store.app.window
		guard let id = id ?? window.activeTab, let tab = window.tabs.first(where: { $0.id == id }) else {
			throw BridgeError(status: 404, "no tab \(id.map(String.init) ?? "is active")")
		}
		guard let session = terminals.session(for: tab) else { throw BridgeError(status: 409, "tab \(id) has no terminal yet") }
		return session
	}

	/// Presses a key in the window: a key-down event enters the router as AppKit's would, and, unless it is consumed, goes on to the window, which dispatches it to its first responder; returns whether the router consumed it.
	/// It skips the event monitor's plumbing and the menu's key equivalents, which the XCUITests cover.
	private func press(_ body: [String: Any]) throws -> Bool {
		guard let name = body["key"] as? String, let key = TestKey(name) else {
			throw BridgeError(status: 400, "unknown key \(String(describing: body["key"]))")
		}
		var modifiers: KeyModifiers = []
		for modifier in body["modifiers"] as? [String] ?? [] {
			switch modifier {
			case "shift": modifiers.insert(.shift)
			case "control": modifiers.insert(.control)
			case "option": modifiers.insert(.option)
			case "command": modifiers.insert(.command)
			default: throw BridgeError(status: 400, "unknown modifier \(modifier)")
			}
		}
		guard let window = NSApp.windows.first(where: { $0.isVisible && $0.contentView != nil }) else {
			throw BridgeError(status: 409, "no window")
		}
		let event = try key.event(modifiers: modifiers, window: window)
		let consumed = surfaces.router.handle(KeyPress(event))
		if !consumed { window.sendEvent(event) }
		return consumed
	}

	/// Clicks what the open hub draws, as its buttons do: an action on the focused workspace, the Settings button, a dropdown's trigger, or a row of the open dropdown (by its label; a disabled one is a 409).
	private func hubAction(_ body: [String: Any]) throws {
		guard let hub = surfaces.hub else { throw BridgeError(status: 409, "the Workspace Hub isn't open") }
		switch body["action"] as? String {
		case "removeTask", "delete":
			guard let workspace = hub.workspaces.focused else { throw BridgeError(status: 409, "no workspace is focused") }
			let removes = body["action"] as? String == "removeTask"
			guard workspace.active == removes else {
				throw BridgeError(status: 409, "\(workspace.id) has no \(removes ? "Remove Task" : "Delete") button")
			}
			if removes { hub.workspaces.removeTask(workspace) } else { hub.workspaces.deleteWorkspace(workspace) }
		case "newTask":
			hub.workspaces.newTask(nil)
		case "duplicate", "addRepo":
			guard let workspace = hub.workspaces.focused, workspace.active else { throw BridgeError(status: 409, "no active workspace is focused") }
			if body["action"] as? String == "duplicate" { hub.workspaces.newTask(workspace) } else { hub.workspaces.addRepo(workspace) }
		case "settings":
			guard !hub.store.profiles.isEmpty else { throw BridgeError(status: 409, "the hub has no Settings button without a profile") }
			hub.openSettings(.list)
		case "toggleMenu":
			guard let menu = (body["menu"] as? String).flatMap(HubMenu.init) else { throw BridgeError(status: 400, "unknown menu") }
			hub.toggleMenu(menu)
		case "menuItem":
			guard let menu = hub.openMenu else { throw BridgeError(status: 409, "no dropdown is open") }
			let label = body["label"] as? String
			guard let item = hub.menuItems(menu).first(where: { $0.kind != .separator && $0.label == label }) else {
				throw BridgeError(status: 404, "no row \(label ?? "nil") in the \(menu.rawValue) dropdown")
			}
			guard item.enabled else { throw BridgeError(status: 409, "\(item.label) is disabled") }
			hub.closeMenu()
			item.select()
		default:
			throw BridgeError(status: 400, "unknown hub action \(String(describing: body["action"]))")
		}
	}

	/// Clicks one of the open confirmation dialog's buttons.
	private func dialogButton(_ body: [String: Any]) throws {
		guard let dialog = surfaces.dialog else { throw BridgeError(status: 409, "no confirmation dialog is open") }
		switch body["button"] as? String {
		case "confirm": dialog.confirm()
		case "cancel": dialog.cancel()
		default: throw BridgeError(status: 400, "unknown button \(String(describing: body["button"]))")
		}
	}

	/// Clicks the toolbar's pause status (`open`), or what its popover draws: a button (by its title), or an agent's Show (by its name).
	private func pauseProgressAction(_ body: [String: Any]) throws {
		switch body["action"] as? String {
		case "open":
			guard store.pauseIndicator != nil || surfaces.shutdownProblems != nil else { throw BridgeError(status: 409, "the toolbar shows no pause status") }
			surfaces.showPauseStatus()
			return
		case "hide":
			// As Escape or a click elsewhere does.
			surfaces.hidePauseProgress()
			return
		default: break
		}
		guard let progress = surfaces.pauseProgress else { throw BridgeError(status: 409, "no pause progress is open") }
		switch body["action"] as? String {
		case "press":
			guard let action = progress.actions.first(where: { $0.title == body["title"] as? String }) else {
				throw BridgeError(status: 404, "no button \(String(describing: body["title"]))")
			}
			action.run()
		case "show":
			guard let agent = store.runningAgents.running.first(where: { $0.name == body["name"] as? String }), let tab = agent.tab else {
				throw BridgeError(status: 404, "no running agent with a tab named \(String(describing: body["name"]))")
			}
			surfaces.showAgent(tab: tab)
		default: throw BridgeError(status: 400, "unknown action \(String(describing: body["action"]))")
		}
	}

	private func pauseProgressState() -> Any {
		guard let progress = surfaces.pauseProgress else { return NSNull() }
		let mode: String
		var problems: [String] = []
		switch progress.mode {
		case .pausing: mode = "pausing"
		case .quitting: mode = "quitting"
		case .problems(let shown):
			mode = "problems"
			problems = shown
		}
		return [
			"mode": mode,
			"buttons": progress.actions.map(\.title),
			"problems": problems,
		] as [String: Any]
	}

	private func runningAgentsState() -> Any {
		[
			"total": store.runningAgents.total,
			"running": store.runningAgents.running.map {
				["name": $0.name, "tab": $0.tab.map { NSNumber(value: $0) } ?? NSNull(), "activity": "\($0.activity)"] as [String: Any]
			},
		] as [String: Any]
	}

	/// Clicks what the open New Task dialog draws: a repo's row (by its name), or one of its buttons.
	private func newTaskAction(_ body: [String: Any]) throws {
		guard let dialog = surfaces.newTask else { throw BridgeError(status: 409, "the New Task dialog isn't open") }
		switch body["action"] as? String {
		case "toggleRepo":
			let name = body["name"] as? String
			guard let repo = dialog.picker.visible.first(where: { $0.name == name }) else {
				throw BridgeError(status: 404, "no repo \(name ?? "nil") in the New Task dialog's list")
			}
			dialog.picker.click(repo)
		case "create": dialog.create()
		case "cloneRepo": dialog.cloneRepo()
		default: throw BridgeError(status: 400, "unknown New Task action \(String(describing: body["action"]))")
		}
	}

	/// Clicks what the open Add Repo dialog draws: a repo's row (by its name), or one of its buttons, the progress's included (`progressAction`: Cancel, or Close once the add has failed).
	private func addRepoAction(_ body: [String: Any]) throws {
		guard let dialog = surfaces.addRepo else { throw BridgeError(status: 409, "the Add Repo dialog isn't open") }
		switch body["action"] as? String {
		case "selectRepo":
			let name = body["name"] as? String
			guard let repo = dialog.picker.visible.first(where: { $0.name == name }) else {
				throw BridgeError(status: 404, "no repo \(name ?? "nil") in the Add Repo dialog's list")
			}
			dialog.picker.click(repo)
		case "submit": dialog.submit()
		case "progressAction":
			guard let operation = dialog.operation else { throw BridgeError(status: 409, "the add hasn't started") }
			operation.closeOrCancel()
		default: throw BridgeError(status: 400, "unknown Add Repo action \(String(describing: body["action"]))")
		}
	}

	/// Fills in the open Clone Repo dialog's URL, as typing it does (`setUrl` with a `value`), or clicks its Clone button.
	private func cloneRepoAction(_ body: [String: Any]) throws {
		guard let dialog = surfaces.cloneRepo else { throw BridgeError(status: 409, "the Clone Repo dialog isn't open") }
		switch body["action"] as? String {
		case "setUrl":
			guard let value = body["value"] as? String else { throw BridgeError(status: 400, "missing value") }
			dialog.url = value
		case "submit": dialog.submit()
		default: throw BridgeError(status: 400, "unknown Clone Repo action \(String(describing: body["action"]))")
		}
	}

	private static func operationState(_ operation: RepoOperationPhase?) -> Any {
		guard let operation else { return NSNull() }
		return [
			"title": operation.title,
			"steps": operation.run.progress.steps.map { ["label": $0.label, "state": "\($0.state)"] },
			"failure": operation.failure ?? NSNull(),
			"action": operation.action,
		] as [String: Any]
	}

	private func addRepoState() -> Any {
		guard let dialog = surfaces.addRepo else { return NSNull() }
		let selected = dialog.selectedRepo
		return [
			"workspacePath": dialog.target.workspacePath,
			"filter": dialog.picker.filter,
			"postfix": dialog.postfix,
			"focus": "\(dialog.focus)",
			"repos": dialog.picker.visible.map { ["name": $0.name, "selected": $0 == selected] },
			"progress": Self.operationState(dialog.operation),
		] as [String: Any]
	}

	private func cloneRepoState() -> Any {
		guard let dialog = surfaces.cloneRepo else { return NSNull() }
		return [
			"url": dialog.url,
			"hint": dialog.hint ?? NSNull(),
			"focus": "\(dialog.focus)",
			"progress": Self.operationState(dialog.operation),
		] as [String: Any]
	}

	/// The open profile form: the Settings Hub's New Profile row's, or else the first-run welcome's.
	private var profileForm: ProfileFormModel? {
		surfaces.settings?.form ?? surfaces.hub?.welcome
	}

	/// Clicks what the open Settings Hub draws: a master row (`selectRow` by its label), a section (`selectSection` by its name), a button of the selected profile's detail (`profileButton` by its label: "Set Active", "Clone Repo" or "Delete", shown in General), or a settings card's control on the focused row's scope:
	/// a segment (`selectSegment` with a `key` and the segment's `label`), typing into a revealed input (`type` with a `key` and a `value`), Enter in it (`commit`), or its Save button (`save`, a 409 while it is hidden).
	private func settingsAction(_ body: [String: Any]) throws {
		guard let settings = surfaces.settings else { throw BridgeError(status: 409, "the Settings Hub isn't open") }
		let action = body["action"] as? String
		switch action {
		case "selectRow":
			let label = body["label"] as? String
			guard let row = settings.rows.first(where: { Self.label(of: $0) == label }) else {
				throw BridgeError(status: 404, "no row \(label ?? "nil") in the Settings Hub")
			}
			settings.select(row)
			return
		case "selectSection":
			guard let section = SettingsSection(rawValue: body["label"] as? String ?? ""), settings.sections.contains(section) else {
				throw BridgeError(status: 404, "no section \(body["label"] ?? "nil") in the Settings Hub")
			}
			settings.select(section)
			return
		case "profileButton":
			guard case .profile(let profile) = settings.focusedRow else {
				throw BridgeError(status: 409, "no profile's buttons are shown")
			}
			switch body["label"] as? String {
			case "Clone Repo" where settings.section == .repos: settings.cloneRepo(into: profile)
			case "Delete" where settings.section == .deleteProfile: settings.delete(profile)
			default: throw BridgeError(status: 404, "no profile button \(body["label"] ?? "nil")")
			}
			return
		default:
			break
		}
		guard let scope = settings.scope, scope.settings != nil else {
			throw BridgeError(status: 409, "the focused row's settings aren't loaded")
		}
		let key = body["key"] as? String
		if action == "modelEntry" {
			try modelEntryAction(body, scope: scope)
			return
		}
		if action == "knowledgeBase" {
			try knowledgeBaseAction(body, scope: scope)
			return
		}
		if key == "asana-token" {
			guard scope.usesAsana, let token = scope.asana else { throw BridgeError(status: 404, "the Asana token row isn't shown") }
			switch action {
			case "type":
				guard let value = body["value"] as? String else { throw BridgeError(status: 400, "missing value") }
				token.draft = value
			case "save", "commit":
				guard token.canSave else { throw BridgeError(status: 409, "the token has no value to save") }
				token.saveToken()
			case "clear":
				guard token.isSet == true else { throw BridgeError(status: 409, "the token isn't set") }
				token.clearToken()
			default: throw BridgeError(status: 400, "unknown token action")
			}
			return
		}
		if let key, ["command", "opus-model", "sonnet-model", "haiku-model", "effort", "default-model", "permission-mode"].contains(key) {
			guard let claude = scope.claude, claude.settings != nil, let choices = claude.choices else { throw BridgeError(status: 409, "Claude settings aren't loaded") }
			let label = body["label"] as? String
			switch action {
			case "selectSegment":
				guard let label else { throw BridgeError(status: 400, "missing segment label") }
				if key == "effort" {
					guard (["Default", "None"] + choices.effortLevels).contains(label) else { throw BridgeError(status: 404, "no effort segment \(label)") }
					claude.selectEffort(label)
				} else if key == "default-model" {
					guard ["On", "Off"].contains(label) else { throw BridgeError(status: 404, "no default-model segment \(label)") }
					claude.setDefaultModel(label == "On")
				} else {
					guard let mode = ClaudeMode.allCases.first(where: { $0.label == label }) else { throw BridgeError(status: 404, "no Claude segment \(label)") }
					claude.select(mode, key: key)
				}
			case "type", "commit", "save", "suggest":
				guard key != "effort", key != "default-model", claude.mode(key) == .custom else { throw BridgeError(status: 409, "the Claude input isn't shown") }
				if action == "type" {
					guard let value = body["value"] as? String else { throw BridgeError(status: 400, "missing value") }
					claude.edit(key, value)
				} else {
					if action == "save", !claude.showsSave(key) { throw BridgeError(status: 409, "the Claude Save button isn't shown") }
					if action == "suggest" {
						let suggestions = key == "permission-mode" ? choices.permissionModeSuggestions : []
						guard let label, suggestions.contains(label) else { throw BridgeError(status: 404, "no matching suggestion") }
						claude.edit(key, label)
					}
					claude.commit(key)
				}
			default: throw BridgeError(status: 400, "unknown Claude setting action")
			}
			return
		}
		if ["selectSegment", "type", "save", "commit"].contains(action ?? ""),
			let key, key.hasPrefix("agent."),
			let field = AgentSettingsField.all.first(where: { "agent.\($0.key)" == key })
		{
			guard let agent = scope.agent, agent.settings != nil else { throw BridgeError(status: 409, "Agent settings aren't loaded") }
			switch action {
			case "selectSegment":
				guard let mode = TextMode.allCases.first(where: { $0.label == body["label"] as? String }) else {
					throw BridgeError(status: 400, "unknown Agent setting segment")
				}
				if agent.mode(field.key) != mode { agent.select(mode, key: field.key) }
			case "type":
				guard agent.mode(field.key) == .set, let value = body["value"] as? String else { throw BridgeError(status: 409, "Agent input isn't shown") }
				agent.edit(field.key, value)
			case "save", "commit":
				guard agent.mode(field.key) == .set, agent.showsSave(field) else { throw BridgeError(status: 409, "Agent setting has no Save button") }
				agent.commit(field.key)
			default: throw BridgeError(status: 400, "unknown Agent field action")
			}
			return
		}
		if ["addAgentInput", "saveAgentInput", "defaultAgentInput"].contains(action ?? "") {
			guard let agent = scope.agent, agent.settings != nil, let key else { throw BridgeError(status: 409, "Agent inputs aren't loaded") }
			if action == "addAgentInput" {
				guard agent.settings?.inputsCleared == false, !agent.savingInputs.contains("$new") else { throw BridgeError(status: 409, "Agent input addition isn't available") }
				agent.newInput = .init(key: key, value: body["value"] as? String ?? "")
				agent.addInput()
			} else {
				guard let entry = agent.settings?.inputs.first(where: { $0.key == key }), !agent.savingInputs.contains(key) else { throw BridgeError(status: 404, "Agent input isn't shown") }
				if action == "defaultAgentInput" {
					guard entry.stored != nil else { throw BridgeError(status: 409, "Agent input already inherits") }
					agent.defaultInput(entry)
				} else {
					if let newKey = body["newKey"] as? String, newKey != key, entry.stored == nil { throw BridgeError(status: 409, "An inherited key cannot be renamed") }
					agent.editInput(entry, key: body["newKey"] as? String, value: body["value"] as? String)
					agent.saveInput(entry)
				}
			}
			return
		}
		guard let card = ConfigCard.all.first(where: { $0.fields.contains { $0.key == key } }),
			let field = card.fields.first(where: { $0.key == key }),
			let scope = settings.scope(for: card), scope.settings != nil, scope.isVisible(field)
		else {
			throw BridgeError(status: 404, "no setting \(key ?? "nil") is shown")
		}
		let label = body["label"] as? String
		let noSegment = BridgeError(status: 404, "\(field.key) has no segment \(label ?? "nil")")
		switch (action, field.kind) {
		case ("selectSegment", .text):
			guard let mode = TextMode.allCases.first(where: { $0.label == label }) else { throw noSegment }
			if mode != scope.textMode(field.key) { scope.selectTextMode(mode, for: field.key) }
		case ("selectSegment", .bool):
			guard let choice = BoolChoice.allCases.first(where: { $0.label == label }) else { throw noSegment }
			if choice != scope.boolChoice(field.key) { scope.selectBool(choice, for: field.key) }
		case ("selectSegment", .choice(let options)):
			guard let option = options.first(where: { $0.label == label }) else { throw noSegment }
			if option != scope.chosenOption(options, for: field.key) { scope.selectOption(option, for: field.key) }
		case ("type", .text):
			guard scope.textMode(field.key) == .set else { throw BridgeError(status: 409, "\(field.key) has no input") }
			guard let value = body["value"] as? String else { throw BridgeError(status: 400, "missing value") }
			scope.edit(field.key, to: value)
		case ("commit", .text(_, let whitespace)), ("save", .text(_, let whitespace)):
			guard scope.textMode(field.key) == .set else { throw BridgeError(status: 409, "\(field.key) has no input") }
			if action == "save", !scope.showsSave(field.key, whitespace: whitespace) {
				throw BridgeError(status: 409, "\(field.key) has no Save button")
			}
			scope.commit(field.key, whitespace: whitespace)
		default:
			throw BridgeError(status: 400, "unknown settings action \(action ?? "nil") for \(field.key)")
		}
	}

	private static func label(of row: SettingsRow) -> String {
		switch row {
		case .userDefaults: "User Defaults"
		case .profile(let profile): profile.name
		case .newProfile: "New Profile…"
		}
	}

	/// A click or typing in the Models card or its sheet (`do`), each refused where the control isn't there or is disabled.
	private func modelEntryAction(_ body: [String: Any], scope: ConfigSettingsModel) throws {
		guard let models = scope.models, case .entries = models.listing else {
			throw BridgeError(status: 409, "the Models card has no list to edit")
		}
		let value = body["value"] as? String ?? ""
		let step = body["do"] as? String
		let fields: [String: ModelEntryField] = ["id": .id, "name": .name, "family": .family, "version": .version]
		func sheet() throws {
			if models.editor == nil { throw BridgeError(status: 409, "the model's sheet isn't open") }
		}
		switch step {
		case "add":
			models.add()
		case "select", "edit":
			guard let id = body["id"] as? String, models.entries.contains(where: { $0.entry.id == id }) else {
				throw BridgeError(status: 404, "the model isn't listed")
			}
			models.selectedID = id
			if step == "edit" { models.editSelected() }
		case "remove":
			guard models.canRemove else { throw BridgeError(status: 409, "Remove is disabled") }
			models.removeSelected()
		case "type":
			try sheet()
			guard let field = fields[body["field"] as? String ?? ""] else { throw BridgeError(status: 400, "unknown model field") }
			models.type(value, into: field)
		case "addAnswersAs":
			try sheet()
			models.addAnswersAs()
			models.typeAnswersAs(value, at: (models.editor?.draft.answersAs.count ?? 1) - 1)
		case "save":
			try sheet()
			guard models.canSave else { throw BridgeError(status: 409, "Save is disabled") }
			models.save()
		case "cancel":
			try sheet()
			models.cancel()
		default:
			throw BridgeError(status: 400, "unknown model entry action \(step ?? "nil")")
		}
	}

	/// A click or typing in the Knowledge Bases card or its sheet (`do`); a folder is chosen by its path, as the picker would answer.
	private func knowledgeBaseAction(_ body: [String: Any], scope: ConfigSettingsModel) throws {
		guard let bases = scope.bases, let listed = bases.bases else {
			throw BridgeError(status: 409, "the Knowledge Bases card isn't loaded")
		}
		let value = body["value"] as? String ?? ""
		let step = body["do"] as? String
		func sheet() throws {
			if bases.editor == nil { throw BridgeError(status: 409, "the knowledge base's sheet isn't open") }
		}
		switch step {
		case "add":
			bases.add()
		case "select", "edit":
			guard let row = listed.first(where: { KnowledgeBasesModel.name($0.base.location) == value }) else {
				throw BridgeError(status: 404, "the knowledge base isn't listed")
			}
			bases.selectedID = KnowledgeBasesModel.id(row.base.location)
			if step == "edit" { bases.editSelected() }
		case "remove":
			guard bases.selected != nil else { throw BridgeError(status: 409, "Remove is disabled") }
			bases.removeSelected()
		case "kind":
			try sheet()
			guard let kind = KnowledgeBasesModel.Kind(rawValue: value) else { throw BridgeError(status: 400, "unknown kind") }
			bases.choose(kind: kind)
		case "repo":
			try sheet()
			guard bases.repos.contains(value) else { throw BridgeError(status: 404, "the repo isn't offered") }
			bases.choose(repo: value)
		case "folder":
			try sheet()
			bases.choose(folder: value)
		case "purpose":
			try sheet()
			bases.type(purpose: value)
		case "contribute":
			try sheet()
			bases.type(contribute: value)
		case "save":
			try sheet()
			guard bases.canSave else { throw BridgeError(status: 409, "Save is disabled") }
			bases.save()
		case "cancel":
			try sheet()
			bases.cancel()
		default:
			throw BridgeError(status: 400, "unknown knowledge base action \(step ?? "nil")")
		}
	}

	/// The Knowledge Bases card as it's drawn: its rows, the selected one, and the open sheet.
	private func knowledgeBasesState(_ bases: KnowledgeBasesModel) -> [String: Any] {
		var state: [String: Any] = [
			"selected": bases.selected.map { KnowledgeBasesModel.name($0.base.location) } ?? NSNull(),
			"rows": (bases.bases ?? []).map { listed -> [String: Any] in
				[
					"base": KnowledgeBasesModel.name(listed.base.location), "purpose": listed.base.purpose,
					"contribute": listed.base.contribute, "missing": listed.missing.map { $0 as Any } ?? NSNull(),
				]
			},
			"editor": NSNull(),
		]
		if let editor = bases.editor {
			let refusal = { (field: KnowledgeBaseField) -> Any in bases.refusal(field) ?? NSNull() }
			let refusals: [String: Any] = [
				"location": refusal(.location), "purpose": refusal(.purpose), "contribute": refusal(.contribute),
			]
			let shown: [String: Any] = [
				"title": editor.title, "kind": editor.kind.rawValue, "repo": editor.repo, "folder": editor.folder,
				"purpose": editor.purpose, "contribute": editor.contribute, "canSave": bases.canSave,
				"failure": editor.failure.map { $0 as Any } ?? NSNull(), "refusals": refusals,
			]
			state["editor"] = shown
		}
		return state
	}

	/// The Models card as it's drawn: its list or why it can't be read, the selected row, and the open sheet.
	private func modelEntriesState(_ models: ModelEntriesModel) -> [String: Any] {
		var state: [String: Any] = ["selected": models.selectedID ?? NSNull(), "canRemove": models.canRemove, "editor": NSNull()]
		switch models.listing {
		case .loading:
			state["listing"] = "loading"
		case .unreadable(let message):
			state["listing"] = "unreadable"
			state["message"] = message
		case .entries(let entries):
			state["listing"] = "entries"
			state["entries"] = entries.map { listed in
				[
					"id": listed.entry.id, "name": listed.entry.name, "family": listed.entry.family, "version": listed.entry.version,
					"answersAs": listed.entry.answersAs, "from": models.sourceLabel(listed.source),
				] as [String: Any]
			}
		}
		if let editor = models.editor {
			state["editor"] = [
				"title": editor.title, "id": editor.draft.id, "name": editor.draft.name, "family": editor.draft.family,
				"version": editor.draft.version, "answersAs": editor.draft.answersAs, "canSave": models.canSave,
				"savesTo": models.savesTo, "failure": editor.failure ?? NSNull(),
				"refusals": [
					"id": models.refusal(.id) ?? NSNull(), "name": models.refusal(.name) ?? NSNull(),
					"family": models.refusal(.family) ?? NSNull(), "version": models.refusal(.version) ?? NSNull(),
				] as [String: Any],
				"suggestedIDs": models.suggestedIDs.map(\.completion),
			] as [String: Any]
		}
		return state
	}

	/// The open Settings Hub: its rows, the focused one's detail, and the settings of its scope as the cards show them.
	private func settingsState() -> Any {
		guard let settings = surfaces.settings else { return NSNull() }
		let focused = settings.focusedRow
		var detail: Any = NSNull()
		if case .profile(let profile) = focused {
			detail = [
				"name": profile.name,
				"path": profile.path,
				"active": settings.isActive(profile),
				"repos": settings.repos[profile.path].map { $0.map { ["name": $0.name, "source": $0.source, "path": $0.path] } } ?? NSNull(),
			] as [String: Any]
		}
		return [
			"loaded": settings.loaded,
			"section": settings.section.rawValue,
			"rows": settings.rows.map { row -> [String: Any] in
				var state: [String: Any] = ["label": Self.label(of: row), "focused": row.id == focused.id]
				switch row {
				case .userDefaults: state["kind"] = "userDefaults"
				case .newProfile: state["kind"] = "newProfile"
				case .profile(let profile):
					state["kind"] = "profile"
					state["active"] = settings.isActive(profile)
				}
				return state
			},
			"focused": Self.label(of: focused),
			"detail": detail,
			"scope": settings.scope.map { scopeState($0, in: settings) } ?? NSNull(),
		] as [String: Any]
	}

	/// The settings of a scope as the cards show them: each shown field's segment, its input while revealed, its Save button and its inherited hint.
	private func scopeState(_ scope: ConfigSettingsModel, in settings: SettingsHubModel) -> Any {
		var state: [String: Any] = ["profilePath": scope.profilePath ?? NSNull(), "loaded": scope.settings != nil]
		guard scope.settings != nil else { return state }
		let shownFields = ConfigCard.all.flatMap { card -> [(ConfigSettingsModel, ConfigField)] in
			guard let scope = settings.scope(for: card), scope.settings != nil else { return [] }
			return card.fields.filter(scope.isVisible).map { (scope, $0) }
		}
		state["fields"] = shownFields.map { scope, field -> [String: Any] in
			var shown: [String: Any] = ["key": field.key, "hint": scope.inheritedHint(field) ?? NSNull()]
			switch field.kind {
			case .text(_, let whitespace):
				let mode = scope.textMode(field.key)
				shown["segment"] = mode.label
				shown["input"] = mode == .set ? scope.inputText(field.key) : NSNull()
				shown["showsSave"] = mode == .set && scope.showsSave(field.key, whitespace: whitespace)
			case .bool:
				shown["segment"] = scope.boolChoice(field.key).label
			case .choice(let options):
				shown["segment"] = scope.chosenOption(options, for: field.key)?.label ?? NSNull()
			}
			return shown
		}
		if let models = scope.models { state["models"] = modelEntriesState(models) }
		if let bases = scope.bases { state["knowledgeBases"] = knowledgeBasesState(bases) }
		if let agent = scope.agent, let settings = agent.settings {
			let fields = AgentSettingsField.all.map { field -> [String: Any] in
				let mode = agent.mode(field.key)
				return [
					"key": "agent.\(field.key)", "segment": mode.label,
					"input": mode == .set ? agent.input(field.key) : NSNull(),
					"showsSave": mode == .set && agent.showsSave(field),
					"hint": agent.entry(field.key).map { agent.hint($0) } ?? NSNull(),
					"note": field.key == "compact-threshold" ? agent.thresholdNote ?? NSNull() : NSNull(),
				]
			}
			state["fields"] = (state["fields"] as? [[String: Any]] ?? []) + fields
			let previewText: String?
			let previewError: String?
			switch agent.preview {
			case .text(let text):
				previewText = text
				previewError = nil
			case .failure(let reason):
				previewText = nil
				previewError = reason
			case nil:
				previewText = nil
				previewError = nil
			}
			state["agent"] = [
				"loaded": true, "inputsCleared": settings.inputsCleared,
				"savingInputs": agent.savingInputs.sorted(),
				"canPreview": agent.canPreview, "previewText": previewText ?? NSNull(),
				"previewError": previewError ?? NSNull(),
				"inputs": settings.inputs.map { entry in
					["key": entry.key, "inputKey": agent.inputDraft(entry).key,
					 "value": agent.inputDraft(entry).value, "stored": entry.stored != nil,
					 "hint": agent.hint(entry)] as [String: Any]
				},
			] as [String: Any]
		}
		if let claude = scope.claude {
			state["claude"] = [
				"loaded": claude.settings != nil && claude.choices != nil,
				"effort": claude.effort,
				"effortLevels": Array((claude.choices?.effortLevels ?? []).reversed()),
				"defaultModelOn": claude.defaultModelOn,
				"fields": ["command", "opus-model", "sonnet-model", "haiku-model", "permission-mode"].map { key -> [String: Any] in
					let mode = claude.mode(key)
					return [
						"key": key, "segment": mode.label, "hint": claude.inheritedHint(key),
						"input": mode == .custom ? claude.input(key) : NSNull(),
						"showsSave": mode == .custom && claude.showsSave(key),
						"suggestions": (key == "permission-mode" ? claude.choices?.permissionModeSuggestions : nil) ?? [],
						"modelSuggestions": key.hasSuffix("-model") ? Self.suggestionsState(claude.suggestions(forTier: key)) : [],
					]
				},
			] as [String: Any]
		}
		if scope.usesAsana, let token = scope.asana {
			state["asana"] = ["isSet": token.isSet ?? NSNull(), "canSave": token.canSave, "hasDraft": !token.draft.isEmpty] as [String: Any]
		}
		return state
	}

	/// Fills in the open profile form's fields, as typing into them does (`setName`, `setPath` with a `value`), or clicks its buttons (`submit`, `cancel`).
	private func profileFormAction(_ body: [String: Any]) throws {
		guard let form = profileForm else { throw BridgeError(status: 409, "no profile form is open") }
		let value = body["value"] as? String
		switch body["action"] as? String {
		case "setName":
			guard let value else { throw BridgeError(status: 400, "missing value") }
			form.typedName = value
		case "setPath":
			guard let value else { throw BridgeError(status: 400, "missing value") }
			form.editPath(value)
		case "submit":
			guard form.canSubmit else { throw BridgeError(status: 409, "the submit button is disabled") }
			form.submit()
		default:
			throw BridgeError(status: 400, "unknown profile form action \(String(describing: body["action"]))")
		}
	}

	private func profileFormState() -> Any {
		guard let form = profileForm else { return NSNull() }
		let status: Any = switch form.status {
		case .new: ["kind": "new"]
		case .existing(let name): ["kind": "existing", "name": name]
		case .invalid(let error): ["kind": "invalid", "error": error]
		case nil: NSNull()
		}
		return [
			"name": form.name,
			"nameLocked": form.isNameLocked,
			"path": form.path,
			"status": status,
			"validating": form.validating,
			"submitLabel": form.submitLabel,
			"canSubmit": form.canSubmit,
			"focus": form.focus.map { "\($0)" } ?? NSNull(),
		] as [String: Any]
	}

	/// Clicks the button of a tab's progress page (the active tab's by default): Cancel while its creation runs, Close once it has failed.
	private func progressAction(_ body: [String: Any]) throws {
		guard let id = (body["tab"] as? NSNumber)?.uint64Value ?? store.app.window.activeTab,
		      surfaces.tabStacks[id]?.find(CreationProgressPage.layerName) != nil
		else { throw BridgeError(status: 409, "the tab has no progress page") }
		CreationPageState(store: store, tab: id).closeOrCancel()
	}

	/// What the Workspace Hub draws of its agents: the agents under the filter, the focused one, and whether this opening has listed them.
	private func hubAgentsState(_ agents: AgentsSection) -> [String: Any] {
		let statuses = agents.statuses()
		return [
			"loaded": agents.loaded,
			"focused": agents.focused?.name ?? NSNull(),
			"items": agents.items.map {
				["name": $0.name, "role": $0.role ?? NSNull(), "error": $0.error ?? NSNull(), "status": statuses[$0.name].map { "\($0)" } ?? NSNull()] as [String: Any]
			},
		]
	}

	/// The user inbox as the core keeps it: the conversations not archived, of every profile, each with its messages;
	/// then what the app shows of it: the toolbar button and, while it's open, the inbox tab.
	private func userInboxState() async throws -> [String: Any] {
		let status = store.userInboxStatus
		var state: [String: Any] = [
			"button": [
				"label": UserInboxButton.label(status), "tooltip": UserInboxButton.tooltip(status),
				"enabled": { if case .unavailable = status { false } else { true } }(),
			] as [String: Any],
			"tab": userInboxTabState() ?? NSNull(),
		]
		if case .unavailable(let reason) = status {
			state["unavailable"] = reason
			state["conversations"] = [] as [Any]
			return state
		}
		let page = UserInboxPage(profile: nil, filter: .inbox, before: nil, limit: 200)
		guard let conversations = await store.userInboxConversations(page) else { throw BridgeError(status: 409, "the user inbox couldn't be read") }
		var listed: [[String: Any]] = []
		for conversation in conversations {
			guard let messages = await store.userInboxThread(conversation.thread) else { throw BridgeError(status: 409, "a conversation couldn't be read") }
			listed.append([
				"thread": conversation.thread,
				"subject": conversation.subject,
				"profile": conversation.profile,
				"unread": conversation.unread,
				"kind": conversation.kind.map { "\($0)" } ?? NSNull(),
				"messages": messages.map { ["sender": $0.sender, "fromUser": $0.senderKind == .user, "body": $0.body] as [String: Any] },
			])
		}
		state["conversations"] = listed
		return state
	}

	/// The inbox tab as it's drawn: its list, the conversation open, the reply bar and the alert; nil while it isn't open.
	private func userInboxTabState() -> [String: Any]? {
		guard let model = surfaces.userInbox else { return nil }
		let alert: Any = switch model.confirming {
		case .conversation: "Delete this conversation?"
		case .archived(let count, let profile): UserInboxView.deleteArchivedTitle(count: count, profile: profile.map(store.userInboxProfileName))
		case nil: NSNull()
		}
		return [
			"active": store.app.window.activeTab.flatMap { id in store.app.window.tabs.first { $0.id == id } }.map {
				if case .userInbox = $0.session.kind { true } else { false }
			} ?? false,
			"filter": "\(model.filter)",
			"rows": model.rows.map {
				[
					"thread": $0.thread, "subject": $0.subject, "unread": $0.unread, "archived": $0.archived,
					"tag": UserInboxKindTag.title($0.kind) ?? NSNull(),
				] as [String: Any]
			},
			"selected": model.selected ?? NSNull(),
			"messages": model.messages.map {
				["sender": $0.sender, "fromUser": $0.senderKind == .user, "body": $0.body, "new": $0.id >= (model.newFrom ?? .max)] as [String: Any]
			},
			"newDivider": model.newFrom != nil,
			// The last scroll the open conversation's view made: to which message (its index), or to the conversation's end,
			// and how many scrolls it has made.
			"scrolled": model.scrolled.map { scrolled in
				[
					"message": model.messages.firstIndex { $0.id == scrolled.request.message } ?? NSNull(),
					"toEnd": scrolled.request.place == .end, "count": scrolled.count,
				] as [String: Any]
			} ?? NSNull(),
			"dividerVisible": model.dividerVisible ?? NSNull(),
			"atStart": model.scrollGeometry.map { $0.offset <= 1 } ?? NSNull(),
			// All of the last message in view, give or take the padding under it: the header's kind tag, which makes it
			// 2 pt taller, can come back just after the user's reply is scrolled to.
			"atEnd": model.scrollGeometry.map { $0.isAtEnd(within: 20) } ?? NSNull(),
			"scrolledMessageTop": model.scrolledMessageTop.map { Double($0) } ?? NSNull(),
			"replyTo": model.replyTo ?? NSNull(),
			"draft": model.draft,
			"replyRefusal": model.replyRefusal ?? NSNull(),
			"alert": alert,
			"deleteArchived": model.filter != .inbox && model.archivedCount > 0,
			"subscriptions": userSubscriptionsState(model),
		]
	}

	/// The user's subscriptions as the tab shows them: the card's count and attention, a subscription conversation's footer,
	/// the Manage sheet (its rows, with their status as worded now, or the form and its refusal) and the removal alert.
	private func userSubscriptionsState(_ inbox: UserInboxModel) -> [String: Any] {
		let model = inbox.subscriptions
		let now = AgentInboxModel.wallClock()
		let statuses = model.inbox.flatMap { try? userSubscriptionsWording(inbox: $0, nowMs: now) }?.statuses ?? []
		let footer = inbox.messages.first { $0.senderKind == .subscription }.flatMap { model.subscription(sentAs: $0.sender) }
		return [
			"count": model.summary.map { Int($0.subscriptions) } ?? NSNull(),
			"attention": model.summary.flatMap { try? inboxAttentionLabel(summary: $0) } ?? NSNull(),
			"footer": footer.map { $0.id } ?? NSNull(),
			"footerNote": footer.flatMap { $0.structured ? UserSubscriptionFooter.structuredNote : nil } ?? NSNull(),
			"managing": model.managing,
			"subscribing": model.subscribing,
			"rows": (model.inbox?.subscriptions ?? []).enumerated().map { index, subscription in
				[
					"id": subscription.id, "subject": subscription.subject, "watches": subscription.watches,
					"status": index < statuses.count ? statuses[index] : "", "health": "\(subscription.health)",
				] as [String: Any]
			},
			"refusal": model.refusal ?? NSNull(),
			"removing": model.removing.map { $0.id } ?? NSNull(),
			"form": [
				"kind": "\(model.form.kind)", "subject": model.form.subject, "profile": model.form.profile ?? NSNull(),
				"canSubscribe": model.canSubscribe,
			] as [String: Any],
		]
	}

	/// Does what the user does in the inbox: `reply` answers in a conversation through the core (`thread`, `text`), and
	/// the rest act through the app: `open` (the toolbar button), and, in the open tab, `select` (`thread`, or null),
	/// `escape`, `filter` (`inbox`, `all`, `archived`), `profile` (a path, or null), `archive`, `unarchive`,
	/// `markUnread`, `markNewFrom` (`message`, its index in the open conversation, oldest first), `delete` and `deleteArchived` (each opening its alert), `confirm` (the alert's Delete), `type`
	/// (`text`, into the reply bar) and `send` (its Send); and the user's subscriptions: `manage` (the card's button),
	/// `startSubscribing`, `subscribeForm` (`fillSubscribeForm`), `subscribe`, `cancelSubscribing`, `removeSubscription`
	/// (`id`, opening the alert), `confirmRemoval` and `doneManaging`.
	private func userInboxAction(_ body: [String: Any]) async throws -> [String: Any] {
		let action = body["action"] as? String
		if action == "reply" {
			guard let thread = body["thread"] as? Int, let text = body["text"] as? String
			else { throw BridgeError(status: 400, "a reply needs a thread and a text") }
			let refused = await store.replyInUserInbox(thread: Int64(thread), body: text)
			return ["refused": refused ?? NSNull()]
		}
		if action == "open" {
			if case .unavailable = store.userInboxStatus { throw BridgeError(status: 409, "the inbox button is disabled") }
			store.dispatch(.openUserInbox)
			return [:]
		}
		guard let model = surfaces.userInbox else { throw BridgeError(status: 409, "the inbox tab isn't open") }
		switch action {
		case "select": await model.select((body["thread"] as? Int).map(Int64.init))
		case "escape": _ = model.escape()
		// As large as the window gets here: a large conversation view is laid out late enough to lose a scroll made too soon.
		case "fillScreen":
			for window in NSApp.windows where window.isVisible && window.styleMask.contains(.titled) {
				if let screen = window.screen { window.setFrame(screen.visibleFrame, display: true) }
			}
		case "filter":
			switch body["filter"] as? String {
			case "inbox": model.filter = .inbox
			case "all": model.filter = .all
			case "archived": model.filter = .archived
			default: throw BridgeError(status: 400, "unknown filter")
			}
		case "profile": model.profile = body["profile"] as? String
		case "archive": await model.setArchived(true)
		case "unarchive": await model.setArchived(false)
		case "markUnread": await model.markRead(false)
		case "markNewFrom":
			guard let index = body["message"] as? Int, model.messages.indices.contains(index)
			else { throw BridgeError(status: 400, "markNewFrom needs a message's index in the conversation") }
			let message = model.messages[index].id
			guard model.canMarkNew(from: message) else { throw BridgeError(status: 409, "Mark \u{201C}New\u{201D} from Here is disabled") }
			await model.markNew(from: message)
		case "delete": model.confirmDelete()
		case "deleteArchived": model.confirmDeleteArchived()
		case "confirm":
			guard let deletion = model.confirming else { throw BridgeError(status: 409, "no alert is open") }
			await model.delete(deletion)
		case "type":
			guard model.replyTo != nil, let text = body["text"] as? String else { throw BridgeError(status: 409, "there's no reply bar") }
			model.draft = text
		case "send":
			guard model.replyTo != nil, model.canSend else { throw BridgeError(status: 409, "Send is disabled") }
			await model.send()
		// The user's subscriptions (`subscriptions` in the tab's state).
		case "manage": await model.subscriptions.manage(profile: model.profile)
		case "startSubscribing": model.subscriptions.startSubscribing()
		case "subscribeForm": try fillSubscribeForm(model.subscriptions, body)
		case "subscribe":
			guard model.subscriptions.canSubscribe else { throw BridgeError(status: 409, "Subscribe is disabled") }
			await model.subscriptions.subscribe()
		case "cancelSubscribing": model.subscriptions.cancelForm()
		case "removeSubscription":
			guard let id = body["id"] as? Int, let subscription = model.subscriptions.inbox?.subscriptions.first(where: { $0.id == Int64(id) })
			else { throw BridgeError(status: 404, "no such subscription") }
			model.subscriptions.removing = subscription
		case "confirmRemoval":
			guard let subscription = model.subscriptions.removing else { throw BridgeError(status: 409, "no removal alert is open") }
			await model.subscriptions.confirmRemoval(of: subscription)
		case "doneManaging": model.subscriptions.done()
		default: throw BridgeError(status: 400, "unknown user inbox action \(String(describing: action))")
		}
		return [:]
	}

	/// Clicks what the Workspace Hub draws while it shows the agents: `newAgent`, or `open` and `delete` on the agent named `name` (which also focuses it).
	private func hubAgentsAction(_ body: [String: Any]) throws {
		guard let hub = surfaces.hub else { throw BridgeError(status: 409, "the Workspace Hub isn't open") }
		guard hub.kind == .agents else { throw BridgeError(status: 409, "the Workspace Hub doesn't show the agents") }
		let agents = hub.agents
		let action = body["action"] as? String
		if action == "newAgent" {
			agents.newAgent()
			return
		}
		guard let space = agents.items.first(where: { $0.name == body["name"] as? String }) else { throw BridgeError(status: 404, "no such agent") }
		agents.select(space)
		switch action {
		case "open": agents.openFocused()
		case "delete": agents.delete(space)
		default: throw BridgeError(status: 400, "unknown hub agents action \(String(describing: action))")
		}
	}

	/// The New Agent dialog's form and its creation's progress.
	/// A model field's suggestions menu, in its order: each row's name, section, ID and what picking it puts in the field.
	private static func suggestionsState(_ rows: [ModelSuggestions.Row]) -> [[String: Any]] {
		rows.map { row in
			["name": row.name, "section": row.section.rawValue, "modelID": row.modelID, "completion": row.completion] as [String: Any]
		}
	}

	private func newAgentState() -> Any {
		guard let dialog = surfaces.newAgent else { return NSNull() }
		return [
			"name": dialog.name,
			"focus": "\(dialog.focus)",
			"keepCodingInstructions": dialog.keepCodingInstructions,
			"model": dialog.model,
			"modelNote": ModelSuggestions.note(for: dialog.model, listedBy: dialog.modelSuggestions),
			"modelSuggestions": Self.suggestionsState(dialog.modelSuggestions?.rows(for: .agentModel, typed: dialog.model) ?? []),
			"effort": dialog.effort ?? NSNull(),
			"effortLevels": dialog.effortLevels,
			"spacePath": dialog.spacePath ?? NSNull(),
			"bases": dialog.basesLine ?? NSNull(),
			"preview": dialog.preview.map { preview -> Any in
				switch preview {
				case .text(let text): ["text": text]
				case .failure(let error): ["error": error]
				}
			} ?? NSNull(),
			"canCreate": dialog.canCreate,
			"githubIdentity": GitHubIdentitySummary.text(dialog.githubIdentity),
			"fields": dialog.fields.map { field in
				let value: Any = field.source == .derived ? field.value.map { $0 as Any } ?? NSNull() : dialog.value(of: field)
				return [
					"key": field.key, "value": value,
					"source": field.source.map { "\($0)" } ?? NSNull(), "saved": dialog.saved.contains(field.key),
				] as [String: Any]
			},
			"repos": dialog.picker.visible.map { ["name": $0.name, "selected": dialog.picker.selected.contains($0.path)] },
			"template": dialog.template.map { ["scope": "\($0.scope)", "name": $0.name] as [String: Any] } ?? NSNull(),
			"templates": dialog.templates.map { ["scope": "\($0.scope)", "name": $0.name] },
			"templateSections": dialog.templateSections.map(\.name),
			"progress": dialog.run.map { run in
				["steps": run.steps, "outcome": run.outcome.map { "\($0)" } ?? NSNull()] as [String: Any]
			} ?? NSNull(),
		] as [String: Any]
	}

	/// Fills in and clicks what the New Agent dialog draws: `setName`, `setModel` and `setField` (with `key`) type a `value`, `setEffort` slides to a `value` (null for Claude Code's default), `toggleRepo` (with `name`), `setTemplate` (with `scope` and `name`), `save` (with `key`), `create` and `cancel`.
	private func newAgentAction(_ body: [String: Any]) throws {
		guard let dialog = surfaces.newAgent else { throw BridgeError(status: 409, "the New Agent dialog isn't open") }
		switch body["action"] as? String {
		case "setName": dialog.name = body["value"] as? String ?? ""
		case "setKeepCodingInstructions": dialog.keepCodingInstructions = body["value"] as? Bool ?? true
		case "setModel": dialog.model = body["value"] as? String ?? ""
		case "setEffort":
			let effort = body["value"] as? String
			guard effort.map(dialog.effortLevels.contains) ?? true else { throw BridgeError(status: 400, "no such effort") }
			dialog.chooseEffort(effort)
		case "setField":
			guard let key = body["key"] as? String else { throw BridgeError(status: 400, "missing key") }
			dialog.edits[key] = body["value"] as? String ?? ""
		case "toggleRepo":
			guard let repo = dialog.picker.repos.first(where: { $0.name == body["name"] as? String }) else { throw BridgeError(status: 404, "no such repo") }
			dialog.picker.toggle(repo)
		case "save":
			guard let field = dialog.editableFields.first(where: { $0.key == body["key"] as? String }) else { throw BridgeError(status: 404, "no such field") }
			dialog.save(field)
		case "setGitHubIdentity":
			guard !dialog.trimmedName.isEmpty else { throw BridgeError(status: 409, "Set… is disabled until there is a name") }
			dialog.editGitHubIdentity()
		case "create":
			guard dialog.canCreate else { throw BridgeError(status: 409, "Create is disabled") }
			dialog.create()
		case "setTemplate":
			guard let template = dialog.templates.first(where: { "\($0.scope)" == body["scope"] as? String && $0.name == body["name"] as? String })
			else { throw BridgeError(status: 404, "no such template") }
			dialog.template = template
		default: throw BridgeError(status: 400, "unknown new agent action \(String(describing: body["action"]))")
		}
	}

	/// The sections editor on screen: the Prompt Sections page's (over the New Agent dialog), or else the Settings Hub's Agent system prompt section's.
	private var shownPromptSections: PromptSectionsModel? {
		if let page = surfaces.promptSections { return page }
		guard let settings = surfaces.settings, settings.section == .agentPrompt else { return nil }
		return settings.promptSections
	}

	/// The sections editor on screen: both inventories, the selection and the editor.
	private func promptSectionsState() -> Any {
		guard let page = shownPromptSections else { return NSNull() }
		let entries = { (sections: [PromptSection]?) -> Any in
			sections.map { $0.map { ["name": $0.name, "size": $0.size ?? 0, "usedBy": $0.usedBy, "problem": $0.problem ?? NSNull()] as [String: Any] } } ?? NSNull()
		}
		return [
			"global": entries(page.global),
			"profile": entries(page.profile),
			"selected": page.selected.map { ["scope": $0.profilePath == nil ? "global" : "profile", "name": $0.name] } ?? NSNull(),
			"draft": page.draft.map { ["name": $0.name, "content": $0.content, "dirty": page.isDirty] as [String: Any] } ?? NSNull(),
			"refusal": page.refusal ?? NSNull(),
		] as [String: Any]
	}

	private func promptSectionsAction(_ body: [String: Any]) throws {
		let scope = body["scope"] as? String == "global" ? nil : store.selectedProfilePath
		if body["action"] as? String == "open" {
			surfaces.openPromptSections(profilePath: store.selectedProfilePath)
			return
		}
		guard let page = shownPromptSections else { throw BridgeError(status: 409, "no sections editor is shown") }
		switch body["action"] as? String {
		case "write": page.add(.write, in: scope)
		case "select":
			guard let name = body["name"] as? String else { throw BridgeError(status: 400, "missing name") }
			page.choose(PromptSectionsModel.Key(profilePath: scope, name: name))
		case "setName": page.draft?.name = body["value"] as? String ?? ""
		case "setContent": page.draft?.content = body["value"] as? String ?? ""
		case "save":
			guard page.isDirty, page.nameRefusal == nil else { throw BridgeError(status: 409, "Save is disabled") }
			page.save()
		case "close": page.requestClose()
		default: throw BridgeError(status: 400, "unknown Prompt Sections action \(String(describing: body["action"]))")
		}
	}

	/// The open GitHub identity sheet: the New Agent dialog's, else the active agent chat's.
	private var githubIdentitySheet: GitHubIdentitySheetModel? {
		if let sheet = surfaces.newAgent?.identitySheet { return sheet }
		guard let tab = store.app.window.activeTab else { return nil }
		return surfaces.agentPanels[tab]?.identitySheet
	}

	private func githubIdentitySheetState() -> Any {
		guard let sheet = githubIdentitySheet else { return NSNull() }
		let checked: Any = switch sheet.checked {
		case .checking: "checking"
		case .actsAs(let login): ["actsAs": login]
		case .refused(let reason): ["refused": reason]
		case nil: NSNull()
		}
		return [
			"agent": sheet.agent, "kind": sheet.kind.rawValue, "appID": sheet.appID, "home": sheet.home.rawValue,
			"path": sheet.path, "service": sheet.keychainService, "account": sheet.keychainAccount,
			// Whether anything pasted is still held: never once it's stored.
			"pasting": !sheet.pasting.isEmpty, "pasteRefused": sheet.pasteRefused ?? NSNull(),
			"guide": GitHubIdentitySheetModel.guide(of: sheet.kind), "itemStays": sheet.kind == .you && sheet.startedInDevorasKeychainItem,
			"nextLaunch": sheet.running, "canSave": sheet.canSave, "canCheck": sheet.canCheck,
			"checked": checked, "refused": sheet.refused ?? NSNull(),
		] as [String: Any]
	}

	/// Fills in and clicks what the GitHub identity sheet draws: `setKind`, `setAppID`, `setHome`, `setPath`, `setRepo` and
	/// `setKeychain` (with `service` and `account`) set a `value`; `paste` types a `value` into the secure field and
	/// stores it; `check` and `save` press their button and answer once done (`save` with why it was refused); `cancel`.
	private func githubIdentityAction(_ body: [String: Any]) async throws -> [String: Any] {
		guard let sheet = githubIdentitySheet else { throw BridgeError(status: 409, "the GitHub identity sheet isn't open") }
		let value = body["value"] as? String ?? ""
		switch body["action"] as? String {
		case "setKind":
			guard let kind = GitHubIdentitySheetModel.Kind(rawValue: value) else { throw BridgeError(status: 400, "no such kind") }
			sheet.kind = kind
		case "setAppID": sheet.appID = value
		case "setHome":
			guard let home = GitHubIdentitySheetModel.Home(rawValue: value) else { throw BridgeError(status: 400, "no such home") }
			sheet.home = home
		case "setPath": sheet.path = value
		case "setRepo": sheet.repo = value
		case "setKeychain":
			sheet.keychainService = body["service"] as? String ?? ""
			sheet.keychainAccount = body["account"] as? String ?? ""
		case "paste":
			sheet.pasting = value
			await sheet.paste()
		case "check":
			guard sheet.canCheck else { throw BridgeError(status: 409, "Check is disabled") }
			await sheet.check()
		case "save":
			guard sheet.canSave else { throw BridgeError(status: 409, "Save is disabled") }
			await sheet.save()
			return ["refused": sheet.refused ?? NSNull()]
		case "cancel": sheet.cancel()
		default: throw BridgeError(status: 400, "unknown GitHub identity action \(String(describing: body["action"]))")
		}
		return [:]
	}

	private func newTaskState() -> Any {
		guard let dialog = surfaces.newTask else { return NSNull() }
		let picker = dialog.picker
		return [
			"heading": dialog.heading,
			"title": dialog.title,
			"filter": picker.filter,
			"focus": "\(dialog.focus)",
			"repos": picker.visible.map { repo in
				["name": repo.name, "selected": picker.selected.contains(repo.path), "active": repo == picker.active]
			},
		] as [String: Any]
	}

	/// A tab's progress page, while it has one.
	private func progressState(of tab: AppTab) -> Any {
		guard surfaces.tabStacks[tab.id]?.find(CreationProgressPage.layerName) != nil else { return NSNull() }
		let page = CreationPageState(store: store, tab: tab.id)
		let progress = page.progress
		return [
			"title": page.title,
			"steps": progress.steps.map { ["label": $0.label, "state": "\($0.state)"] },
			"outputLines": progress.output.count,
			"failure": page.failure ?? NSNull(),
			"action": page.action,
		] as [String: Any]
	}

	private func dialogState() -> Any {
		guard let dialog = surfaces.dialog else { return NSNull() }
		let confirmation = dialog.confirmation
		return [
			"title": confirmation.title,
			"intro": confirmation.intro,
			"items": confirmation.items.map { ["name": $0.name, "detail": $0.detail] },
			"confirmLabel": confirmation.confirmLabel,
			"cancelLabel": confirmation.cancelLabel ?? NSNull(),
			"focused": dialog.focused == .confirm ? "confirm" : "cancel",
		] as [String: Any]
	}

	private func menuState(of hub: WorkspaceHubModel) -> Any {
		guard let menu = hub.openMenu else { return NSNull() }
		let items: [[String: Any]] = hub.menuItems(menu).filter { $0.kind != .separator }.map { item in
			[
				"kind": item.kind.rawValue, "label": item.label, "detail": item.detail ?? NSNull(),
				"checked": item.checked, "enabled": item.enabled,
			]
		}
		return ["kind": menu.rawValue, "items": items] as [String: Any]
	}

	private func hubState() -> Any {
		guard let hub = surfaces.hub else { return NSNull() }
		let workspaces = hub.workspaces
		let focused = workspaces.focused
		return [
			"profileLabel": store.profiles.first { $0.path == store.selectedProfilePath }?.name ?? NSNull(),
			"menu": menuState(of: hub),
			"kind": hub.kind == .agents ? "agents" : "workspaces",
			"agents": hubAgentsState(hub.agents),
			"loading": !workspaces.loaded,
			"welcome": hub.welcome != nil,
			"category": workspaces.category.label,
			"filter": hub.filter,
			"filterFocused": surfaces.router.isEditingText,
			"items": workspaces.items.map { ["id": $0.id, "title": $0.title, "dot": $0.dot(status: workspaces.status(of: $0)).rawValue] },
			"focused": focused?.id ?? NSNull(),
			"detail": focused.map { workspace -> [String: Any] in
				let status = workspaces.status(of: workspace)
				return [
					"id": workspace.id,
					"error": status?.error ?? NSNull(),
					"repos": status.map { status in
						status.repos.map {
							["name": $0.name, "branch": $0.branch, "detached": $0.isDetached, "modified": $0.modified, "untracked": $0.untracked]
						}
					} ?? NSNull(),
				]
			} ?? NSNull(),
			"toast": hub.toast ?? NSNull(),
			"cheatsheet": surfaces.cheatsheet.map { scroll -> [String: Any] in
				let geometry = scroll.geometry
				return ["offset": geometry.offset, "contentHeight": geometry.contentHeight, "viewportHeight": geometry.viewportHeight]
			} ?? NSNull(),
		] as [String: Any]
	}

	private func healthState() -> Any {
		guard let health = surfaces.health else { return NSNull() }
		let report = health.report
		return [
			"loading": health.loading,
			"error": health.error ?? NSNull(),
			"generation": health.generation,
			"version": report?.version ?? NSNull(),
			"sections": report?.sections.map { section in
				["title": section.title, "items": section.items.map { ["name": $0.name, "message": $0.message] }]
			} ?? [],
		] as [String: Any]
	}

	private func state() -> [String: Any] {
		let window = store.app.window
		return [
			"palette": surfaces.palette.map { palette in
				["items": palette.items.map { ["id": $0.id, "title": $0.title] },
				 "selected": palette.selected?.title ?? NSNull(), "filter": palette.filter,
				 "focused": surfaces.router.isEditingText] as [String: Any]
			} ?? NSNull(),
			"quickOpen": surfaces.quickOpen.map { model in
				["query": model.query, "hits": model.hits.map(\.shown), "selected": model.selected?.shown ?? NSNull(),
				 "answered": model.answered, "note": model.emptyNote ?? NSNull(), "showIgnored": model.showIgnored,
				 "focused": surfaces.router.isEditingText] as [String: Any]
			} ?? NSNull(),
			"littleDev": surfaces.littleDev.windows.keys.sorted(),
			"repurpose": surfaces.repurposeDialog.map { ["title": $0.title] } ?? NSNull(),
			"hub": hubState(),
			"newAgent": newAgentState(),
			"githubIdentitySheet": githubIdentitySheetState(),
			"health": healthState(),
			"usage": surfaces.usage.map { usage in
				usage.rows.map { rows in
					rows.map { ["key": $0.key, "title": $0.title, "counts": [$0.last3Days, $0.last7Days, $0.last21Days], "lastUsed": $0.lastUsed] as [String: Any] }
				} ?? NSNull()
			} ?? NSNull(),
			"dialog": dialogState(),
			"pauseProgress": pauseProgressState(),
			"pauseIndicator": (surfaces.shutdownProblems != nil ? "Stopped" : store.pauseIndicator) ?? NSNull(),
			"quitPending": surfaces.quitPending,
			"runningAgents": runningAgentsState(),
			"newTask": newTaskState(),
			"addRepo": addRepoState(),
			"cloneRepo": cloneRepoState(),
			"profileForm": profileFormState(),
			"settings": settingsState(),
			"promptSections": promptSectionsState(),
			"fontSize": TerminalRuntime.shared.fontSize,
			"terminalBackground": TerminalRuntime.shared.dark ? TerminalRuntime.shared.palettes.dark.background : TerminalRuntime.shared.palettes.light.background,
			"appearance": [
				"setting": "\(store.appearance)",
				"effective": appearance.effective.rawValue,
				"system": AppAppearance.system.rawValue,
			],
			"windowLayers": surfaces.windowStack.layers.map(\.spec.name),
			"editingText": surfaces.router.isEditingText,
			"windowTitle": NSApp.windows.first(where: { $0.isVisible && $0.contentView != nil })?.title ?? NSNull(),
			"globalPaused": store.app.globalPaused,
			"profiles": store.profiles.map { ["name": $0.name, "path": $0.path] },
			"selectedProfile": store.selectedProfilePath ?? NSNull(),
			"workspaces": store.workspaces.map { ["id": $0.id, "title": $0.title, "path": $0.path, "active": $0.active] },
			"errorBanners": store.errorBanners.visible.map { ["id": NSNumber(value: $0.id), "message": $0.message, "count": $0.count] },
			"logPath": (try? store.log.path()) ?? NSNull(),
			"startupProblem": store.startupProblem.map(Self.describe) ?? NSNull(),
			"activeTab": window.activeTab.map { NSNumber(value: $0) } ?? NSNull(),
			"tabs": window.tabs.map { tab in
				let session = terminals.session(for: tab)
				return [
					"id": NSNumber(value: tab.id),
					"title": tab.title,
					"kind": Self.name(tab.session.kind),
					"terminal": Self.status(session),
					"launchPath": session?.launch?.env["PATH"] ?? NSNull(),
					"focused": session?.hasFocus ?? false,
					"layers": surfaces.tabStacks[tab.id]?.layers.map(\.spec.name) ?? [],
					"progress": progressState(of: tab),
					"agentStatus": store.agentStatuses[tab.id].map { "\($0)" } ?? NSNull(),
					"terminalID": NSNumber(value: tab.terminalID),
					"previews": tab.previews.map { preview in ["id": NSNumber(value: preview.id), "path": preview.path, "revision": NSNumber(value: preview.revision), "width": NSNumber(value: preview.width), "error": surfaces.previewModels[preview.id]?.error ?? NSNull()] as [String: Any] },
				] as [String: Any]
			},
		]
	}

	private static func describe(_ problem: StartupProblem) -> [String: Any] {
		switch problem {
		case .stateInUse(let path): ["kind": "stateInUse", "path": path]
		case .stateUnreadable(let path, let reason): ["kind": "stateUnreadable", "path": path, "reason": reason]
		}
	}

	private static func name(_ kind: SessionKind) -> String {
		switch kind {
		case .shell: "shell"
		case .agentSpace: "agentSpace"
		case .workspace: "workspace"
		case .creatingWorkspace: "creatingWorkspace"
		case .creationFailed: "creationFailed"
		case .userInbox: "userInbox"
		}
	}

	private static func status(_ session: TerminalSession?) -> String {
		guard let session else { return "none" }
		if let reason = session.startFailure { return "failed: \(reason)" }
		return session.isRunning ? "running" : "starting"
	}
}

/// A key the bridge can press, by the name the harness uses: a letter or a digit, `Minus`, `Equal`, `Slash`, `Space`, `Left`, `Right`, `Down`, `Up`, `Escape`, `Tab` or `Return`.
private struct TestKey {
	let keyCode: UInt16
	/// What the key types unshifted, and with Shift (on a US layout).
	let plain: String
	let shifted: String
	/// Arrows are function keys on the numeric pad, as far as AppKit's flags go.
	var isArrow = false

	init?(_ name: String) {
		let named: [String: TestKey] = [
			"Minus": TestKey(keyCode: KeyCode.minus, plain: "-", shifted: "_"),
			"Equal": TestKey(keyCode: KeyCode.equal, plain: "=", shifted: "+"),
			"Left": TestKey(keyCode: KeyCode.leftArrow, plain: "\u{F702}", shifted: "\u{F702}", isArrow: true),
			"Right": TestKey(keyCode: KeyCode.rightArrow, plain: "\u{F703}", shifted: "\u{F703}", isArrow: true),
			"Down": TestKey(keyCode: KeyCode.downArrow, plain: "\u{F701}", shifted: "\u{F701}", isArrow: true),
			"Up": TestKey(keyCode: KeyCode.upArrow, plain: "\u{F700}", shifted: "\u{F700}", isArrow: true),
			"F1": TestKey(keyCode: KeyCode.f1, plain: "\u{F704}", shifted: "\u{F704}"),
			"Escape": TestKey(keyCode: KeyCode.escape, plain: "\u{1B}", shifted: "\u{1B}"),
			"Tab": TestKey(keyCode: KeyCode.tab, plain: "\t", shifted: "\t"),
			"Return": TestKey(keyCode: KeyCode.returnKey, plain: "\r", shifted: "\r"),
			"Space": TestKey(keyCode: 0x31, plain: " ", shifted: " "),
			"Slash": TestKey(keyCode: 0x2C, plain: "/", shifted: "?"),
		]
		// kVK_ANSI_* codes follow the keyboard's physical layout, not the alphabet.
		let letters: [Character: UInt16] = [
			"a": 0x00, "s": 0x01, "d": 0x02, "f": 0x03, "h": 0x04, "g": 0x05, "z": 0x06, "x": 0x07, "c": 0x08, "v": 0x09,
			"b": 0x0B, "q": 0x0C, "w": 0x0D, "e": 0x0E, "r": 0x0F, "y": 0x10, "t": 0x11, "o": 0x1F, "u": 0x20, "i": 0x22,
			"p": 0x23, "l": 0x25, "j": 0x26, "k": 0x28, "n": 0x2D, "m": 0x2E,
		]
		let digits: [Character: (UInt16, String)] = [
			"1": (0x12, "!"), "2": (0x13, "@"), "3": (0x14, "#"), "4": (0x15, "$"), "5": (0x17, "%"),
			"6": (0x16, "^"), "7": (0x1A, "&"), "8": (0x1C, "*"), "9": (0x19, "("), "0": (0x1D, ")"),
		]
		if let key = named[name] {
			self = key
		} else if name.count == 1, let c = name.first, let code = letters[c] {
			self.init(keyCode: code, plain: String(c), shifted: c.uppercased())
		} else if name.count == 1, let c = name.first, let (code, shifted) = digits[c] {
			self.init(keyCode: code, plain: String(c), shifted: shifted)
		} else {
			return nil
		}
	}

	private init(keyCode: UInt16, plain: String, shifted: String, isArrow: Bool = false) {
		self.keyCode = keyCode
		self.plain = plain
		self.shifted = shifted
		self.isArrow = isArrow
	}

	/// The key-down AppKit would make: `charactersIgnoringModifiers` keeps Shift, and Control turns a letter into its control character.
	@MainActor
	func event(modifiers: KeyModifiers, window: NSWindow) throws -> NSEvent {
		var flags: NSEvent.ModifierFlags = []
		if modifiers.contains(.shift) { flags.insert(.shift) }
		if modifiers.contains(.control) { flags.insert(.control) }
		if modifiers.contains(.option) { flags.insert(.option) }
		if modifiers.contains(.command) { flags.insert(.command) }
		if isArrow { flags.formUnion([.function, .numericPad]) }
		let ignoringModifiers = modifiers.contains(.shift) ? shifted : plain
		var characters = ignoringModifiers
		if modifiers.contains(.control), let scalar = ignoringModifiers.unicodeScalars.first, scalar.properties.isAlphabetic, scalar.isASCII {
			characters = String(UnicodeScalar(UInt8(scalar.value) & 0x1F))
		}
		guard let event = NSEvent.keyEvent(
			with: .keyDown, location: .zero, modifierFlags: flags, timestamp: ProcessInfo.processInfo.systemUptime,
			windowNumber: window.windowNumber, context: nil, characters: characters,
			charactersIgnoringModifiers: ignoringModifiers, isARepeat: false, keyCode: keyCode)
		else { throw BridgeError(status: 500, "couldn't make a key event") }
		return event
	}
}

private struct BridgeError: Error {
	let status: Int
	let message: String

	init(status: Int, _ message: String) {
		self.status = status
		self.message = message
	}
}

private struct HTTPRequest: Sendable {
	let method: String
	let path: String
	let query: [String: String]
	let body: Data

	func json() throws -> [String: Any] {
		guard !body.isEmpty else { return [:] }
		guard let object = try JSONSerialization.jsonObject(with: body) as? [String: Any] else {
			throw BridgeError(status: 400, "the body isn't a JSON object")
		}
		return object
	}
}

private struct HTTPResponse: @unchecked Sendable {
	let status: Int
	let body: [String: Any]
}

/// One request and its response on a connection: the harness's `fetch` sends a single request per connection.
private final class HTTPExchange: @unchecked Sendable {
	private let connection: NWConnection
	private var buffer = Data()

	init(connection: NWConnection) {
		self.connection = connection
	}

	func receive(_ handle: @escaping @Sendable (HTTPRequest) async -> HTTPResponse) {
		connection.receive(minimumIncompleteLength: 1, maximumLength: 1 << 16) { data, _, isComplete, error in
			if let data { self.buffer.append(data) }
			if let request = self.parse() {
				Task {
					let response = await handle(request)
					self.send(response)
				}
			} else if isComplete || error != nil {
				self.connection.cancel()
			} else {
				self.receive(handle)
			}
		}
	}

	/// The request, once its headers and its `Content-Length` of body have arrived.
	private func parse() -> HTTPRequest? {
		guard let headerEnd = buffer.firstRange(of: Data("\r\n\r\n".utf8)) else { return nil }
		let lines = String(decoding: buffer[..<headerEnd.lowerBound], as: UTF8.self).components(separatedBy: "\r\n")
		let requestLine = lines[0].split(separator: " ")
		guard requestLine.count >= 2 else { return nil }
		var length = 0
		for line in lines.dropFirst() {
			let parts = line.split(separator: ":", maxSplits: 1)
			if parts.count == 2, parts[0].lowercased() == "content-length" {
				length = Int(parts[1].trimmingCharacters(in: .whitespaces)) ?? 0
			}
		}
		let body = buffer[headerEnd.upperBound...]
		guard body.count >= length else { return nil }
		let components = URLComponents(string: String(requestLine[1]))
		var query: [String: String] = [:]
		for item in components?.queryItems ?? [] { query[item.name] = item.value }
		return HTTPRequest(
			method: String(requestLine[0]), path: components?.path ?? "", query: query, body: Data(body.prefix(length)))
	}

	private func send(_ response: HTTPResponse) {
		let body = (try? JSONSerialization.data(withJSONObject: response.body)) ?? Data("{}".utf8)
		let head = "HTTP/1.1 \(response.status) \(response.status == 200 ? "OK" : "Error")\r\nContent-Type: application/json\r\nContent-Length: \(body.count)\r\nConnection: close\r\n\r\n"
		connection.send(content: Data(head.utf8) + body, completion: .contentProcessed { _ in self.connection.cancel() })
	}
}

extension TestBridge {
	/// Types into the subscribe form what `body` gives: `kind` (`pullRequest`, `command`, `timer`), `subject`,
	/// `pullRequest`, `command`, `everySeconds`, `once`, `structured`, `inSeconds` (the timer's time from now) and `profile`
	/// (a path).
	func fillSubscribeForm(_ model: UserSubscriptionsModel, _ body: [String: Any]) throws {
		guard model.subscribing else { throw BridgeError(status: 409, "the subscribe form isn't open") }
		switch body["kind"] as? String {
		case "pullRequest": model.form.kind = .pullRequest
		case "command": model.form.kind = .command
		case "timer": model.form.kind = .timer
		case nil: break
		default: throw BridgeError(status: 400, "unknown subscription kind")
		}
		if let subject = body["subject"] as? String { model.form.subject = subject }
		if let pull = body["pullRequest"] as? String { model.form.pullRequest = pull }
		if let command = body["command"] as? String { model.form.command = command }
		if let every = body["everySeconds"] { model.form.everySeconds = "\(every)" }
		if let once = body["once"] as? Bool { model.form.once = once }
		if let structured = body["structured"] as? Bool { model.form.structured = structured }
		if let seconds = body["inSeconds"] as? Double { model.form.at = Date.now.addingTimeInterval(seconds) }
		if let profile = body["profile"] as? String { model.form.profile = profile }
	}
}
