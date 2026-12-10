# Shared acceptance scenarios

- Use `@bundled-tools` only when a scenario needs actual bundled tools or shims, never to exclude coverage from either app: it moves the scenario out of Sapphire's development-app run into the signed-distribution run.
- Write steps in terms both apps share ("session", "workspace", "terminal"), and start from a known state rather than from either app's startup state (e.g. `Given Devora is running with no sessions open`), because the same phrase runs against both apps.
- A scenario specific to one app, with no counterpart in the other, belongs in that app's own `features/`, so the shared directory holds only behavior both apps have.
