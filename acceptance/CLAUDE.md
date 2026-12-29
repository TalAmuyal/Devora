# Acceptance scenarios

- Use `@bundled-tools` only when a scenario needs actual bundled tools or shims: it moves the scenario out of the development-app run into the signed-distribution run.
- Write steps in the user's terms ("session", "workspace", "terminal"), and start from a known state rather than from the app's startup state (e.g. `Given Devora is running with no sessions open`).
