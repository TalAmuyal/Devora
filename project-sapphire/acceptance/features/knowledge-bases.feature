Feature: Knowledge bases
  A profile's knowledge bases are repos or folders where the team keeps what every agent should know.
  New agents start with a worktree of each repo base, and their instructions list each base with its purpose and how to contribute.

  Background:
    Given a profile "Work" with repos "api, notes"
    And a folder "handbook" beside the profile
    And Devora is running with no sessions open

  Scenario: A profile's knowledge bases are listed in a new agent's instructions
    Given the Workspace Hub is open
    When the user opens Settings from the Workspace Hub menu
    And the user opens the "Work" settings detail
    And the user adds the repo "notes" as a knowledge base for "Shared rules"
    And the user adds the folder "handbook" as a knowledge base for "The handbook"
    Then the Knowledge Bases card should list "notes (repo)" with "Open a PR; a maintainer merges it."
    And the Knowledge Bases card should list the folder "handbook" with "Read only; ask me to change it."
    When the user presses "q"
    And the Workspace Hub shows the agents
    And the user opens the New Agent dialog
    And the user names the new agent "Echo"
    Then the new agent's repo "notes" should be checked
    And the New Agent preview should contain:
      """
      - `./notes`, a repo.
      	- Purpose: Shared rules.
      	- To contribute: Open a PR; a maintainer merges it.
      """
    And the New Agent preview should list the folder "handbook" at its path
    When the user selects the repo "notes" for the new agent
    Then the New Agent preview should not contain "`./notes`"
    And the New Agent preview should list the folder "handbook" at its path
