Feature: Dialog keys
  In a dialog, Enter presses the focused button, so that a user who tabbed to Cancel before a destructive action doesn't confirm it.
  Ember's dialogs submit on Enter whatever has the focus, so this feature isn't shared.

  Scenario: Enter on the focused Cancel of a delete confirmation cancels it
    Given a profile "Work" with 1 active workspace with worktrees
    And a profile "Personal" with 1 active workspace with worktrees
    And the Workspace Hub is open
    When the user opens Settings from the Workspace Hub menu
    Then the Settings Hub should list 2 profiles and a New Profile row
    When the user opens the "Personal" settings detail
    And the user clicks the profile's "Delete" button
    Then a confirmation dialog should be visible
    When the user presses "Tab"
    And the user presses "Enter"
    Then no confirmation dialog should appear
    And the Settings Hub should list 2 profiles and a New Profile row
    And the global config should list 2 profiles
