# Config (`devora-config`)

## The Agent card's settings

`devora-config::agent::settings` reads the Agent card through the same resolver, with typed FFI values, raw overrides and defining scopes. A missing override inherits, an empty string stays explicit, and legacy null values keep the creation resolver's clearing semantics. Template paths resolve relative to the config that defines them. Free-form input names are literal map keys. Entry add/update/remove and a one-write rename preserve sibling config, reject named placeholders and validate the grammar shared with the template parser. The compaction percentage's default belongs to `devora-config::agent` and is re-exported by the compaction module.

## The write guard

The config crate's in-process write guard covers Agent, generic, Claude and profile-registry read/modify/atomic-replace operations. It also protects the Agent settings snapshot. This preserves sibling updates when an old Settings scope's queued write overlaps a new scope or another app worker. The UI's shared settings queue additionally orders each write and its reread.
