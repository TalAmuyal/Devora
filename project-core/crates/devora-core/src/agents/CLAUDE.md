# The agent registry (`devora-core`'s `agents`)

- A failed agent run is reported in one place, the registry (`mod.rs`), which shows it in the agent's chat and reports it for an error banner only when the agent has no tab; the space's worker below it only logs its own failure, so that one failure isn't surfaced twice.
