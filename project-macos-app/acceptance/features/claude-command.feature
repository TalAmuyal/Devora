@claude-command
Feature: The Claude Code command
  A profile's agents run Claude Code through the command its Claude Launch Settings name, `claude` unless set.
  Each agent keeps the command it was created with, and looks it up again at every launch.

  Background:
    Given an origin-backed profile "Work" with repo "api"
    And Devora is running with no sessions open
    And the Workspace Hub shows the agents

  Scenario: A new agent runs the profile's command, and an agent made before it keeps its own
    Given an agent "Echo" was created
    And the command "claude-gateway" is installed
    And the profile "Work" runs Claude Code through the command "claude-gateway"
    When the user closes the agent "Echo" and opens it again
    Then the agent "Echo" should be idle
    And the agent "Echo" should run claude itself
    Given the Workspace Hub shows the agents
    And an agent "Foxtrot" was created
    When the user opens the chat for "Foxtrot"
    Then the agent "Foxtrot" should be idle
    And the agent "Foxtrot" should run through the command

  Scenario: A launch that fails says why in the chat, and Retry launches the agent once it's fixed
    Given the profile "Work" runs Claude Code through the command "claude-gateway"
    And an agent "Echo" was created
    Then the agent chat should say its launch failed: "isn't a file you can run."
    And no error banners should be visible
    When the command "claude-gateway" is installed, but is not Claude Code
    And the user retries the agent's launch
    Then the agent chat should say its launch failed: "didn't answer --version as Claude Code does"
    When the command "claude-gateway" is installed
    And the user retries the agent's launch
    Then the agent chat should show no failure
    And the agent "Echo" should be idle
    And the agent "Echo" should run through the command

  Scenario: Changing a running agent's command waits for a restart, which keeps its conversation
    Given an agent "Echo" was created
    And the command "claude-gateway" is installed
    When the user opens the chat for "Echo"
    And the user sends the agent prompt "Hello"
    Then the agent "Echo" should be idle
    When the user sets the agent's Claude Code command to "claude-gateway"
    Then the agent chat should offer a restart to run the command "claude-gateway"
    And the agent "Echo" should run claude itself
    When the user restarts the agent from its chat
    Then the agent should run the command "claude-gateway" with no restart pending
    And the agent "Echo" should run through the command
    And the agent transcript contains "Hello"

  Scenario: A command the agent couldn't launch through is refused where it's set
    Given an agent "Echo" was created
    And the command "not-claude" is installed, but is not Claude Code
    When the user opens the chat for "Echo"
    Then setting the agent's Claude Code command to "claude-missing" should be refused: "isn't a file you can run."
    And setting the agent's Claude Code command to "not-claude" should be refused: "didn't answer --version as Claude Code does"
    And setting the agent's Claude Code command to "bin/claude" should be refused: "must be a command name or a full path"
    And the agent should run the command "claude" with no restart pending
    And no error banners should be visible

  Scenario: A command that doesn't offer the agent's model offers its own, and switching with one restarts the agent
    Given an agent "Echo" was created
    And the command "claude-gateway" is installed, a gateway that offers no Opus
    When the user opens the chat for "Echo"
    And the user sends the agent prompt "Hello"
    Then the agent "Echo" should be idle
    And setting the agent's Claude Code command to "claude-gateway" should offer its models instead, without "opus"
    And the agent "Echo" should run claude itself
    When the user switches the agent to the command "claude-gateway" with the model "sonnet"
    Then the agent should run the command "claude-gateway" with no restart pending
    And the agent "Echo" should run through the command
    And the agent should be set to the model "sonnet"
    And the agent transcript contains "Hello"
    And no error banners should be visible

  Scenario: A conversation that can't be resumed through a changed command can be reverted or cleared
    Given an agent "Echo" was created
    And the command "claude-elsewhere" is installed, under which Claude Code finds no saved conversation
    When the user opens the chat for "Echo"
    And the user sends the agent prompt "Hello"
    Then the agent "Echo" should be idle
    When the user sets the agent's Claude Code command to "claude-elsewhere"
    And the user restarts the agent from its chat
    Then the agent chat should say its conversation couldn't be resumed, and offer to revert to "claude"
    And no error banners should be visible
    When the user reverts the agent's command from its chat
    Then the agent should run the command "claude" with no restart pending
    When the user sets the agent's Claude Code command to "claude-elsewhere"
    And the user restarts the agent from its chat
    Then the agent chat should say its conversation couldn't be resumed, and offer to revert to "claude"
    When the user clears the agent's conversation from its chat
    Then the agent should run the command "claude-elsewhere" with no restart pending
    And the agent "Echo" should run through the command
    And the agent transcript contains "Conversation cleared"
    And the agent transcript contains "Hello"

  Scenario: The Plan widget shows the plan's limits once the agent's Claude Code reports them, and only extra usage on a plan without windows
    Given the command "claude-max" is installed, reporting the plan "max"
    And the command "claude-enterprise" is installed, reporting the plan "enterprise"
    And an agent "Echo" was created
    When the user opens the chat for "Echo"
    And the user sets the agent's Claude Code command to "claude-max"
    And the user restarts the agent from its chat
    Then the agent should run the command "claude-max" with no restart pending
    And the agent chat should show no Plan widget
    When the user sends the agent prompt "Hello"
    Then the Plan widget should read "Plan 45%", for "Claude Max", with the windows "5-hour 24%; 7-day 45%; Fable, 7-day 12%"
    When the user sets the agent's Claude Code command to "claude-enterprise"
    And the user restarts the agent from its chat
    Then the agent should run the command "claude-enterprise" with no restart pending
    When the user sends the agent prompt "Hello again"
    Then the Plan widget should show no windows, for "Claude Enterprise", with extra usage "In use · resets"

  Scenario: The Plan widget shows what the agent spent, counting a resumed session's cost once
    Given the command "claude-priced" is installed, each turn costing "0.25"
    And the profile "Work" runs Claude Code through the command "claude-priced"
    And an agent "Echo" was created
    When the user opens the chat for "Echo"
    Then the agent "Echo" should be idle
    And the agent chat should show no Plan widget
    When the user sends the agent prompt "Hello"
    Then the Plan widget should show the agent spent "$0.25" today and this month, "At API list prices"
    When the user closes the agent "Echo" and opens it again
    And the user sends the agent prompt "Hello again"
    Then the Plan widget should show the agent spent "$0.50" today and this month, "At API list prices"
