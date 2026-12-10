# Agent Spaces

`lib.rs` owns a space's directory, lock and `Space`, and `agent_spaces`, the one place a profile's `agent-spaces` path is made (resolved through a symlink, so every path under it agrees, `debi`'s included); `running.rs` its actor (`RunningSpace`, `SpaceHandle`), which owns the space's database while the agent runs, so every write to a running agent's space goes through the actor; `db.rs` the database, its schema and migrations. Each lifecycle below has its owner, whose comment states its rules.

## The restart notice

After a restart, each agent gets one notice to re-establish its waits (watchers, builds, CI waits, background shells and subagents), since they and their notifications don't survive the CLI's stop. `RestartNotice` in `restart_notice.rs` owns the lifecycle (owed, attempt, delivered, recovery), so delivery is at least once. A stop that was forced or interrupted a turn (`StopInfo`) also owes the notice, worded for the pause, at the agent's next launch in the same run; a clean, idle stop owes none.

## Notifications and subscriptions

Devora queues the events meant for an agent and delivers them itself, as one prompt per batch, once the agent is idle; `notifications.rs` owns the lifecycle. Events come from the agent's own subscriptions (`sources.rs`) or from outside (`devora-core`'s `Agents::notify`), always through whoever holds the space, since only its holder writes to it: `SpaceHandle::notify` for a running agent (the actor, which also delivers), and `Space::notify` for one that isn't.

An agent subscribes through tools Devora serves it (`devora-agent`'s "Devora's own tools"): `subscribe`, `list`, `unsubscribe`, answered by the actor (`called` in `running.rs`), and `submit_pr` (`submit.rs`), which runs apart and is answered once the actor has subscribed the agent to what it opened; that answer ends by asking whether the pull request carries the `CLAUDE.md` updates for what was learned on it (not in the notification of a call that ended while the agent paused, whose line is too short). `subscriptions.rs` owns the rules (the sources, once, what a run's end means, the limits, what Judgess judges); `sources.rs` runs them while the actor runs, and its tasks report to the actor (`Report`) rather than touching the database.
Its `Runner` runs one subscriber's subscriptions, and `Sources` is an agent's: a `Runner`, with what only an agent has (its `submit_pr` calls on a channel of their own, `Submitting`; the live-pump registry; its GitHub identity and records).
The user's own subscriptions run on a `Runner` of their own (`Runner::for_user`, exported with the rules as `watch`, for `devora-core`'s `user_subscriptions`), whose pull requests are polled as the user's `gh` login (`github::Own::User`).

An agent messages its user through two more of those tools, `message_user` and `read_message`, answered by the actor too; `user_messages.rs` owns them.
The host's `UserMessages` is `devora-core`'s `AgentMessages`, or `Unavailable` where the host has no user inbox.

The user sees and removes an agent's subscriptions, and sees its queue, through the same holder (`inbox.rs`, whose module comment says what a subscription's health means): `SpaceHandle::inbox` and `SpaceHandle::remove_subscription` for a running agent, `Space::inbox` and `Space::remove_subscription` otherwise.
A removal stops the subscription's task and waits for it (`Sources::stop_and_wait`) before the row goes, so nothing it sent before is queued after.
A test launch may shorten `inbox::WARN_AFTER` (`DEVORA_TEST_WARN_AFTER_MS`, under `DEVORA_TEST_MODE=1`).

A pull request is polled through the real `gh` (`github.rs`, `github_identity.rs`): `github::poll` is pure over `Fetch`, which `sources.rs`'s `Gh` implements with `gh api -i`, and the unit tests with an in-memory GitHub.
The space tests and Sapphire's acceptance scenario run a fake `gh`, first on the launch's `PATH`, instead (`tests/support/fake_gh.py`) and poll every few hundred ms (`DEVORA_TEST_GITHUB_POLL_MS`, under `DEVORA_TEST_MODE=1`).

## The turn running

The actor knows which turn the CLI is running (`ActiveTurn` in `running.rs`): one Devora sent (a prompt, the restart notice, a batch, a compaction step), or one the CLI started itself, as when a background task reports. A pause's boundary, a model or effort change, and a compaction the user asked for all wait for the end of either kind. The CLI folds a turn sent during its own into it, and a background task that finishes during a turn Devora sent into that turn; the pinned-CLI suite asserts both. The end of the CLI's own turn starts a compaction as the end of one Devora sent does (`Compaction::agents_turn_ended`), and a pause asked for during it wins, as it does after a turn Devora sent.

A prompt sent into a turn the CLI started itself waits for the agent's next step (`devora-agent`'s "Where a prompt is"), and its row says so (`TranscriptContent::User::delivery`, `Delivery`): set by `begin`, cleared or turned `NotDelivered` by the CLI's command lifecycle in the actor's `pump`, and a launch turns a stored `Waiting` row into `NotDelivered`.

## Compaction

Devora owns compaction (ADR-012, `compaction.rs`, whose `Compaction` is a pure state machine the actor drives). The actor tracks how full the context is from each main-thread message's usage (`Message::is_main_thread`: a subagent's messages report the subagent's context) and the window each result's `modelUsage` reports, and publishes it as the chat's `context`: the threshold in force, the profile's (as read at launch), the agent's own as stored (which may equal the profile's, and still pins it), and the compaction's progress. After a turn of either kind ends over the threshold, or when the user asks (`SpaceHandle::compact_now`), it announces the step in the transcript and sends a short sweep turn, then `/compact` with instructions naming what the summary keeps, each written as a `Compaction` system row (`Action::Step`, with the turn's id), never as the user's; the tab shows these as running turns, so user turns wait. The sweep isn't a save: the summary carries the state of the work, and the sweep asks only for loose ends and for lessons not yet written where they belong (its text, in `compaction.rs`, says so, and that it replaces the save an older template asks for). Nothing follows a compaction, Devora's or one the CLI made itself (one it makes during the sweep ends the compaction there, with no `/compact`): the memory core's hook (below) puts the core back in the agent's context.

Claude Code's own auto-memory is off at every launch (`CLAUDE_CODE_DISABLE_AUTO_MEMORY=1` in the launch settings' `env`, `launch_settings` in `lib.rs`), so an agent has one memory, its space's `memory/`; the pinned-CLI suite asserts what the switch does.

The threshold is `agent.compact-threshold` (`devora-config::agent`: 10 to 90, 80 by default, per global and profile config), which an agent may override in its own space (`space.compact_threshold`, null follows the profile; `SpaceHandle::set_compact_threshold`, so it needs a running agent).

When the API refuses the sweep as too long (`TurnResult::prompt_too_long`), the context is too full for any ordinary turn while `/compact` still works: from there, and only from there, Devora compacts without the sweep (a warning row, `Step::row_kind`). A `/compact` that fails, other than by the user's Stop, adds a failure row saying so and what to try. Any other interrupted or failed step abandons the compaction (and drops a requested one), and the next result over the threshold starts it again.

## The memory core

An agent's `memory/README.md` is its memory core, which Devora loads at every session start and after every compaction through a SessionStart hook in the launch's inline settings (`debi agent memory-core`, added to an agent's session settings only, not a probe's), within a budget whose overrun warns the agent and, at the second compaction boundary in a row, tells the user once. `memory_core.rs` owns the rules: the text, its cap, and the count, which the actor keeps at each `compact_boundary` and publishes (`SpaceEvent::MemoryBudget`). The hook's answer only reads, and the registry gives it, since Claude Code holds back its `initialize` reply until the hook has finished, before the actor's loop runs. Its budget and cap are written into every text from there, the template's `{{memory.budget}}` included. A hook that fails leaves the session running without the core; the session worker logs it (`devora-agent`'s `worker.rs`). The pinned-CLI suite asserts that a hook's output of the cap reaches the model in full at a start, a compaction and a resume.

## Pausing

A pause whose agent has background tasks (as the CLI lists them, `System::BackgroundTasksChanged`) stops them through the CLI before closing its input, so the CLI exits by itself (`Preparing` in `running.rs`); an agent with none pauses at once, owing nothing. `SpaceHandle::pause_after_turn` lets the running turn end (its result, a failed send or a crash), then pauses with no compaction step after it. A pause asked of a session the actor has already stopped answers with the stop it recorded (`RunningSpace::pause`), so a quit racing a hold's pause reports that one stop.

Every step of a stop is an Info line in the app's log, so a stop that never finishes names its step: the actor's, by the agent's name (`StopLog` in `running.rs`), the session worker's, by the CLI's pid (stopping begun, its input closed, its exit), and the registry's (`run_session` in `devora-core`'s `agents`: the space paused, its events ended).

## Changing the agent's Claude Code command

`Space::set_command` stores another command for the next launch, and `Space::changed_command` is what a failed launch through it goes back to.
`Space::switch_command` stores a command with a model it offers, in one write of the form, keeping the agent's model and effort from before (`previous_model`) until a launch through the new command gets ready; `Space::use_previous_command` goes back to both.
`Space::clear_conversation` is the way out that keeps the new command: a new session, no restart notice owed, and the old conversation left in the transcript under a warning row.

## Changing the agent's model and effort

`SpaceHandle::set_model` and `set_effort` store the choice with the agent at once and tell the CLI between turns of either kind, a later choice replacing an untold one; a paused agent's goes straight to its database (`Space::set_model`, `Space::set_effort`). The actor publishes what was chosen in this run (`ChosenModel`, `ChosenEffort`), which a relaunch starts without; the stored choice stands even when the CLI refuses it. The registry checks the choice against what the agent is offered (`devora-core`'s `Agents::set_model`, `Agents::set_effort`), and presents an effort the model doesn't take as what Claude Code runs instead (`ChatEffort.runs_as`, the nearest level below, as the pinned-CLI suite asserts).
