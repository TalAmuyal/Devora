Feature: Prompt sections
  An agent's instructions are its template's prompt sections, in order; the sections come from inventories, global and
  per profile, so an edit to one reaches every agent whose template lists it, as any change to its instructions does.

  Scenario: A section written on the page reaches a new agent through its template, in the template's order, and an edit to it waits for the agent's next session
    Given an origin-backed profile "Work" with repo "api"
    And the profile has the prompt template "Reviewing" with:
      """
      extends: built-in/Devora
      Review
      Style
      """
    And Devora is running with no sessions open
    And the Workspace Hub shows the agents
    When the user writes the profile prompt section "Style" with "## Style\n\nPlain words."
    And the user writes the profile prompt section "Review" with "## Review\n\nRead it whole."
    And the user opens the New Agent dialog
    And the user names the new agent "Echo"
    And the user picks the profile template "Reviewing" for the new agent
    Then the New Agent preview should contain:
      """
      ## Review

      Read it whole.

      ## Style

      Plain words.
      """
    When the user creates the agent
    Then an agent tab "Echo" should be active
    When the user sends the agent prompt "Review PR 610, please."
    Then the agent chat shows no instructions change
    When the user writes the profile prompt section "Review" with "## Review\n\nRead it twice."
    Then the agent chat shows its instructions changed
