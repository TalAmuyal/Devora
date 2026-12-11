Feature: An agent's GitHub identity
  The user sets who an agent acts as on GitHub, in a sheet of steps: when creating the agent, or later from its chat's
  More menu. The secret is a file of the user's alone or a keychain item; a pasted one goes straight to the keychain.

  Background:
    Given an origin-backed profile "Work" with repo "api"
    And Devora is running with no sessions open
    And the Workspace Hub shows the agents

  Scenario: A new agent is created acting as a token kept in a file of the user's alone
    Given a GitHub token file "token" readable only by the user
    When the user opens the New Agent dialog
    And the user names the new agent "Echo"
    And the user sets the new agent's GitHub identity to the token in "token"
    Then the New Agent dialog says the agent acts as a token from "token"
    When the user creates the agent
    Then the agent chat says the agent acts as a token from "token"

  Scenario: An agent's token is pasted into the keychain from its chat, checked against GitHub, and saved
    Given GitHub knows the token "ghp_pasted_for_echo" as "helper"
    And an agent "Echo" was created
    When the user opens the chat for "Echo"
    And the user opens the GitHub identity sheet from the agent chat
    And the user chooses a token in the keychain and pastes "ghp_pasted_for_echo"
    Then the GitHub identity sheet holds nothing pasted and names a new keychain item "devora-github" for "Echo"
    And the GitHub identity sheet says pushes use it from the agent's next launch
    When the user checks the GitHub identity
    Then the GitHub identity check says it acts as "helper"
    When the user saves the GitHub identity
    Then the agent chat says the agent acts as the token pasted last

  Scenario: A secret file others can read is refused with its reason, and nothing is saved
    Given a GitHub token file "open-token" readable by others
    And an agent "Echo" was created
    When the user opens the chat for "Echo"
    And the user opens the GitHub identity sheet from the agent chat
    And the user chooses a token in the file "open-token"
    And the user saves the GitHub identity
    Then the GitHub identity sheet refuses it, saying "chmod 600"
    When the user cancels the GitHub identity sheet
    Then the agent chat says the agent acts as "Acts as you"

  Scenario: Removing the identity says Devora's keychain item stays, and the agent acts as the user again
    Given an agent "Echo" was created
    When the user opens the chat for "Echo"
    And the user opens the GitHub identity sheet from the agent chat
    And the user chooses a token in the keychain and pastes "ghp_removed_later"
    And the user saves the GitHub identity
    And the user opens the GitHub identity sheet from the agent chat
    And the user chooses to act as themselves on GitHub
    Then the GitHub identity sheet says Devora's keychain item stays
    When the user saves the GitHub identity
    Then the agent chat says the agent acts as "Acts as you"

  Scenario: A secret pasted and then given up leaves the agent's identity and its keychain item as they were
    Given GitHub knows the token "ghp_in_force" as "helper"
    And an agent "Echo" was created
    When the user opens the chat for "Echo"
    And the user opens the GitHub identity sheet from the agent chat
    And the user chooses a token in the keychain and pastes "ghp_in_force"
    And the user saves the GitHub identity
    And the user opens the GitHub identity sheet from the agent chat
    And the user chooses a token in the keychain and pastes "ghp_given_up"
    And the user cancels the GitHub identity sheet
    Then the agent chat says the agent acts as the token pasted first
    When the user opens the GitHub identity sheet from the agent chat
    And the user checks the GitHub identity
    Then the GitHub identity check says it acts as "helper"
    When the user names the keychain item the given-up paste went into
    And the user saves the GitHub identity
    Then the GitHub identity sheet refuses it, saying "there is no keychain item"
    When the user cancels the GitHub identity sheet
    Then the agent chat says the agent acts as the token pasted first
