@health-hub
Feature: Health Hub
  The Health Hub renders the bundled `debi health --json`, showing dependencies, credentials, config, and zsh completion.
  It opens from the Command Palette.

  Background:
    Given Devora is running with no sessions open

  @real-health @bundled-tools
  Scenario: Open the Health Hub from the Command Palette with a real health check
    Given a profile "Work" with 1 active workspaces
    And the Command Palette is open
    When the user filters commands by "health"
    Then the Command Palette should show 1 command
    When the user presses "Enter"
    And the Health Hub finishes loading
    Then the Health Hub should be visible
    And the Health Hub should show the "Required dependencies" section

  Scenario: Open the Health Hub from the Command Palette and see each of its sections
    Given a profile "Work" with 1 active workspaces
    And the Command Palette is open
    When the user filters commands by "health"
    And the user presses "Enter"
    And the Health Hub finishes loading
    Then the Health Hub should be visible
    And the Health Hub should show the "Required dependencies" section
    And the Health Hub should show the "Credentials" section
    And the Health Hub should show the "Configuration" section
    And the Health Hub should report the config file as found
    And the Health Hub should show a version

  Scenario: Re-run the health check
    Given a profile "Work" with 1 active workspaces
    And the Command Palette is open
    When the user filters commands by "health"
    And the user presses "Enter"
    And the Health Hub finishes loading
    When the health fixture version changes to "0.0.1-test"
    And the user presses "r"
    Then the Health Hub should eventually show version "0.0.1-test"
