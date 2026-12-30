import CoreBindings

/// How often each Command Palette command was run, as the core counts it per day on this Mac.
///
/// Every record, read and reset runs after the one before it (`usageCalls`), so a read sees every run recorded before
/// it was asked for: the Usage page, opened from the palette, sees its own run.
extension Store {
	/// Adds one run of `key` to today's count, off the main thread; a failure is only logged, since counting must never get in the way of the command.
	public func recordCommandUse(_ key: String) {
		guard let core else { return }
		_ = afterUsageCalls { [weak self] in
			do { try core.recordCommandUse(key: key) }
			catch { await self?.logWarning("record_command_use failed: \(error)") }
		}
	}

	/// Every command that has a count; nil when the call failed, which has its banner.
	public func commandUsage() async -> [CommandUsage]? {
		guard let core else { return nil }
		let result = await afterUsageCalls { Result { try core.commandUsage() } }.value
		do { return try result.get() } catch {
			_ = shown(error, of: "command_usage")
			return nil
		}
	}

	/// Forgets every command's count; returns whether it did, a failure having its banner.
	public func resetCommandUsage() async -> Bool {
		guard let core else { return false }
		let result = await afterUsageCalls { Result { try core.resetCommandUsage() } }.value
		do { try result.get() } catch {
			_ = shown(error, of: "reset_command_usage")
			return false
		}
		return true
	}

	/// Runs `body` off the main thread once every usage call asked for before it has finished.
	private func afterUsageCalls<T: Sendable>(_ body: @escaping @Sendable () async -> T) -> Task<T, Never> {
		let previous = usageCalls
		let task = Task.detached {
			await previous?.value
			return await body()
		}
		usageCalls = Task { _ = await task.value }
		return task
	}
}
