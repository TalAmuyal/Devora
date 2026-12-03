Feature: Agent subscriptions
  An agent asks Devora to watch something for it, through the tools Devora serves it, and hears of it by a notification.

  Background:
    Given an origin-backed profile "Work" with repo "api"
    And Devora is running with no sessions open
    And the Agent Hub is open
    And an agent "Echo" was created
    When the user opens the chat for "Echo"

  Scenario: What a subscribed command prints reaches the agent as a notification
    When the agent subscribes to the command "echo CI passed" about "PR #7"
    Then the agent transcript contains "Devora delivered 1 notification to the agent"
    And the agent transcript contains "CI passed"
    And the agent was sent 1 batch of notifications

  Scenario: A subscription works again after the agent was paused and resumed
    When the agent subscribes to the command "echo CI passed" about "PR #7"
    Then the agent was sent 1 batch of notifications
    When the user requests Pause in the agent chat
    Then the agent chat is paused
    When the user resumes the agent chat
    Then the agent was sent 2 batches of notifications

  Scenario: A subscribed pull request's review, push, CI result and merge reach the agent
    When the agent subscribes to the pull request "o/r#7" about "PR #7"
    And "reviewer" approves the pull request saying "Ship it."
    Then the agent transcript contains "review (approved) by reviewer: Ship it."
    And the agent was sent 1 batch of notifications
    When a commit is pushed to the pull request and its CI passes
    Then the agent transcript contains "pushed bbbbbbb"
    And the agent transcript contains "CI passed"
    And the agent was sent 2 batches of notifications
    When the pull request is merged
    Then the agent was sent 3 batches of notifications
    And the agent transcript contains "merged"
