Feature: The Workspace Hub's agents
  The Workspace Hub lists, creates, opens and deletes the selected profile's Agent Spaces (ADR-012), as a kind of its own beside the workspace categories.
  Agents run the core's fake Claude CLI here, never Claude itself.

  Background:
    Given an origin-backed profile "Work" with repo "api"
    And Devora is running with no sessions open

  Scenario: Ctrl+S shows the agents, opening the Workspace Hub or inside it, and a, 1 and 2 switch between the agents and the workspaces
    When the user presses Ctrl+S
    Then the Workspace Hub should show the agents
    When the user presses "1"
    Then the Workspace Hub should show the workspaces
    When the user presses Ctrl+S
    Then the Workspace Hub should show the agents
    When the user presses "2"
    Then the Workspace Hub should show the workspaces
    When the user presses "a"
    Then the Workspace Hub should show the agents

  Scenario: A new agent is created with the template's fields and opens in its tab
    Given the Workspace Hub shows the agents
    When the user opens the New Agent dialog
    Then the New Agent dialog should show the field "agent.role" from "Default"
    When the user names the new agent "Echo"
    Then the New Agent preview should contain "You are Echo and you are working with me as a general-purpose assistant."
    When the user selects the repo "api" for the new agent
    And the user creates the agent
    Then an agent tab "Echo" should be active
    And the agent "Echo" should be idle
    And the agent "Echo" should have a worktree of "api" and a memory directory

  Scenario: The first agent's tab opens at once, saying so, while the login shell is slow to answer
    Given the Workspace Hub shows the agents
    When the user opens the New Agent dialog
    And the user names the new agent "Echo"
    And the login shell is slow to answer
    And the user creates the agent
    Then an agent tab "Echo" should be active
    And the agent tab "Echo" should say it is opening
    When the login shell answers
    Then the agent "Echo" should be idle

  Scenario: The intro written in the New Agent dialog follows the agent's first line
    Given the Workspace Hub shows the agents
    When the user opens the New Agent dialog
    And the user names the new agent "Echo"
    And the user writes the new agent's own intro "You review the payments team's pull requests."
    Then the New Agent preview should contain:
      """
      You are Echo and you are working with me as a general-purpose assistant.

      You review the payments team's pull requests.

      ## The Workspace
      """

  Scenario: A template field only the form fills is required, and can be saved to the profile
    Given the profile's agent template is "{{agent.name}} works on {{team}}"
    And the Workspace Hub shows the agents
    When the user opens the New Agent dialog
    Then the New Agent dialog should require the field "team"
    When the user names the new agent "Echo"
    Then the agent can't be created yet
    When the user fills the agent field "team" with "payments"
    And the user saves the agent field "team"
    Then the profile's agent config should have the input "team" set to "payments"
    And the agent can be created

  Scenario: Deleting an open agent asks first, closes its tab, then removes it
    Given the Workspace Hub shows the agents
    And an agent "Echo" was created
    When the user deletes the agent "Echo"
    And the user confirms the dialog
    Then the Workspace Hub should list no agents
    And there should be 0 sessions
    And the agent space "Echo" should not exist

  Scenario: An open agent's row shows the status its tab shows, and a closed agent's row shows none
    Given the Workspace Hub shows the agents
    And an agent "Echo" was created
    Then the Workspace Hub should show the agent "Echo" as "idle"
    When the user closes the agent "Echo"
    And the Workspace Hub shows the agents
    Then the Workspace Hub should show the agent "Echo" with no status

  Scenario: An open agent is paused on quit and resumed on the next launch
    Given the Workspace Hub shows the agents
    And an agent "Echo" was created
    When Sapphire is quit and relaunched
    Then an agent tab "Echo" should be active
    And the agent "Echo" should be idle

  Scenario: Unchecking "Include coding instructions" replaces Claude Code's system prompt
    Given the Workspace Hub shows the agents
    When the user opens the New Agent dialog
    And the user names the new agent "Echo"
    And the user unchecks including coding instructions
    And the user creates the agent
    Then the agent "Echo" should be idle
    And Claude should have been launched with the instructions as its whole system prompt

  Scenario: The New Agent dialog starts with opus and leaves the effort to Claude Code when none is set
    Given the Workspace Hub shows the agents
    When the user opens the New Agent dialog
    And the user names the new agent "Echo"
    Then the New Agent dialog should start with the model "opus" and Claude Code's default effort
    And the New Agent dialog should say the space is created at "agent-spaces/Echo" in the profile
    When the user creates the agent
    Then the agent "Echo" should be idle
    And Claude should have been launched with the model "opus" and no effort

  Scenario: The model field suggests the models Claude Code offers, and any other name still works
    Given the Workspace Hub shows the agents
    When the user opens the New Agent dialog
    And the user names the new agent "Echo"
    Then the New Agent model field should suggest, in order:
      | section   | name                   | stores                    |
      | Aliases   | Fable (currently 5.1)  | fable                     |
      | Aliases   | Opus (currently 5.5)   | opus                      |
      | Aliases   | Sonnet (currently 5.5) | sonnet                    |
      | Aliases   | Haiku (currently 5.5)  | haiku                     |
      | Model IDs | Fable 5.1              | claude-fable-5-1          |
      | Model IDs | Fable 5                | claude-fable-5            |
      | Model IDs | Opus 5.5               | claude-opus-5-5           |
      | Model IDs | Opus 5                 | claude-opus-5             |
      | Model IDs | Sonnet 5.5             | claude-sonnet-5-5         |
      | Model IDs | Sonnet 5               | claude-sonnet-5           |
      | Model IDs | Haiku 5.5              | claude-haiku-5-5          |
      | Model IDs | Opus 4.8               | claude-opus-4-8           |
      | Model IDs | Opus 4.7               | claude-opus-4-7           |
      | Model IDs | Opus 4.6               | claude-opus-4-6           |
      | Model IDs | Sonnet 4.6             | claude-sonnet-4-6         |
      | Model IDs | Haiku 4.5              | claude-haiku-4-5-20251001 |
    And the New Agent model note should read "Suggestions from Claude Code 2.1.312. Any model name works."
    When the user types "" as the new agent's model
    Then the New Agent model note should read "Required: pick a model or type its name."
    And the New Agent dialog should not allow Create
    When the user types "my-proxy-model" as the new agent's model
    Then the New Agent model note should read "Any model name works."
    When the user creates the agent
    Then the agent "Echo" should be idle
    And Claude should have been launched with the model "my-proxy-model" and no effort

  Scenario: A model the config describes goes by its name, in the model field and for the replies it answers
    Given Claude Code also offers the models "example.zeta-2[1m]" and "example.eta-1"
    And the User Defaults describe the model "example.zeta-2[1m]" as "Zeta 2", of the family "zeta" version "2", answering as "zeta-2-serving-v1"
    And the Workspace Hub shows the agents
    When the user opens the New Agent dialog
    And the user names the new agent "Echo"
    Then the New Agent model field should suggest first, among the model IDs, "Zeta 2" storing "example.zeta-2[1m]"
    And the New Agent model field should suggest last, among the model IDs, "example.eta-1" storing "example.eta-1"
    When the user types "example.zeta-2[1m]" as the new agent's model
    And the user creates the agent
    Then the agent "Echo" should be idle
    When the user sends the agent prompt "model:zeta-2-serving-v1"
    Then the agent model widget shows "Zeta 2", as the model it is set to
    And the agent model widget's tooltip gives the reply's own name "zeta-2-serving-v1"

  Scenario: A chosen model and effort are what Claude is launched with
    Given the Workspace Hub shows the agents
    When the user opens the New Agent dialog
    And the user names the new agent "Echo"
    And the user sets the new agent's model to "sonnet" and its effort to "high"
    And the user creates the agent
    Then the agent "Echo" should be idle
    And Claude should have been launched with the model "sonnet" and the effort "high"
