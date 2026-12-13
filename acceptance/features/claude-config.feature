@claude-config
Feature: Claude launch configuration
  Devora resolves the Claude Code default model, model tiers, effort level, permission mode, and command from user/profile config (profile → user → Devora default, per key) and injects them into session shells as environment variables: the ANTHROPIC_* vars (default model + model tiers) are read by Claude Code natively, while the DEVORA_CCC_* vars are for `ccc`, which turns the effort and permission mode into `--effort` / `--permission-mode` flags and runs the command in place of `claude`.
  A setting can be a value, None (omit the var so Claude Code uses its default), or unset (fall through).
  Values use a `:value:` sentinel so an omitted var shows as `::`.
  The settings are edited in the Settings Hub through the "Claude Launch Settings" card.

  Background:
    Given Devora is running with no sessions open

  Scenario: A configured model tier is exported to the session shell
    Given the global config sets the Claude "opus-model" to "claude-fable-5"
    When a new session is created
    And "echo OPUS=:$ANTHROPIC_DEFAULT_OPUS_MODEL:" is typed in the terminal
    Then the terminal should contain "OPUS=:claude-fable-5:"

  Scenario: The configured effort level is exported for ccc
    Given the global config sets the Claude "effort" to "max"
    When a new session is created
    And "echo EFFORT=:$DEVORA_CCC_EFFORT:" is typed in the terminal
    Then the terminal should contain "EFFORT=:max:"

  Scenario: A model tier set to None is left unset
    Given the global config sets the Claude "haiku-model" to None
    When a new session is created
    And "echo HAIKU=:$ANTHROPIC_DEFAULT_HAIKU_MODEL:" is typed in the terminal
    Then the terminal should contain "HAIKU=::"

  Scenario: Unset settings fall back to the Devora defaults, and leave the model tiers to Claude Code
    When a new session is created
    And "echo DEFAULTS=:$ANTHROPIC_DEFAULT_OPUS_MODEL:$DEVORA_CCC_EFFORT:" is typed in the terminal
    Then the terminal should contain "DEFAULTS=::medium:"

  Scenario: The default model is exported as opusplan by default
    When a new session is created
    And "echo MODEL=:$ANTHROPIC_MODEL:" is typed in the terminal
    Then the terminal should contain "MODEL=:opusplan:"

  Scenario: The permission mode is exported for ccc, defaulting to plan
    When a new session is created
    And "echo PM=:$DEVORA_CCC_PERMISSION_MODE:" is typed in the terminal
    Then the terminal should contain "PM=:plan:"

  Scenario: A configured permission mode is exported for ccc
    Given the global config sets the Claude "permission-mode" to "acceptEdits"
    When a new session is created
    And "echo PM=:$DEVORA_CCC_PERMISSION_MODE:" is typed in the terminal
    Then the terminal should contain "PM=:acceptEdits:"

  Scenario: A permission mode set to None is left unset
    Given the global config sets the Claude "permission-mode" to None
    When a new session is created
    And "echo PM=:$DEVORA_CCC_PERMISSION_MODE:" is typed in the terminal
    Then the terminal should contain "PM=::"

  Scenario: The Claude Code command is exported for ccc, defaulting to claude
    When a new session is created
    And "echo COMMAND=:$DEVORA_CCC_COMMAND:" is typed in the terminal
    Then the terminal should contain "COMMAND=:claude:"

  Scenario: A configured Claude Code command is exported for ccc
    Given the global config sets the Claude "command" to "claude-gateway"
    When a new session is created
    And "echo COMMAND=:$DEVORA_CCC_COMMAND:" is typed in the terminal
    Then the terminal should contain "COMMAND=:claude-gateway:"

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
