@claude-config
Feature: Claude launch configuration
  Devora resolves the Claude Code default model, model tiers, effort level, permission mode and command from user/profile config (profile → user → Devora default, per key).
  A session's terminal exports the model settings as the ANTHROPIC_* variables Claude Code reads itself, when the terminal opens.
  `ccc` reads the settings from the config at each run: the effort and the permission mode become --effort / --permission-mode flags, the command runs in place of `claude`, and the model settings are set afresh on the process, so a Settings change reaches the next `ccc` in a terminal that is already open.
  A setting can be a value, None (omit it, so Claude Code uses its default), or unset (fall through).
  Values in the terminal use a `:value:` sentinel so an omitted variable shows as `::`.
  What `ccc` starts is checked through a stand-in for Claude Code, which notes each run with the name it was called by and its arguments.
  The settings are edited in the Settings Hub through the "Claude Launch Settings" card.

  Background:
    Given Devora is running with no sessions open

  Scenario: A configured model tier is exported to the session shell
    Given the global config sets the Claude "opus-model" to "claude-fable-5"
    When a new session is created
    And "echo OPUS=:$ANTHROPIC_DEFAULT_OPUS_MODEL:" is typed in the terminal
    Then the terminal should contain "OPUS=:claude-fable-5:"

  Scenario: A model tier set to None is left unset
    Given the global config sets the Claude "haiku-model" to None
    When a new session is created
    And "echo HAIKU=:$ANTHROPIC_DEFAULT_HAIKU_MODEL:" is typed in the terminal
    Then the terminal should contain "HAIKU=::"

  Scenario: The default model is exported as opusplan by default
    When a new session is created
    And "echo MODEL=:$ANTHROPIC_MODEL:" is typed in the terminal
    Then the terminal should contain "MODEL=:opusplan:"

  Scenario: Unset model tiers are left to Claude Code
    When a new session is created
    And "echo OPUS=:$ANTHROPIC_DEFAULT_OPUS_MODEL:" is typed in the terminal
    Then the terminal should contain "OPUS=::"

  Scenario: The configured effort level reaches Claude Code
    Given a stand-in for Claude Code is installed
    And the global config sets the Claude "effort" to "max"
    When a new session is created
    And ccc is run in the terminal
    Then Claude Code was started with "--effort max"

  Scenario: An unset effort level starts Claude Code at Devora's default
    Given a stand-in for Claude Code is installed
    When a new session is created
    And ccc is run in the terminal
    Then Claude Code was started with "--effort medium"

  Scenario: The permission mode reaches Claude Code, defaulting to plan
    Given a stand-in for Claude Code is installed
    When a new session is created
    And ccc is run in the terminal
    Then Claude Code was started with "--permission-mode plan"

  Scenario: A configured permission mode reaches Claude Code
    Given a stand-in for Claude Code is installed
    And the global config sets the Claude "permission-mode" to "acceptEdits"
    When a new session is created
    And ccc is run in the terminal
    Then Claude Code was started with "--permission-mode acceptEdits"

  Scenario: A permission mode set to None starts Claude Code with no permission mode
    Given a stand-in for Claude Code is installed
    And the global config sets the Claude "permission-mode" to None
    When a new session is created
    And ccc is run in the terminal
    Then Claude Code was started without "--permission-mode"

  Scenario: The Claude Code command defaults to claude
    Given a stand-in for Claude Code is installed
    When a new session is created
    And ccc is run in the terminal
    Then Claude Code was started as "claude"

  Scenario: A configured Claude Code command is what ccc runs
    Given a stand-in for Claude Code is installed
    And the global config sets the Claude "command" to "claude-gateway"
    When a new session is created
    And ccc is run in the terminal
    Then Claude Code was started as "claude-gateway"

  Scenario: A Settings change reaches the next ccc in a terminal that is already open
    Given a stand-in for Claude Code is installed
    And the global config sets the Claude "effort" to "max"
    When a new session is created
    And ccc is run in the terminal
    Then Claude Code was started with "--effort max"
    When the global config sets the Claude "effort" to "low"
    And ccc is run in the terminal
    Then Claude Code was started with "--effort low"

  Scenario: A model tier suggests every model Claude Code offers by its version, newest major first, then by tier
    Given a profile "Work" with 1 active workspaces
    And the Workspace Hub is open
    When the user opens Settings from the Workspace Hub menu
    Then the Settings Hub should be visible
    When the user opens the "User Defaults" settings detail
    And the user switches Claude "opus-model" to "Custom"
    Then Claude "opus-model" should suggest the model IDs, in order:
      | claude-fable-5-1          |
      | claude-fable-5            |
      | claude-opus-5-5           |
      | claude-opus-5             |
      | claude-sonnet-5-5         |
      | claude-sonnet-5           |
      | claude-haiku-5-5          |
      | claude-opus-4-8           |
      | claude-opus-4-7           |
      | claude-opus-4-6           |
      | claude-sonnet-4-6         |
      | claude-haiku-4-5-20251001 |

  Scenario: Setting the effort level from the Settings Hub
    Given a profile "Work" with 1 active workspaces
    And the Workspace Hub is open
    When the user opens Settings from the Workspace Hub menu
    Then the Settings Hub should be visible
    When the user opens the "User Defaults" settings detail
    And the user sets the effort level to "low"
    Then the global config should have the Claude "effort" set to "low"

  Scenario: Turning off the default model from the Settings Hub
    Given a profile "Work" with 1 active workspaces
    And the Workspace Hub is open
    When the user opens Settings from the Workspace Hub menu
    Then the Settings Hub should be visible
    When the user opens the "User Defaults" settings detail
    And the user turns the default model off
    Then the global config should have the Claude "default-model" set to None

  Scenario: Setting the permission mode from the Settings Hub
    Given a profile "Work" with 1 active workspaces
    And the Workspace Hub is open
    When the user opens Settings from the Workspace Hub menu
    Then the Settings Hub should be visible
    When the user opens the "User Defaults" settings detail
    And the user sets the permission mode to "acceptEdits"
    Then the global config should have the Claude "permission-mode" set to "acceptEdits"
