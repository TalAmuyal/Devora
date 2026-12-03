# Agent Spaces

`lib.rs` owns a space's directory, lock and `Space`, and `agent_spaces`, the one place a profile's `agent-spaces` path is made (resolved through a symlink, so every path under it agrees, `debi`'s included); `running.rs` its actor (`RunningSpace`, `SpaceHandle`), which owns the space's database while the agent runs, so every write to a running agent's space goes through the actor; `db.rs` the database, its schema and migrations. Each lifecycle below has its owner, whose comment states its rules.

## The restart notice

After a restart, each agent gets one notice to re-establish its waits (watchers, builds, CI waits, background shells and subagents), since they and their notifications don't survive the CLI's stop. `RestartNotice` in `restart_notice.rs` owns the lifecycle (owed, attempt, delivered, recovery), so delivery is at least once. A stop that was forced or interrupted a turn (`StopInfo`) also owes the notice, worded for the pause, at the agent's next launch in the same run; a clean, idle stop owes none.

## Notifications and subscriptions

Devora queues the events meant for an agent and delivers them itself, as one prompt per batch, once the agent is idle; `notifications.rs` owns the lifecycle. Events come from the agent's own subscriptions (`sources.rs`) or from outside (`devora-core`'s `Agents::notify`), always through whoever holds the space, since only its holder writes to it: `SpaceHandle::notify` for a running agent (the actor, which also delivers), and `Space::notify` for one that isn't. Opening a space waits briefly for its lock (`LOCK_WAIT`), so holders that only write to it never fail each other.

An agent subscribes through tools Devora serves it (`devora-agent`'s "Devora's own tools"): `subscribe`, `list`, `unsubscribe`, answered by the actor (`called` in `running.rs`), and `submit_pr` (`submit.rs`), which runs apart and is answered once the actor has subscribed the agent to what it opened. `subscriptions.rs` owns the rules (the sources, once, what a run's end means, the limits, what Judgess judges); `sources.rs` runs them while the actor runs, and its tasks report to the actor (`Report`) rather than touching the database.

A pull request is polled through the real `gh`, as the agent's GitHub identity or as the user (`github.rs`, whose module comment says what a poll asks and reports, and what it can't see; `github_identity.rs`, whose module comment says what an identity is, protects, and how an App's token is minted): `github::poll` is pure over `Fetch`, which `sources.rs`'s `Gh` implements with `gh api -i`, and the unit tests with an in-memory GitHub. The space tests and Sapphire's acceptance scenario run a fake `gh`, first on the launch's `PATH`, instead (`tests/support/fake_gh.py`) and poll every few hundred ms (`DEVORA_TEST_GITHUB_POLL_MS`, under `DEVORA_TEST_MODE=1`).

## The turn running

The actor knows which turn the CLI is running (`ActiveTurn` in `running.rs`): one Devora sent (a prompt, the restart notice, a batch, a compaction step), or one the CLI started itself, as when a background task reports. A pause's boundary, a model or effort change, and a compaction the user asked for all wait for the end of either kind. The CLI folds a turn sent during its own into it, and a background task that finishes during a turn Devora sent into that turn; the pinned-CLI suite asserts both. The end of the CLI's own turn starts a compaction as the end of one Devora sent does (`Compaction::agents_turn_ended`), and a pause asked for during it wins, as it does after a turn Devora sent.

A prompt sent into a turn the CLI started itself waits for the agent's next step (`devora-agent`'s "Where a prompt is"), and its row says so (`TranscriptContent::User::delivery`, `Delivery`): set by `begin`, cleared or turned `NotDelivered` by the CLI's command lifecycle in the actor's `pump`, and a launch turns a stored `Waiting` row into `NotDelivered`.

## Compaction

Devora owns compaction (ADR-012, `compaction.rs`, whose `Compaction` is a pure state machine the actor drives). The actor tracks how full the context is from each main-thread message's usage (`Message::is_main_thread`: a subagent's messages report the subagent's context) and the window each result's `modelUsage` reports, and publishes it as the chat's `context`: the threshold in force, the profile's (as read at launch), the agent's own as stored (which may equal the profile's, and still pins it), and the compaction's progress. After a turn of either kind ends over the threshold, or when the user asks (`SpaceHandle::compact_now`), it announces the step in the transcript and sends a save-memory turn, then `/compact`; the tab shows these as running turns, so user turns wait. If the CLI compacts by itself, the agent is asked to refresh `memory/` once that turn ends.

The threshold is `agent.compact-threshold` (`devora-config::agent`: 10 to 90, 80 by default, per global and profile config), which an agent may override in its own space (`space.compact_threshold`, null follows the profile; `SpaceHandle::set_compact_threshold`, so it needs a running agent). The column takes 1 to 100, what was valid before the range: one stored before it is used as its nearest limit (`compaction::in_force`), while `own_threshold_percent` keeps it as stored.

When the API refuses the save-memory turn as too long (`TurnResult::prompt_too_long`), the context is too full for any ordinary turn while `/compact` still works: from there, and only from there, Devora compacts without the save (a warning row, `Step::row_kind`), then asks for the refresh. A `/compact` that fails, other than by the user's Stop, adds a failure row saying so and what to try. Any other interrupted or failed step abandons the compaction (and drops a requested one), and the next result over the threshold starts it again.

## Pausing

A pause whose agent has background tasks (as the CLI lists them, `System::BackgroundTasksChanged`) stops them through the CLI before closing its input, so the CLI exits by itself (`Preparing` in `running.rs`); an agent with none pauses at once, owing nothing. `SpaceHandle::pause_after_turn` lets the running turn end (its result, a failed send or a crash), then pauses with no compaction step after it. A pause asked of a session the actor has already stopped answers with the stop it recorded (`RunningSpace::pause`), so a quit racing a hold's pause reports that one stop.

Every step of a stop is an Info line in the app's log, so a stop that never finishes names its step: the actor's, by the agent's name (`StopLog` in `running.rs`), the session worker's, by the CLI's pid (stopping begun, its input closed, its exit), and the registry's (`run_session` in `devora-core`'s `agents`: the space paused, its events ended).

## The running CLI

The space records the running CLI's identity (`space.cli_process`, `devora_agent::session::CliProcess`, from `SessionEvent::Spawned`, which the space keeps to itself) and clears it when the CLI ends under Devora's watch. A launch that finds a recorded CLI still running (an earlier Devora died without stopping it) stops its whole tree (`stop_tree`) before resuming, since two CLIs on one session fork it.

## Changing the agent's Claude Code command

`Space::set_command` stores another command, which the next launch runs; a running CLI keeps the one it was launched with. `Space::changed_command` is the command of the last launch that got ready (`space.launched_command`), for a failed launch through a new command to go back to. The pinned-CLI suite asserts what a changed command does to the conversation (`pinned_cli_resumes_through_another_command_only_where_its_saved_session_is`): a command that only runs Claude Code resumes it, and one under which Claude Code keeps its sessions elsewhere exits before it's ready, saying "No conversation found with session ID: …". `Space::clear_conversation` is the way out that keeps the new command: a new session (the one place a space with a conversation changes its session), no restart notice owed, and the old conversation left in the transcript under a warning row (`CONVERSATION_CLEARED`).

## Changing the agent's model and effort

`SpaceHandle::set_model` and `set_effort` store the choice with the agent at once and tell the CLI between turns of either kind, a later choice replacing an untold one; a paused agent's goes straight to its database (`Space::set_model`, `Space::set_effort`). The actor publishes what was chosen in this run (`ChosenModel`, `ChosenEffort`), which a relaunch starts without; the stored choice stands even when the CLI refuses it. The registry checks the choice against what the agent is offered (`devora-core`'s `Agents::set_model`, `Agents::set_effort`), and presents an effort the model doesn't take as what Claude Code runs instead (`ChatEffort.runs_as`, the nearest level below, as the pinned-CLI suite asserts).

## The space's database

`db.rs` holds the schema as one list of steps, one per version (`devora_sqlite::Migrator`: a new space runs them all, so a schema change is one more step), migrated in one transaction on opening for writing. Read-only listing and history reads accept older versions without migrating them (their items have no time), and newer versions are rejected. History is sequence-paginated both ways (`Space::read_history`, `Space::history_before`, which take an exclusive cursor), limits clamped to 1–500. The pinned native resume contract verifies retained model context with no replayed earlier messages, so history has no replay-deduplication mechanism.

Each item's time is when it was first stored (`created_at`, Unix ms), which its later updates keep; the database alone owns it, so it's not in the payload: saving a whole item stamps it and gives it its stored time back, so what the actor forwards and what history reads carry the same `TranscriptItem::created_at_ms`.
