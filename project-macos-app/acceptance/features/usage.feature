@usage
Feature: Usage
  Devora counts how often each Command Palette command is run, per day and on this Mac only, and the Usage page shows
  the counts. A command run by its shortcut isn't counted.

  Background:
    Given Devora is running with no sessions open
    And a profile "Work" with 1 active workspaces

  Scenario: Runs from the palette are counted, a shortcut's isn't, and Reset clears the counts
    When the user runs "Workspace Hub" from the Command Palette
    And the user runs "Workspace Hub" from the Command Palette
    And no overlay is open
    And the user presses Ctrl+S
    And the user runs "Usage" from the Command Palette
    Then the Usage page should show "Workspace Hub" run 2, 2 and 2 times, last "Today"
    And the Usage page should show "Usage" run 1, 1 and 1 times, last "Today"
    And the Usage page should show "Health Hub" run 0, 0 and 0 times, last "Never"
    And the Usage page should list "Workspace Hub" first
    When the user presses "x"
    Then a confirmation dialog should be visible
    When the user confirms the dialog
    Then the Usage page should show "Workspace Hub" run 0, 0 and 0 times, last "Never"
    And the Usage page should show "Usage" run 0, 0 and 0 times, last "Never"
