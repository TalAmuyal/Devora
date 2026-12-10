## UI Conventions

- Pages and panels document their keyboard shortcuts in a legend at the bottom of the page, so the keys stay discoverable without the User Guide.
- Every stacked UI surface is pushed as a layer, using one of the presets in `src/ui/layers/presets.ts`, and never gets its own global key listener, ad-hoc focus handling or a hand-picked `z-index`, because the layer system owns routing, focus and paint order.
	Read `src/ui/layers/CLAUDE.md` before adding a layer.

## Error Handling

- Report errors only through the sanctioned path (ADR-002): `invoke` (or `invokeLogOnly`) from `src/invoke.ts` and `showError` in TypeScript, `logging::report_error` in Rust, because anything else is neither shown to the user nor visible to the acceptance tests, whose After hook fails any scenario with unexpected recorded errors.
- A new Tauri command is registered in `lib.rs`, `build.rs` and `capabilities/main.json`, because a command missing from one of them is denied at runtime with no visible error.

## Reusable UI Components

- A component is a factory function that returns an `HTMLElement` (or a handle object for a stateful one), in plain TypeScript and imperative DOM, with no framework and no Web Components, so that components compose the same way everywhere.
- A new component gets its factory in `src/ui/components/` with a TSDoc, its CSS in `src/styles/components.css`, and a unit test in `src/ui/components/__tests__/`.
