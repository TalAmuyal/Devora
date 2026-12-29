### Removed

- An agent no longer has a role: the setting is gone from Settings, the New Agent dialog and the agent's Instructions sheet, and Devora's own template starts with "You are <name>." To tell an agent its role, write it in its intro or in a prompt section of your own. Devora removes the roles you had set when it starts. If a prompt section or template of yours uses `{{agent.role}}`, remove it, or add a variable named `agent.role` in Settings: until then, its agents keep the instructions they have.
