# The agent runtime

## A session that fails

`Session::launch` fails with a `LaunchFailure`, which says whether Claude Code ran and exited before it was ever ready (`exited_before_ready`): that is how a CLI that can't resume a session fails, saying why on stderr ("No conversation found with session ID: …"), which the failure carries. The session worker only logs its own failure and emits `SessionEvent::Failed`; the session's owner decides where the user sees it (`devora-core`'s agent registry: in the agent's chat, or as a reported error when the agent has no tab).

## Stopping a CLI

The session worker reports each CLI it spawns (`SessionEvent::Spawned`, a `CliProcess`). A graceful stop closes the CLI's input and lets it exit by itself, once its background work has ended; a forced stop, after the grace, stops the CLI's whole process tree (`stop_tree`), since Claude Code makes each background shell a session and process-group leader of its own. `StopInfo` says which it was and whether it interrupted a turn.

## Devora's own tools

Devora serves a few tools of its own to an agent from its process (ADR-009; `session/tools.rs`, whose comment says how): a session whose options carry `tools` declares one server, "devora", at launch and in `initialize`, the worker answers its handshake and tool list, and a call goes to the session's owner (`SessionEvent::McpRequested`), which answers it through `SessionHandle::answer_mcp`. Judgess judges `submit_pr` as the `debi pr submit` it runs, `subscribe` by its command, and approves the rest (`list`, `unsubscribe`, `message_user`, `read_message`, `refresh_session`), which touch only the agent's own data or session; a tool it doesn't know is not approved, so a new tool needs its line in Judgess's `decide.rs`.

## The Claude Code command

A session's program is the file a Claude Code command runs (`program::resolve`). The command is the user's `claude` or a wrapper they set in its place (`devora-config`'s `claude.command`), which `ccc` runs too (`DEVORA_CCC_COMMAND`, with `program::expand` and its own `exec`'s `PATH` lookup).

What Devora assumes of a wrapper:
- It runs Claude Code with the arguments it is given, the inline `--settings` included, and passes stdin, stdout and signals through; `exec` is the simple way.
- It answers `--version` as Claude Code does. `session::check_version` runs it first, and a program that doesn't is `VersionFailure::NoAnswer`, which the agent's launch reports by the command's name.
- It leaves Claude Code's saved sessions where Devora set them (`CLAUDE_CONFIG_DIR`, the working directory). The restart notice's recovery reads the saved session, so a wrapper that moves it makes a notice cut short go out again; delivery is at least once, so that's harmless.
- The process Devora spawned is the CLI it records (`CliProcess`): the wrapper itself, when it runs Claude Code as a child. `stop_tree` stops that process's tree, Claude Code with it.

## The models the CLI offers

`models::decode` reads the `models` list of an initialize reply, and `models::discover` gets that reply without a session. Every model field in both apps shows the list the core's way (`ModelList::sections`) and narrows it by one rule (`ModelSections::narrowed`); `models.rs` says how, and how a variant (`opus[1m]`) and a model the user describes (`claude.models`, `ModelList::described`) are read. The core caches the list per profile and Claude Code command (`devora-core`'s `agents::ModelOptions`).

## The model replies come from

What answered is the `model` on each reply in the agent's own conversation (`Message::is_main_thread`): not the session's `init` (wrong under `opusplan` in plan mode), not a result's `modelUsage` (what was asked for, subagents included), and not `get_settings` or `get_context_usage` (the model set, even after a fallback). Replies Claude Code makes up itself name none (`protocol::is_model`). The pinned-CLI suite asserts both.
The transcript keeps each reply's model (`TranscriptContent::Assistant::model`) and adds a `SystemKind::ModelChanged` row where the agent's replies switch models. A conversation stored before replies kept their model continues from Claude's saved session (`session::saved_model`).
`ModelList::name_of`, `resolve`, `expects` and `reply_model` name a model and say whether a reply is what a setting runs, comparing IDs through `same_model`, since the API answers an undated ID with its dated snapshot and names a variant's reply without its suffix. A model the CLI doesn't name is shown by its ID, as it is.

## A turn's end

Claude Code ends an interrupted turn with an error result. When Devora asked for the interrupt itself (`Transcript::expect_stop`), the transcript words that result "Turn stopped", not as a failure; any other error result is "Turn ended with an error". A turn whose request is longer than the model's context window ends with an error result too, which `TurnResult::prompt_too_long` tells by its field. Where each prompt Devora sent is (queued, given to the agent, done) arrives as `KnownMessage::CommandLifecycle`, which adds no transcript row.

## Who wrote a user message

Claude Code echoes none of the prompts it's sent (Devora doesn't pass `--replay-user-messages`), so a main-thread `user` text that isn't a tool result is the CLI's own: a compaction's summary, `/compact`'s `<local-command-stdout>Compacted </local-command-stdout>`, "[Request interrupted by user]". The transcript keeps it as a `SystemKind::CliText` row, never the user's (`fold.rs`'s `user_text`), with a `<local-command-stdout>` wrapping its whole text taken off; a subagent's prompt (a `user` text with a parent tool use) stays a user row. The user's prompts are rows Devora writes when it sends them.
