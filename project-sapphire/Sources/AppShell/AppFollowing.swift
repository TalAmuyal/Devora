import CoreBindings
import Store

/// What follows the store at the app's level, from the app's start (`Following`): the appearance setting, the terminals'
/// palette, and the launch once a startup problem is answered.
@MainActor
final class AppFollowing {
	struct Effects {
		var applyAppearance: @MainActor (Appearance) -> Void
		var applyPalette: @MainActor (TerminalPaletteName, AppAppearance.Effective) -> Void
		var launch: @MainActor () async -> Void
	}

	private struct Palette: Equatable {
		var name: TerminalPaletteName
		var effective: AppAppearance.Effective
	}

	private let store: Store
	private let effective: @MainActor () -> AppAppearance.Effective
	private let effects: Effects
	private var followings: [Following] = []

	/// `effective` is the app's effective appearance, which the terminals follow live. Nothing is followed until `start`.
	init(store: Store, effective: @escaping @MainActor () -> AppAppearance.Effective, effects: Effects) {
		self.store = store
		self.effective = effective
		self.effects = effects
	}

	/// The appearance setting is already applied (before the window first shows); the palette is applied now, and both
	/// follow from here. Called by the view SwiftUI shows, never from an `init` SwiftUI runs: it may build a view's
	/// value more than once, and reads made while it does make the caller depend on them, so each change of what was
	/// read built the window's content again, with a fresh store, whose launch set the appearance back.
	func start() {
		guard followings.isEmpty else { return }
		let (store, effective, effects) = (store, effective, effects)
		followings = [
			Following({ store.appearance }, initial: false, apply: effects.applyAppearance),
			Following({ Palette(name: store.terminalPalette, effective: effective()) }) { effects.applyPalette($0.name, $0.effective) },
			// A launch held by a startup problem goes on once it's answered.
			Following({ store.startupProblem == nil }, initial: false) { answered in
				if answered { Task { await effects.launch() } }
			},
		]
	}
}
