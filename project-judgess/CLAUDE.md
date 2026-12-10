@README.md

See ./rule-development-instructions.md when developing new rules from `labelled.jsonl`.

## Rules for new code

- `decide` is the only decision entry point and must stay pure: no I/O, no environment, no clock.
	Anything environmental arrives through `Request`.
- `shell.rs` is the only module that touches `brush-parser`, so that decisions and redaction share one view of a command line; `wire.rs` is the only place the wire protocol lives.
- The wrapper and shell names live in `rules::WRAPPERS` / `rules::SHELLS` only; the vocabulary that redaction keeps verbatim is built from the rule tables.
- Fail open to the user, never closed on the agent: any error is an abstention
- Never send `updatedInput`; never exit non-zero from `hook`
- Tests go through `decide` (`cases.json`), not internals; add a case instead of a unit test whenever a verdict is what you are checking
- A prefix rule must not be followed by free-form arguments that can change what the command does (`git remote -v` is an exact match, `git tag -l` takes patterns only); use `APPROVED_EXACT` or `APPROVED_PATTERN_PREFIXES`
- `Abstain(Unknown)` is a gap and gets queued; use `Abstain(Known)` for decisions to leave something to the user
- Known limitation: the body of a `<<-` heredoc (tab-indented) is not analyzed, so commands substituted inside one are not seen
