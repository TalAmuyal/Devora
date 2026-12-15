### Added

- The Prompt Sections page lists the sections Devora's own part of an agent's instructions is made of, in a read-only "Built-in" group.

### Changed

- Placeholders inside a prompt section or an intro (`{{agent.name}}`, `{{space.path}}`) now take the agent's values, as they do in a template.
  Until now they stayed as written.
  A placeholder Devora doesn't know leaves the agent with the instructions it already had, and Devora tells you in your inbox; braces that aren't a placeholder, such as a snippet quoted from another tool, stay as written.
