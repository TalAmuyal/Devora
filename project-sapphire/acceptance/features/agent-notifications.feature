Feature: Agent notifications
  Devora queues the events meant for an agent and delivers them itself, as one prompt, once the agent is idle.

  Background:
    Given an origin-backed profile "Work" with repo "api"
    And Devora is running with no sessions open
    And the Workspace Hub shows the agents
    And an agent "Echo" was created
    When the user opens the chat for "Echo"

  Scenario: A notification reaches an idle agent, which answers it
    When the notification "CI passed" about "PR #7" arrives for "Echo"
    Then the agent transcript contains "Devora delivered 1 notification to the agent"
    And the agent transcript contains "CI passed"
    And the agent transcript has a "chat-assistant" item
    And the agent was sent 1 batch of notifications

  # Both arrive while nothing can be delivered, so that they are one batch doesn't depend on how fast they come.
  Scenario: Notifications wait for a busy agent's turn to end, and arrive together
    When the agent starts a turn of its own
    And the notification "CI passed" about "PR #7" arrives for "Echo"
    And the notification "merged" about "PR #7" arrives for "Echo"
    And the notifications' countdown has ended
    Then the agent was sent 0 batches of notifications
    When the agent's own turn ends
    Then the agent transcript contains "Devora delivered 2 notifications to the agent"
    And the agent was sent 1 batch of notifications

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

  Scenario: The user drops a paused agent's queued notification, and the agent never gets it
    When the user requests Pause in the agent chat
    Then the agent chat is paused
    When the notification "CI failed" about "PR #7" arrives for "Echo"
    And the notification "CI passed" about "PR #7" arrives for "Echo"
    Then the agent's inbox widget reads "2 queued"
    When the user drops the queued notification "CI failed"
    Then the agent's inbox widget reads "1 queued"
    When the user resumes the agent chat
    Then the agent transcript contains "Devora delivered 1 notification to the agent"
    And the agent transcript contains "CI passed"
    And the agent transcript does not contain "CI failed"
    And the agent was sent 1 batch of notifications
