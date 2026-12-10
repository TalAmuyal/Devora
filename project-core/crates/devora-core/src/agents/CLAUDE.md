# The agent registry (`devora-core`'s `agents`)

## Pausing agents, and the Global Pause

Agents use the existing actor pause-after-turn boundary for individual and global pauses (`global_pause.rs` owns the hold's rules).
A space that stops its agent for the next launch to take over says so (`SpaceEvent::Relaunching`), since `run` otherwise launches again only when a hold is released: a session refresh left the agent paused until it did, which tests that relaunch a space by hand can't show.
Each owner keeps one state for why it is paused (`AgentPause`), which the chat gets as one `ChatUpdate::Pause`; `pause_view` derives what the pause widget reads from it and the chat's phase.
Its stop signal (`Owner.pause`, closing a tab, shutting down) is separate.
Pause and Keep paused are one durable fact, "this agent stays paused until the user resumes it": `agent_views.paused` (`Command::SetAgentPaused`), beside the agent's draft and scroll state, and the only part of the pause that is stored.
Pause commits it when the user asks, before the turn's boundary, so an app killed mid-turn brings the agent back paused; Keep paused sets and clears it during a hold; a global release leaves it.
In memory the two still stop differently: Pause stops the actor after its turn, while Keep paused changes only what the release does to a held owner.
An owner starts with Keep paused from the stored flag, so `restore` shows a paused agent Paused, with its history, and never launches it: a hold publishes it as held with Keep paused on, and without one it stays paused until resumed.
The user's own `open` (Resume, Retry, the Agent Hub) clears the flag outside a hold; during one, opening only goes to the agent's tab.

## Launch and the Claude Code command

Agent Space tabs carry their own profile and name in `SessionKind::AgentSpace`.
The tab record retains its pane ID while Sapphire renders its main chat panel.
It has no terminal launch spec.
The host supplies explicit launch inputs to `open_agent_space` and calls `restore_agent_spaces` with those inputs on relaunch; `resolve_agent_launch` builds them (`agents/launch.rs`).
Each agent runs the Claude Code command stored when it was created (`CreationForm.command`, the profile's `claude.command` setting then; `claude` for an agent from before the setting), looked up at every launch, so a missing command fails that agent's launch, by name, in its chat.
An existing agent's command is changed per agent (`agents/command.rs`), and the chat carries it (`ChatClaudeCommand`).
A command that doesn't offer the agent's model isn't applied (`CommandRefusal::ModelNotOffered`, with the models it does): `switch_command` sets both in one write, keeping the effort only when the new model takes it, and restarts a running agent (its turn ends first, as Restart Now lets it), whose CLI can't take a model it doesn't offer. That pause can't be taken back, so the switch goes on after the turn: it switches nothing when the agent's tab closed meanwhile, checks the command again, and opens the agent again either way, on its old command when the switch can't be written. A paused agent's model and effort are read from its space, a running one's from its chat.
When the first launch through a changed command, resuming a conversation, ends with Claude Code having run and exited before it was ready (`LaunchFailure::exited_before_ready`), the failure names what to go back to (`resume_failed_from`; the rule rests on what Devora did, not on Claude Code's words), and the user chooses between `use_previous_agent_command`, which takes back the model and effort a switch moved the agent off too, and `clear_agent_conversation`.
A launch that failed before Claude Code ran (the command gone since it was set) is shown as what it is, with Retry alone.
A failed run is reported in one place, the registry (`agents/mod.rs`): it shows in the agent's chat, and is reported for an error banner only when the agent has no tab; the space's worker below it only logs its own failure (`running.rs`).
The owning profile resolves model aliases.
An agent runs the model and effort chosen at creation (`CreationForm.model`; no effort leaves it to Claude Code), and an agent created before that choice existed follows the profile's `default-model` and `effort`.

## The creation form

The creation form lists the template's placeholders with their values and sources (`agent_creation_fields`, from `devora-agent-space`'s `inputs`), and `save_agent_field` writes one back to the global or profile `agent` config section. `agent_creation_preview` renders the instructions exactly as creation would. The built-in template is `devora-agent-space/src/default-template.md`; its optional placeholders default to empty, and rendering collapses the blank lines they leave. The form's `keep_coding_instructions` selects appending to Claude Code's system prompt or replacing it.

## Ownership

The registry serializes ownership by canonical profile and space name.
Closing removes the tab immediately, while a pausing owner remains reserved until the CLI is reaped and StopInfo is committed.
Reopen waits for that barrier, and `Agents::delete` goes through it too.
`shutdown_agents` awaits all active pauses and cancels/awaits creation operations.
Dropping the facade uses the same shutdown path.

## Turns

Every turn Devora sends carries an ID that Claude Code keeps as the user message's UUID, and only the result naming it (`user_message_uuids`, `TurnResult::answers`) ends that turn, in the session worker and the space actor alike (`SpaceEvent::TurnEnded`). Claude Code also emits results nobody asked for: a turn it starts itself when background work finishes, and a zero-turn one on resuming after such work was cut short. Those pass through to the transcript and end no turn of Devora's; the space actor still knows a turn the CLI started itself is running, and its pause, model change and requested compaction wait for its end (`devora-agent-space`'s notes). The pinned-CLI suite asserts this contract.

## Notifications

Everything written to an agent's space from outside it (`ForAgent`: an event, what its `gh` posted, its GitHub identity, the user's reads and removals in its inbox) goes through `Agents::deliver`, which reaches whoever holds the space: the owner's task while it has the space open (`Owner.inbox`, which `run_session` serves by writing to the space while it waits out a hold before its launch, and by handing it to the actor once the agent runs), and otherwise the registry opens the space for the write; after `NOTIFY_WAIT` it gives up and says so.
`Agents::notify` is the event case.
Every change of an agent's inbox is published as `ChatEvent::Inbox`, by profile and name, so the widget and the Agent Hub read one fact, a paused agent's too: the actor's `SpaceEvent::Inbox` while it runs (`publish`), and otherwise the registry itself, after each write or read through the space, so an agent's first read after a launch fills it in.
The core words it (`devora_core::inbox`, pure over the facts and the time, for a view to word again each second).
The facade's `notify_agent` is what the acceptance bridge calls; an agent's own subscriptions don't go through `notify`, since their tasks run beside its actor and hand it their events.

## The user inbox

An agent's `message_user` and `read_message` reach the user inbox through `AgentMessages` (`agents/user_inbox.rs`), which the FFI hands every launch; the user's reply goes back through `Agents::reply`, and a conversation the user starts through `Agents::start`, which stores it even when the agent couldn't be told (`Started::not_told`).
Which agent a conversation is with is one rule, its first message's (`Message::conversation_agent`: the agent that started it, or the recipient of one the user started), for what an agent may read and answer and for who a reply goes to.

## GitHub

Each launch (`run_session`) gives the agent a key of its own and the app's IPC port, which its `debi gh` proves itself with; `agent_github` answers only the live agent whose key it is (`Owner::agent_key`, cleared when it stops), with its token, a fresh one after GitHub refused it, or by recording what it posted.

## The memory core

The same key proves an agent's memory core hook (`agent_memory_core`), which the registry answers at every source, reading only: from the space's path and the budget its launch read, kept up to date by each compaction boundary the actor publishes (`Owner::memory`, `SpaceEvent::MemoryBudget`). Claude Code runs the hook before it answers `initialize`, so the actor couldn't answer at a session's start.

## The model

The registry presents the model the agent's replies come from (`SpaceEvent::Model`) on the chat (`ChatModel`), against the model list the agent's own launch was offered, which the registry keeps with the agent while it runs (`Owner::offered`), apart from the lookups' cache (`ModelOptions`): its launch's settings (the memory core's hook) are none a lookup launches with, so the two would replace each other's list.
