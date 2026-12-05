Feature: User inbox
  An agent messages its user through the tool Devora serves it; the user's reply goes into the conversation, and the
  agent hears of it by a notification and reads it.

  Background:
    Given an origin-backed profile "Work" with repo "api"
    And Devora is running with no sessions open
    And the Agent Hub is open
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
