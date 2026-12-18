Feature: Agent settings at global and profile scopes
  The Agent card edits saved configuration and shows each effective value's source.

  Background:
    Given a profile "Work" with 1 active workspaces
    And the Workspace Hub is open
    When the user opens Settings from the Workspace Hub menu
    Then the Settings Hub should be visible
    And the user opens the "Agent Prompt" settings section

  Scenario: A typed percentage inherits and returns to its global value
    When the user opens the "User Defaults" settings detail
    Then the setting "agent.compact-threshold" should show the hint "40 · Devora default"
    When the user sets "agent.compact-threshold" to "65"
    Then the global config should store the Agent percentage 65
    When the user opens the "Work" settings detail
    Then the setting "agent.compact-threshold" should show the hint "65 · User Defaults"
    When the user sets "agent.compact-threshold" to "90"
    Then the profile "Work" config should store the Agent percentage 90
    When the user switches "agent.compact-threshold" to "Default"
    Then the setting "agent.compact-threshold" should show the hint "65 · User Defaults"

  Scenario: Multiline and empty values remain explicit until Default is selected
    When the user opens the "User Defaults" settings detail
    And the user saves Agent setting "agent.role" with text:
      """
      First paragraph

      Second paragraph
      """
    Then the global Agent setting "role" should contain exactly:
      """
      First paragraph

      Second paragraph
      """
    When the user opens the "Work" settings detail
    And the user sets "agent.role" to ""
    Then the profile "Work" config should have "agent.role" set to ""
    When the user switches "agent.role" to "Default"
    Then the profile "Work" config should not have "agent.role"
    When Sapphire is quit and relaunched
    And the user opens Settings from the Workspace Hub menu
    And the user opens the "User Defaults" settings detail
    Then the global Agent setting "role" should contain exactly:
      """
      First paragraph

      Second paragraph
      """

  Scenario: Template paths resolve relative to the file defining them
    When the user opens the "User Defaults" settings detail
    And the user sets "agent.template-file" to "templates/global.md"
    Then the global config should have "agent.template-file" set to "templates/global.md"
    When the user opens the "Work" settings detail
    Then the Agent template path should resolve relative to the global config as "templates/global.md"
    When the user sets "agent.template-file" to "templates/profile.md"
    Then the Agent template path should resolve relative to profile "Work" as "templates/profile.md"

  Scenario: Literal input keys can be overridden, inherited and renamed
    When the user opens the "User Defaults" settings detail
    And the user adds Agent input "repo.notes" with value "global notes"
    Then the global Agent input "repo.notes" should equal "global notes"
    When the user opens the "Work" settings detail
    Then Agent input "repo.notes" should show "global notes" from "User Defaults"
    When the user saves Agent input "repo.notes" as "repo.notes" with value "profile notes"
    Then the profile "Work" Agent input "repo.notes" should equal "profile notes"
    When the user defaults Agent input "repo.notes"
    Then Agent input "repo.notes" should show "global notes" from "User Defaults"
    When the user opens the "User Defaults" settings detail
    And the user saves Agent input "repo.notes" as "repo.renamed" with value "renamed notes"
    Then the global Agent input "repo.renamed" should equal "renamed notes"
    And Agent input "repo.notes" should be absent

  Scenario: Invalid percentages and reserved input keys leave saved values intact
    When the user opens the "User Defaults" settings detail
    And the user sets "agent.compact-threshold" to "65"
    Then the global config should store the Agent percentage 65
    When the user types "91" into "agent.compact-threshold"
    Then the setting "agent.compact-threshold" should say "From 10% to 90%" and offer no Save
    And the global config should store the Agent percentage 65
    When the user adds Agent input "agent.role" with value "wrong field"
    Then the recorded errors should include "named placeholders have their own Agent settings fields"
    And Agent input "agent.role" should be absent

  Scenario: The profile preview follows saved settings and leaves drafts local
    Given profile "Work" has a prompt template with text:
      """
      Saved role is {{agent.role}}.
      """
    When the user opens the "User Defaults" settings detail
    Then the Agent prompt preview should not be shown
    When the user sets "agent.role" to "global role"
    Then the global config should have "agent.role" set to "global role"
    When the user opens the "Work" settings detail
    And the user sets "agent.template-file" to "preview.md"
    Then the saved Agent prompt preview should contain "Saved role is global role."
    When the user drafts Agent setting "agent.role" as "local draft"
    Then the saved Agent prompt preview should contain "Saved role is global role."
    When the user saves Agent setting "agent.role"
    Then the saved Agent prompt preview should contain "Saved role is local draft."
    When the user switches "agent.role" to "Default"
    Then the saved Agent prompt preview should contain "Saved role is global role."

  Scenario: Preview explains creation errors inline and recovers after an input save
    Given profile "Work" has a prompt template with text:
      """
      Required input is {{required.value}}.
      """
    When the user opens the "Work" settings detail
    And the user sets "agent.template-file" to "preview.md"
    Then the Agent prompt preview error should include "required.value"
    When the user adds Agent input "required.value" with value "provided"
    Then the saved Agent prompt preview should contain "Required input is provided."
