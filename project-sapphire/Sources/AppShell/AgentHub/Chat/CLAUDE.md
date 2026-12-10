# Agent chat

`Store.AgentChat` folds the typed chat subscription for one tab and loads earlier pages with `agent_history_before`.
The initial projection is the core's 200-item tail.
Reading older history preserves a sequence/offset anchor, while following the bottom trims automatic live growth to 200 items.
Permission answers carry the observed generation and request ID, and the facade validates that generation and the question's continued existence.
Command+Y, Command+N and Command+Shift+Y answer the first active question through the tab layer, from the editor or transcript.

Drafts write through named core commands after 250 ms, with explicit flushes before send, tab close, deletion and Quit.
A failed send keeps the draft, and a successful send clears only the submitted text if it is still unchanged.
A failed flush cancels close or Quit and surfaces the storage error.
Drafts and sequence/offset anchors use the canonical profile and space name, so closing and reopening the tab keeps them; the Messages only choice is kept with them.
Retry and Resume reopen the existing tab against its owning profile.

Stop interrupts with no keyboard binding.
Pause reserves a stop after the running turn, rejects new sends while pending, and leaves permission answers available.
The facade queues `SpaceHandle::pause_after_turn` before returning, and the space actor makes the pause-versus-compaction decision.
A running turn the user sent replaces Send with Stop; during a turn the agent started itself (`Chat.agent_turn`, as when a background task reports) both show and a prompt joins that turn (`AgentWidgetBar.actions`).

`AgentWidgetBar`, below the editor, holds the agent's controls: More (the Claude Code command, and "GitHub identity…", which opens the GitHub identity sheet, with what it is now under it), Context (usage and compaction), Model, Effort, Notifications, Messages only and Pause, then the turn action.
They are native macOS controls in system colors, each exposing its state and actions to accessibility.
Context, Model and Effort keep a fixed width whatever they show, so they don't move their neighbors; for Context and Model, which anchor popovers, this is required, since a moved anchor makes SwiftUI present the popover anew, as a new window.
A setting picked on a running agent is stored at once and taken by its CLI between turns (a paused agent's when it resumes); a pick still waiting, or one Claude Code refused, shows in orange.
The Notifications widget (`AgentInbox.swift`) is the core's summary of the agent's subscriptions and queue (`Store.inboxSummary`, folded from `ChatEvent::Inbox`), worded by the core (`inbox_widget_label`; hidden when there's neither), with an orange dot when a subscription needs attention, in a width that fits its longest label. Its popover (`AgentInboxModel`) reads the inbox (`agent_inbox`) when it opens and whenever the summary changes, never on a timer, and words it again each second through the core's pure `inbox_wording`; a `TimelineView` there broke Escape, so a `.task` loop ticks instead. Each subscription's ID is a `CopyableValue`; Remove opens a form in the popover with an optional message to the agent (`remove_agent_subscription`), and removing closes the popover, since the form's field going away leaves it without the keys.
`AgentTurnStatus` shows under the transcript while a turn runs or a question waits.
A failed launch stays in the chat as `AgentFailureLine` just above the prompt; while a running agent's CLI still runs another command than the one it's set to, `AgentCommandRestartLine` shows there instead.
A command the card's Apply finds without the agent's model isn't applied: the menu closes for `AgentCommandSwitchSheet`, which lists the models the command offers (the core's two sections, as every model field shows them), says before the switch when the pick doesn't take the agent's effort, and switches to both (`switch_agent_command`; Switch and Restart for a running agent, which can't take a model its CLI doesn't offer, decided as it draws). The command shows on one line, its middle cut, whole on hover; ↑/↓ move the pick, Return switches, Escape cancels, and a refused switch stays in the sheet with the refusal. While a running agent's switch waits for its turn, the sheet says so and Cancel becomes Close, since the core can't take the pause back: the switch goes on, and a refusal after the sheet closed goes to the error banner. The list is in a sheet, not the card, since a menu doesn't lay out again around an item's view that grows while it's open.

The bridge's `GET /test/agent-chat` (`TestBridge.swift`) reports the transcript under `dom` and the panel beside it: `showsSystem`, `actions`, `turnStatus` (the step's name and start, or null) and `command`.
The state's `inboxWidget` is the Notifications widget's label and attention, and `copied` what the app copied (a test run's own pasteboard, `TestBridge.pasteboard`); the `inbox` action reads the popover's lists and `removeSubscription` removes one as its form does. Its `showSystem`, `setCommand`, `switchCommand`, `restart`, `revertCommand` and `clearConversation` actions do what the switch, the command card's Apply, the switch sheet's button and the lines' buttons do (`setCommand` answers with the sheet's models when the command doesn't offer the agent's); `githubIdentity` opens the GitHub identity sheet, and the state's `githubIdentity` is what the menu says of it.
