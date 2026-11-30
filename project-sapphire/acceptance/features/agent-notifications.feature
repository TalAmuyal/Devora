Feature: Agent notifications
  Devora queues the events meant for an agent and delivers them itself, as one prompt, once the agent is idle.

  Background:
    Given an origin-backed profile "Work" with repo "api"
    And Devora is running with no sessions open
    And the Agent Hub is open
    And an agent "Echo" was created
    When the user opens the chat for "Echo"

  Scenario: Notifications reach an idle agent as one batch, which it answers
    When the notification "CI passed" about "PR #7" arrives for "Echo"
    And the notification "merged" about "PR #7" arrives for "Echo"
    Then the agent transcript contains "Devora delivered 2 notifications to the agent"
    And the agent transcript contains "CI passed"
    And the agent transcript has a "chat-assistant" item
    And the agent was sent 1 batch of notifications

  Scenario: A notification waits for a busy agent's turn to end
    When the agent starts a turn of its own
    And the notification "CI passed" about "PR #7" arrives for "Echo"
    And the notifications' countdown has ended
    Then the agent was sent 0 batches of notifications
    When the agent's own turn ends
    Then the agent transcript contains "Devora delivered 1 notification to the agent"

  Scenario: Notifications for a paused agent wait, also across a restart, and arrive together when it resumes
    When the user requests Pause in the agent chat
    Then the agent chat is paused
    When the notification "CI passed" about "PR #7" arrives for "Echo"
    And Sapphire is quit and relaunched
    And the notification "merged" about "PR #7" arrives for "Echo"
    And the notifications' countdown has ended
    Then the agent was sent 0 batches of notifications
    When the user resumes the agent chat
    Then the agent transcript contains "Devora delivered 2 notifications to the agent"
    And the agent was sent 1 batch of notifications
