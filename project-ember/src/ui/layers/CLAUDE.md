# Layer System

- A sub-view that covers the surface beneath it and owns its keys must be pushed as its own layer, because routing and focus follow stack position and otherwise the host keeps routing keys to the now-hidden view.
	Use a `modalLayer` when the surface below stays visible as context, and a `pageLayer` when it fully replaces its stack's region.
	A mode with nothing behind it, or a master/detail split where both panes stay live, is not a covering layer: it stays part of its host, guarded by its own state.
- Build layers from the presets in `presets.ts`, and set raw flags only for a combination no preset covers (a non-modal floating panel is one), because the presets keep the flags consistent across surfaces.
- A new app-wide shortcut states its own precondition in `KeyboardShortcuts`, never in a surface, and still consumes the key when the precondition fails, because shortcuts run before any layer and a key that falls through would reach the surface or the terminal.
- `LayerStack` and `LayerRouter` must not import `KeyboardShortcuts` or any surface, because the mechanism stays domain-free and `main.ts` wires the policy in.
