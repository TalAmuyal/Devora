# Agent Spaces

Every write to a running agent's space goes through its actor (`SpaceHandle`, in `running.rs`), and `Space` is the way in only for an agent that isn't running, because the actor owns the database while the agent runs and a second writer would race it.
That includes the tasks of `sources.rs`: they report to the actor (`Report`) and never touch the database.
