Feature: An agent's instructions follow its profile
  A change to what an agent's instructions are rendered from waits for its next session; the agent is asked to refresh
  its session at a good stopping point, and the user can ask it too.

  Scenario: A changed profile setting waits for the agent's next session, which its refresh starts
    Given an origin-backed profile "Work" with repo "api"
    And a folder "handbook" beside the profile
    And Devora is running with no sessions open
    And the Workspace Hub shows the agents
    And an agent "Echo" was created
    When the user opens the chat for "Echo"
    And the user shows the agent's system messages
    And the user sends the agent prompt "Review PR 610, please."
    Then the agent chat shows no instructions change
    Given the Workspace Hub is open
    When the user opens Settings from the Workspace Hub
    And the user opens the "Work" settings detail
    And the user adds the folder "handbook" as a knowledge base for "The handbook"
    And the user returns to the agent prompt
    Then the agent chat shows its instructions changed
    And the agent transcript contains "Your instructions changed. Use refresh_session soon"
    When the user asks the agent to refresh its session
    Then the agent transcript contains "Your user asks you to refresh your session"
    When the agent refreshes its session with the handoff "Next: PR 610 waits for CI."
    Then the agent transcript contains "The agent started a new session from its handoff. It no longer has what's above."
    And the agent transcript contains "Started the new session from the agent's handoff"
    And the agent chat shows no instructions change
