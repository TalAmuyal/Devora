@quick-open
Feature: Quick Open and Little Dev
  Open File in the Command Palette opens Quick Open, which finds a file in the focused workspace or agent space, or by
  its path; the file it opens shows in a Little Dev window.

  Background:
    Given Devora is running with no sessions open
    And a folder holding "notes.md" and the hidden ".draft"

  Scenario: A path's file opens in Little Dev
    When the user runs "Open File…" from the Command Palette
    Then Quick Open should say "No workspace in focus: type a path starting with / or ~"
    When the user types the folder's path in Quick Open
    Then Quick Open should list "notes.md" and not ".draft"
    When the user presses "Enter"
    Then Quick Open should not be visible
    And a Little Dev window should show "notes.md"

  Scenario: Command+I shows hidden and ignored entries, and again hides them
    When the user runs "Open File…" from the Command Palette
    And the user types the folder's path in Quick Open
    Then Quick Open should list "notes.md" and not ".draft"
    When the user presses Command+I in Quick Open
    Then Quick Open should list "notes.md" and ".draft"
    When the user presses Command+I in Quick Open
    Then Quick Open should list "notes.md" and not ".draft"

  Scenario: The focused workspace's files are found fuzzily and open in Little Dev
    Given a profile "Work" with 1 active workspaces
    And a file "src/quick_open_probe.rs" in the worktree of workspace "ws-1"
    And a session is opened for workspace "ws-1" from the Hub
    When the user runs "Open File…" from the Command Palette
    And the user types "qoprobe" in Quick Open
    Then Quick Open should list "quick_open_probe.rs" and not ".draft"
    When the user presses "Enter"
    Then Quick Open should not be visible
    And a Little Dev window should show the worktree's "src/quick_open_probe.rs" of workspace "ws-1"
