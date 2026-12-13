### Changed

- Devora Sapphire compacts an agent's conversation at 40% of its context window by default, down from 80%. A profile's `agent.compact-threshold` setting, and an agent's own threshold, still override it. After the update, an agent on the default that is already past 40% compacts at the end of its next turn.
