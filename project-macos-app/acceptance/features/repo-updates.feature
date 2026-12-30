Feature: Parent clone updates
  One app-wide setting controls the periodic worker, and a manual round respects Global Pause.
  A round also tells agents of new commits in their knowledge bases.

  Background:
    Given an origin-backed profile "Work" with repo "api"
    And the Workspace Hub is open
    When the user opens Settings from the Workspace Hub
    Then the Settings Hub should be visible

  Scenario: Periodic settings are global and keep their numeric type
    When the user opens the "User Defaults" settings detail
    And the user switches "repo-update.enabled" to "Default"
    Then the setting "repo-update.enabled" should show the hint "→ on"
    And the setting "repo-update.interval-minutes" should show the hint "→ 60"
    When the user switches "repo-update.enabled" to "Off"
    And the user sets "repo-update.interval-minutes" to "15"
    Then the updater config stores interval 15 and enabled false
    When the user opens the "Work" settings detail
    And the user sets "repo-update.interval-minutes" to "20"
    Then the updater config stores interval 20 and enabled false
    And the profile "Work" config should not have "repo-update"

  Scenario: A manual round runs while periodic updates are off and waits for Global Pause
    When the user opens the "User Defaults" settings detail
    And the user switches "repo-update.enabled" to "Off"
    Given the parent clone "api" is detached and its current commit is recorded
    And the upstream of parent clone "api" advances without changing its checkout
    When the user globally pauses Devora
    And the user requests a repo update round from the palette
    Then the manual repo update request is logged
    And the parent clone "api" is still at its recorded commit
    When the user toggles Global Pause from the palette
    Then the parent clone "api" reaches the new origin commit
    Given the origin of repo "api" is gone
    When the user requests a repo update round from the palette
    Then the repo update failure is logged without an error banner

  Scenario: An agent is told of new commits in a knowledge base it has a worktree of
    When the user opens the "Work" settings detail
    And the user adds the repo "api" as a knowledge base for "Shared rules"
    And the user presses "q"
    And the Workspace Hub shows the agents
    And the user opens the New Agent dialog
    And the user names the new agent "Echo"
    And the user creates the agent
    Then the agent "Echo" should be idle
    Given the upstream of parent clone "api" advances without changing its checkout
    When the user requests a repo update round from the palette
    Then the agent transcript contains "1 commit behind origin/main. Changed: updated.txt."
    And the agent was sent 1 batch of notifications
