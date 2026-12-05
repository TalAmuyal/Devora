# The agent registry (`devora-core`'s `agents`)

## Pausing agents, and the Global Pause

Agents use the existing actor pause-after-turn boundary for individual and global pauses.
Each owner keeps one state for why it is paused (`AgentPause`): not paused, paused by the user, paused before this run and not launched since (which a hold reads as Keep paused), or held by the Global Pause, with the Keep paused choice and whether the hold was released while it still stopped. It distinguishes agents held globally from individual pauses, and the chat gets it as one `ChatUpdate::Pause`; `pause_view` derives what the pause widget reads from it and the chat's phase. Only `agent_views.paused` is stored. Its stop signal (`Owner.pause`, closing a tab, shutting down) is separate.
A new hold wakes the actor, and its current turn, permission answers and Stop can complete.
The actor checks the committed hold before user turns and subsequent compaction turns.
A released hold cancels its pending boundary request, or resumes through the ownership barrier once stopping already began.
Resume eligibility ends on individual pause or tab close, and stays in memory.
The registry retains each held owner through process reaping and uses a new generation when its runtime restarts.
A fresh process restores all open agent tabs under the saved hold, showing history before any CLI launch, and releases all of them on global resume.
Keep paused is a reversible release choice on a globally held owner, changed through a generation-scoped setter while the authoritative global hold is active.
It changes no worker or process while held.
On release, a selected owner completes its current turn and stays individually paused; its admission check retains that boundary even if release arrives before the turn ends.
Pause and Keep paused are one durable fact, "this agent stays paused until the user resumes it": `agent_views.paused` (`Command::SetAgentPaused`), beside the agent's draft and scroll state.
Pause commits it when the user asks, before the turn's boundary, so an app killed mid-turn brings the agent back paused; Keep paused sets and clears it during a hold; a global release leaves it.
In memory the two still stop differently: Pause stops the actor after its turn, while Keep paused changes only what the release does to a held owner.
An owner starts with Keep paused from the stored flag, so `restore` shows a paused agent Paused, with its history, and never launches it: a hold publishes it as held with Keep paused on, and without one it stays paused until resumed.
The user's own `open` (Resume, Retry, the Agent Hub) clears the flag outside a hold; during one, opening only goes to the agent's tab.
Unticking Keep paused on an agent paused before the hold (its runtime stopped) clears the flag and reopens it, held, so that it launches with the others on release.

## Launch and the Claude Code command

Agent Space tabs carry their own profile and name in `SessionKind::AgentSpace`. The tab record retains its pane ID while Sapphire renders its main chat panel. It has no terminal launch spec. The host supplies explicit launch inputs to `open_agent_space` and calls `restore_agent_spaces` with those inputs on relaunch; `resolve_agent_launch` builds them from the user's login shell and the app bundle (`agents/launch.rs`): its environment, not the program. Each agent runs the Claude Code command stored when it was created (`CreationForm.command`, the profile's `claude.command` setting then; `claude` for an agent from before the setting), looked up in that environment at every launch (`devora_agent_space::claude_program`), so a missing command fails that agent's launch, by name, in its chat. An existing agent's command is changed per agent (`agents/command.rs`, `set_agent_command`): refused unless the command is found, answers `--version` as Claude Code does and offers the agent's model, stored at once, and run from the next launch, which `restart_agent` makes now, after the running turn (a pause after the turn, then the user's open). The chat carries it (`ChatClaudeCommand`): what the agent is set to, what its CLI still runs when that's another, and its profile's command. When the first launch through a changed command, resuming a conversation, ends with Claude Code having run and exited before it was ready (`LaunchFailure::exited_before_ready`), the failure says the conversation couldn't be resumed through it and names what to go back to (`resume_failed_from`; the rule rests on what Devora did, not on Claude Code's words). A launch that failed before Claude Code ran (the command gone since it was set) is shown as what it is, with Retry alone: `use_previous_agent_command` reverts and launches, `clear_agent_conversation` keeps the command and starts a new conversation (`devora-agent-space`'s notes). A failed run is reported in one place, the registry (`agents/mod.rs`): it shows in the agent's chat, and is reported for an error banner only when the agent has no tab; the space's worker below it only logs its own failure (`running.rs`). The owning profile resolves model aliases. An agent runs the model and effort chosen at creation (`CreationForm.model`; no effort leaves it to Claude Code), and an agent created before that choice existed follows the profile's `default-model` and `effort`.

## The creation form

The creation form lists the template's placeholders with their values and sources (`agent_creation_fields`, from `devora-agent-space`'s `inputs`), and `save_agent_field` writes one back to the global or profile `agent` config section. `agent_creation_preview` renders the instructions exactly as creation would. The built-in template is `devora-agent-space/src/default-template.md`; its optional placeholders default to empty, and rendering collapses the blank lines they leave. The form's `keep_coding_instructions` selects appending to Claude Code's system prompt or replacing it.

## Ownership

The registry serializes ownership by canonical profile and space name. Closing removes the tab immediately, while a pausing owner remains reserved until the CLI is reaped and StopInfo is committed. Reopen waits for that barrier. Delete pauses an open agent at once (interrupting its turn), closes its tab and waits for it to stop, as separate steps: a failure later leaves the earlier ones done (a failed delete leaves it paused, stored so, with its tab closed). It rejects an owner whose tab is already closed but which is still stopping. `shutdown_agents` awaits all active pauses and cancels/awaits creation operations. Dropping the facade uses the same shutdown path.

## Turns

Every turn Devora sends carries an ID that Claude Code keeps as the user message's UUID, and only the result naming it (`user_message_uuids`, `TurnResult::answers`) ends that turn, in the session worker and the space actor alike (`SpaceEvent::TurnEnded`). Claude Code also emits results nobody asked for: a turn it starts itself when background work finishes, and a zero-turn one on resuming after such work was cut short. Those pass through to the transcript and end no turn of Devora's; the space actor still knows a turn the CLI started itself is running, and its pause, model change and requested compaction wait for its end (`devora-agent-space`'s notes). The pinned-CLI suite asserts this contract.

## Notifications

`Agents::notify` queues an event for an agent by its profile and name (`devora-agent-space`'s notes), whatever it is doing, and never opens or launches it; one for an agent that doesn't exist is an error. It is one case of `Agents::deliver` (`ForAgent`: also what the agent's `gh` posted, and the GitHub identity the user set). Only the holder of an agent's space writes to it, so the event goes to whoever holds it: the owner's task while it has the space open (`Owner.inbox`, which `run_session` serves by writing to the space while it waits out a hold before its launch, and by handing the event to the actor once the agent runs), and otherwise the registry opens the space for the write, as it stores a paused agent's model. Where the two meet, neither fails: the space found in use means a task took it meanwhile, so `notify` looks for its inbox again, and an inbox whose task ended before answering means the space is free again; after `NOTIFY_WAIT` it gives up and says so. The user's view goes the same way: `Agents::inbox` reads an agent's subscriptions and queue, and `Agents::remove_subscription` removes one, telling the agent (`ForAgent::ReadInbox`, `ForAgent::RemoveSubscription`; `deliver` answers what is read). Every change of what they come to is published as `ChatEvent::Inbox`, by profile and name, so the widget and the Agent Hub read one fact, a paused agent's too: the actor's `SpaceEvent::Inbox` while it runs (`publish`), and otherwise the registry itself, after each write or read through the space (an event, a removal, a read), so an agent's first read after a launch fills it in. The core words it (`devora_core::inbox`, pure over the facts and the time, for a view to word again each second). The facade's `notify_agent` is what the acceptance bridge calls; an agent's own subscriptions don't go through `notify`, since their tasks run beside its actor and hand it their events (`devora-agent-space`'s `sources.rs`).

## The user inbox

An agent's `message_user` and `read_message` reach the user inbox through `AgentMessages` (`agents/user_inbox.rs`), which the FFI hands every launch: a conversation is the agent's when it started it in its own profile, and any other is "not found", so an agent learns nothing of another's; an inbox that couldn't be opened refuses each call with why. `Agents::reply` stores the user's reply in an agent's conversation, then tells the agent through `notify` (one line naming the conversation and `read_message`, since a reply is longer than a notification's line), however it stands; an agent deleted since gets no reply, and nothing is stored.

## GitHub

Each launch (`run_session`) gives the agent a key of its own and the app's IPC port, which its `debi gh` proves itself with; `agent_github` answers only the live agent whose key it is (`Owner::github_key`, cleared when it stops), with its token, a fresh one after GitHub refused it, or by recording what it posted.

## The model

The space actor also publishes the model the agent's replies come from (`SpaceEvent::Model`, at its start and on each change; see `devora-agent`'s notes), and the registry presents it on the chat (`ChatModel`: the model's name, what the agent is set to and whether the reply differs), against the model list the agent's own launch was offered, cached with its launch settings (`ModelOptions::cached`).

## The pause after a turn

The pause-after-turn facade request reserves its owner and queues the actor command before returning.
The actor owns pause-versus-compaction ordering, while the facade awaits completion independently of the UI caller and observes the ordinary stop events.
Repeated requests reuse the pending reservation, and permission answers and interrupt remain available until the actor stops.
