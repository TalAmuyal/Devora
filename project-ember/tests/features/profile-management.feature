Feature: Profile management
  Profiles can be created, registered, switched, and deleted in Devora-Ember:
  via the first-run welcome card, the Settings Hub overlay (from the hub's
  burger menu), and the command palette.
  The first-run welcome and the dropdown's "New Profile…" are in `acceptance/features/first-run-and-new-profile.feature`, the Settings Hub's profile scenarios (but for its d key's, below) in `acceptance/features/settings-hub-profiles.feature`, and the palette's profile commands in `acceptance/features/command-palette.feature`, all shared with Sapphire.

  Scenario: Hub profile dropdown items are clickable at their on-screen position
    Given a profile "Work" with 1 active workspaces
    And the Workspace Hub is open
    When the user clicks the profile dropdown
    Then the profile dropdown should list profile "Work"
    And the profile dropdown items should be clickable at their on-screen position

  # The hub stays alive beneath Settings, so its filter is preserved across the round-trip.
  # Ember's key steps leave the filter field before pressing, which Sapphire's don't, so this one isn't shared.
  Scenario: Hub filter text survives a round-trip through Settings
    Given a profile "Work" with 3 active workspaces
    And the Workspace Hub is open
    When the user filters workspaces by "Task 2"
    Then the Workspace Hub should show 1 workspace items
    When the user opens Settings from the Workspace Hub menu
    Then the Settings Hub should be visible
    When the user presses "q"
    Then the Workspace Hub overlay should be present
    And the Workspace Hub should show 1 workspace items

  # The modal barrier stops a second "d" from reaching the Settings Hub, so no second dialog stacks.
  # Only Ember's Settings Hub has keys of its own (Sapphire's takes clicks), so this one isn't shared.
  Scenario: Pressing d again over the delete confirmation opens only one dialog
    Given a profile "Work" with 1 active workspace with worktrees
    And a profile "Personal" with 1 active workspace with worktrees
    And the Workspace Hub is open
    When the user opens Settings from the Workspace Hub menu
    Then the Settings Hub should list 2 profiles and a New Profile row
    When the user presses "j"
    And the user presses "d"
    Then a confirmation dialog should be visible
    When the user presses "d"
    Then exactly 1 confirmation dialog should be visible
