# Config (`devora-config`)

## The Agent card's settings

`devora-config::agent::settings` reads the Agent card through the same resolver, with typed FFI values, raw overrides and defining scopes. A missing override inherits, an empty string stays explicit, and legacy null values keep the creation resolver's clearing semantics. Template paths resolve relative to the config that defines them. Free-form input names are literal map keys. Entry add/update/remove and a one-write rename preserve sibling config, reject named placeholders and validate the grammar shared with the template parser. The compaction percentage's default belongs to `devora-config::agent` and is re-exported by the compaction module.

## Knowledge bases

`agent::bases` reads and writes a profile's knowledge bases (`agent.bases` in the profile's config only), each a repo name or an absolute folder path with a one-line purpose and a one-line way to contribute; its module comment states the rules.
Whether a base still resolves, and what the instructions list, is `devora-agent-space`'s `bases`.

## The write guard

Every config write goes through `ConfigDoc::edit` (`src/doc.rs`): it reads the file (a missing one is `{}`), runs the writer's change on the document, and replaces the file atomically, all under the crate's one in-process write guard; a change that fails writes nothing. The Agent, generic, Claude, model-entry and profile-registry writers each keep their own validation and messages, and only their change runs inside it; the registry's new profile config is written through the change's `Held::replace`, under the same guard. `ConfigDoc::read` takes the guard for the Agent settings snapshot. The guard is private to `doc.rs`, so nothing else can take it, and it isn't reentrant: an `edit` or `read` from inside a change panics, saying so, rather than waiting for itself. This preserves sibling updates when an old Settings scope's queued write overlaps a new scope or another app worker. The UI's shared settings queue additionally orders each write and its reread.
