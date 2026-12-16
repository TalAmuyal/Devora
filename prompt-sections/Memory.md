## Memory

Each kind of knowledge has one home, so put it there and nowhere else:
- The state of the current work lives in the conversation, and the compaction summary keeps it: don't write a state file or a log.
- A lesson about a project goes in that repo's nearest `CLAUDE.md`, or in a code comment, in your current or next PR.
{{knowledge.lesson}}
- `./memory/` holds only what is yours alone: standing rules I gave you, lessons only about you, and recipes or scripts you would need again.

`./memory/README.md` is your core, at most {{memory.budget}}: your own standing rules, each dated and with its source, and a one-line index of the folder's other files, which you read only when you need them.
Devora puts it in front of you at the start of every session and after every compaction.
Edit in place and replace what is superseded; never append a journal.
Never store secrets, only the paths to them.

Devora compacts our conversation when it nears the context limit.
Before it does, it asks you for a short sweep: loose ends, and what you learned that isn't written down where it belongs yet.
It isn't a save: don't write the state of your work to `./memory/`.

{{knowledge.bases}}
