Feature: User inbox
  An agent messages its user through the tool Devora serves it. The user reads it in the inbox tab, which the
  toolbar's button opens with the unread count, and replies there; the agent hears of the reply by a notification and
  reads it.

  Background:
    Given an origin-backed profile "Work" with repo "api"
    And Devora is running with no sessions open
    And the Workspace Hub shows the agents
    And an agent "Echo" was created
    When the user opens the chat for "Echo"

  Scenario: An agent asks the user, who replies, and the agent reads the reply
    When the agent messages the user "What next?" asking "#349 is merged. What should I pick up?"
    Then the user inbox has the question "What next?" from "Echo"
    When the user replies "Take #329, please." to "What next?"
    Then the agent transcript contains "The user replied to “What next?”"
    And the agent was sent 1 batch of notifications
    When the agent reads the conversation "What next?"
    Then the agent read "Take #329, please."

  Scenario: An agent's suggestion is tagged in the inbox, and the agent reads the user's reply to it
    When the agent suggests "The stash rule" saying "Say when a tagged stash is fine."
    Then the inbox button says "Inbox, 1 unread"
    When the user opens the inbox
    Then the inbox lists "The stash rule" tagged "Suggestion"
    And the inbox lists "The stash rule" as unread
    When the user opens the conversation "The stash rule"
    And the user replies "Agreed." in the inbox
    Then the open conversation shows "Say when a tagged stash is fine." from "Echo" and "Agreed." from the user
    When the user goes back to the chat for "Echo"
    And the agent reads the conversation "The stash rule"
    Then the agent read "You suggested"

  Scenario: The user reads and answers a question in the inbox, and sees the agent's answer come in
    When the agent messages the user "What next?" asking "#349 is merged. What should I pick up?"
    Then the inbox button says "Inbox, 1 unread"
    When the user opens the inbox
    Then the inbox lists "What next?" as unread
    When the user opens the conversation "What next?"
    Then the inbox lists "What next?" as read
    And the inbox button says "Inbox"
    When the user replies "Take #329, please." in the inbox
    Then the open conversation shows "#349 is merged. What should I pick up?" from "Echo" and "Take #329, please." from the user
    When the user goes back to the chat for "Echo"
    Then the agent transcript contains "The user replied to “What next?”"
    When the agent reads the conversation "What next?"
    Then the agent read "Take #329, please."
    When the agent follows up on "What next?" with "Starting #329 now."
    Then the inbox button says "Inbox, 1 unread"
    When the user opens the inbox
    Then the open conversation shows "Starting #329 now." under the New divider
    When the user presses Escape in the inbox
    Then the open conversation has no New divider
    And the inbox button says "Inbox"
    When the user presses Escape in the inbox
    Then no conversation is open in the inbox
    When the user presses n in the inbox
    Then the inbox has a new message open

  Scenario: The user marks "New" from a message, which the conversation keeps until Escape, across a relaunch too
    When the agent messages the user "The plan" asking "Part 1"
    And the agent follows up on "The plan" with 20 more messages
    And the agent follows up on "The plan" with "Part 2"
    And the agent follows up on "The plan" with "Part 3"
    And the user opens the inbox
    And the user opens the conversation "The plan"
    Then the inbox button says "Inbox"
    When the user marks "New" from "Part 3"
    Then the open conversation shows "Part 3" and what follows under the New divider
    And the inbox button says "Inbox, 1 unread"
    When the user marks "New" from "Part 2"
    Then the open conversation shows "Part 2" and what follows under the New divider
    When the user closes the open conversation
    And the user opens the conversation "The plan"
    Then the open conversation shows "Part 2" and what follows under the New divider
    And the open conversation opens with "More 20" at the top and the New divider under it
    And the inbox button says "Inbox, 1 unread"
    When the user closes the open conversation
    And the user opens the conversation "The plan"
    Then the open conversation opens with "More 20" at the top and the New divider under it
    When Devora is quit and relaunched
    Then the inbox button says "Inbox, 1 unread"
    When the user opens the inbox
    And the user opens the conversation "The plan"
    Then the open conversation shows "Part 2" and what follows under the New divider
    And the inbox button says "Inbox, 1 unread"
    When the user presses Escape in the inbox
    Then the open conversation has no New divider
    And the inbox button says "Inbox"

  Scenario: The user archives a conversation, finds it again, and deletes the archive
    When the agent messages the user "Nightly is out" asking "Is the nightly fine to announce?"
    And the user opens the inbox
    And the user opens the conversation "Nightly is out"
    And the user archives the open conversation
    Then the inbox lists no conversation
    When the user shows archived conversations in the inbox
    Then the inbox lists "Nightly is out" as archived
    When the user opens the conversation "Nightly is out"
    And the user moves the open conversation to the inbox
    And the user shows inbox conversations in the inbox
    Then the inbox lists "Nightly is out" as read
    When the user opens the conversation "Nightly is out"
    And the user archives the open conversation
    And the user shows all conversations in the inbox
    And the user deletes all archived conversations, confirming "Delete the archived conversation?"
    Then the inbox lists no conversation

  Scenario: An inbox that can't be opened says why, and the app still works
    Given the user inbox's file can't be opened
    Then the recorded errors should include "the user inbox at"
    And the inbox button is disabled, saying "couldn't be opened"

  Scenario: A conversation opens on the last message the user knows, with what they haven't read under it
    When the agent messages the user "Long talk" asking "Part 1"
    And the agent follows up on "Long talk" with 20 more messages
    And the user opens the inbox
    And the user opens the conversation "Long talk"
    Then the open conversation opens at its start
    When the user closes the open conversation
    And the user opens the conversation "Long talk"
    Then the open conversation opens at its end, on "More 20"
    When the user closes the open conversation
    And the user goes back to the chat for "Echo"
    And the agent follows up on "Long talk" with "News"
    And the agent follows up on "Long talk" with 20 more messages
    And the user opens the inbox
    And the user opens the conversation "Long talk"
    Then the open conversation opens with "More 20" at the top
    When the user replies "My answer" in the inbox
    And the user closes the open conversation
    And the user goes back to the chat for "Echo"
    And the agent follows up on "Long talk" with 20 more messages
    And the user opens the inbox
    And the user opens the conversation "Long talk"
    Then the open conversation opens with "My answer" at the top

  Scenario: A long conversation opens at its end in a window that fills the screen
    When the agent messages the user "Long talk" asking "Part 1"
    And the agent follows up on "Long talk" with 20 long messages
    And the user opens the inbox
    And the window fills the screen
    And the user opens the conversation "Long talk"
    Then the open conversation opens at its start
    And the conversation "Long talk" opens at its end 12 times in a row

  Scenario: A message that arrives while the user is at the conversation's end is followed
    When the agent messages the user "Long talk" asking "Part 1"
    And the agent follows up on "Long talk" with 20 more messages
    And the user opens the inbox
    And the user opens the conversation "Long talk"
    And the user closes the open conversation
    And the user opens the conversation "Long talk"
    Then the open conversation opens at its end, on "More 20"
    When the user goes back to the chat for "Echo"
    And the agent follows up on "Long talk" with "First"
    Then the open conversation follows to its end, on "First"
    When the agent follows up on "Long talk" with "Second"
    Then the open conversation follows to its end, on "Second"

  Scenario: A message that arrives while the user reads above the conversation's end leaves it in place
    When the agent messages the user "Long talk" asking "Part 1"
    And the agent follows up on "Long talk" with 20 more messages
    And the user opens the inbox
    And the user opens the conversation "Long talk"
    And the user closes the open conversation
    And the user goes back to the chat for "Echo"
    And the agent follows up on "Long talk" with 20 more messages
    And the user opens the inbox
    And the user opens the conversation "Long talk"
    Then the open conversation opens with "More 20" at the top
    When the user goes back to the chat for "Echo"
    And the agent follows up on "Long talk" with "Arrived"
    Then the open conversation shows "Arrived" under the New divider
    And the open conversation still has "More 20" at the top
    When the user opens the inbox
    And the user replies "My answer" in the inbox
    Then the open conversation follows to its end, on "My answer"

  Scenario: A reply marks the conversation read, wherever the user goes next
    When the agent messages the user "The plan" asking "Part 1"
    And the agent follows up on "The plan" with 20 more messages
    And the agent messages the user "Other" asking "Which one?"
    And the user opens the inbox
    And the user opens the conversation "Other"
    And the user opens the conversation "The plan"
    And the user goes back to the chat for "Echo"
    And the agent follows up on "The plan" with "Part 2"
    And the user opens the inbox
    Then the open conversation shows "Part 2" under the New divider
    And the inbox button says "Inbox, 1 unread"
    When the user replies "Go ahead" in the inbox
    Then the open conversation has no New divider
    When the user opens the conversation "Other"
    Then the inbox lists "The plan" as read
    And the inbox button says "Inbox"
    When the user opens the conversation "The plan"
    Then the open conversation has no New divider
    And the open conversation opens at its end, on "Go ahead"
    When the user marks "New" from "Part 2"
    And the user replies "Done" in the inbox
    Then the open conversation has no New divider
    And the inbox button says "Inbox"
