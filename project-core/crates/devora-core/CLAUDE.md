# The facade (`devora-core`)

## Global Pause

`AppState.global_paused` is written through `Command::SetGlobalPaused` in app state.db and projected through `Event::GlobalPauseChanged`.
Existing databases migrate to running.
`Store::subscribe_global_pause` registers under the state lock and delivers the current bool followed by committed changes.
Integrations subscribe and choose their own graceful unit boundary.
The authoritative `global_paused` read also guards admission at those boundaries.
The agent registry publishes `RunningAgents` on the chat subscription (`ChatEvent::Running`, and in its snapshot): every agent it still holds (`total`), and those whose runtime is live, each with its activity (a turn, a permission question, idle, or stopping after its tab closed), so a UI knows when a hold has stopped everyone, closed tabs included (`agents/running.rs`).
Each change in which agents run is an Info line in the log ("Running agents: …"), as Sapphire's chat loop logs what it receives ("Running agents received: …"), so a quit left waiting shows which side an update didn't reach.
`shutdown_agents` and `shutdown_repo_updates` fail with what went wrong (a forced kill after the stop's grace period, a stop that failed, a checkout outliving the wait), once everything has stopped.

## Periodic repository updates

`repo_updater::RepoUpdater` owns one background worker per app process.
Sapphire starts it through the FFI after launch and stops it before the agent shutdown barrier.
`PauseSource` supplies the host's authoritative current hold and committed bool subscription.
The Sapphire adapter uses the existing Store contract.
The queue is shared transport, and the trait does not require a Store owner in another host.

User Defaults keys `repo-update.enabled` and `repo-update.interval-minutes` control periodic rounds.
The interval is a positive JSON integer in minutes, default 60.
An absent enabled value defaults on for Sapphire and off for Ember.
Profile writes are refused.
Startup waits ten seconds, and each completed round establishes the next deadline.
A sleep-inclusive continuous clock owns deadlines, and the host forwards wake notifications to re-evaluate them.
An overdue wake admits one round, interval changes recompute the deadline, and disabling removes the periodic timer.
Enabled deadline waits are capped at sixty seconds so a missed host wake notification delays overdue admission by at most one minute.
Manual requests run even when periodic updates are off and coalesce into one pending round.
A hold finishes the admitted repo and keeps the next repo waiting until release.

Each round discovers canonical parent clones directly under every registered profile's repos directory.
External registrations and escaping symlinks are excluded, and aliases are deduplicated.
Unavailable profiles are logged and skipped independently so healthy profiles still run.
The workspace crate's `RepoLock` uses flock on Git's common directory `devora-repo.lock`.
Creation, refresh and add-repo share that lock around fetch/worktree mutations, with prepare commands outside it.
Creation and refresh report the first lock contention as a progress step.
Eligibility requires a clean index/worktree including untracked files, detached HEAD and no Git operation or leftover Git lock.
Git locks are logged and retained.
Fetch is non-interactive (`devora-workspace`'s `git::command`, which creation's git commands share) with a 120-second timeout.
Eligibility is checked again after fetch, then checkout uses the resolved origin default branch without forcing.
Each outcome and round summary is log-only.

Shutdown stops admission and cancels fetch, while an admitted checkout runs to completion.
The host waits only while a repo's update runs, up to thirty seconds; each update is admitted under the lock the stop is set under, so none starts after it. An idle worker is never waited for: it runs at background priority, which a machine with every core busy may not schedule for seconds, and it ends on its own.
If that wait expires, the worker retains its child and cooperative lock until checkout finishes, with a warning in the log.
No checkout process is killed.
