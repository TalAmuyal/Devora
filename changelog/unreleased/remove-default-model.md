### Removed

- The **Default model** setting: `ccc`, and a `claude` in Devora's terminals, now run the model Claude Code picks. If you never changed the setting, you no longer get `opusplan` (Opus while planning, Sonnet while executing), which may differ in cost and behavior; to keep it, or any other model, set `"model": "opusplan"` in `~/.claude/settings.json`. An `ANTHROPIC_MODEL` of your own now counts in `ccc`, which used to override it. A `default-model` left in a `config.json` does nothing
