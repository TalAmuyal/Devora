# ADR-016: claude.ai Artifacts Through the Logged-In CLI

## Context

Agents publish claude.ai artifacts, and the user reviews them there by commenting.
Devora needs to read every comment thread of an artifact, including those nobody sent to Claude, and to post an agent's reply in a thread where the user mentioned it.
Only the claude.ai artifacts connector reaches comments, and only the logged-in Claude Code CLI holds that connector.
There is no public API for artifact comments, and the connector's `watch` can't notify a local CLI session, so Devora has to poll.

## Decision

Devora reaches the connector by driving the user's own Claude Code CLI (the profile's command) against a local fake model, through an internal switch of the CLI.

- The CLI runs with `ANTHROPIC_BASE_URL` set to a Messages API that Devora serves on loopback, whose only answers are the calls Devora planned, and with `_CLAUDE_CODE_ASSUME_FIRST_PARTY_BASE_URL=1`, without which the CLI drops the claude.ai connectors for a base URL that isn't Anthropic's. No model takes part, so a read spends nothing against the plan, and every result is the connector's own.
- The reader also writes. An agent's reply is posted by Devora's run, and the connector's own reply tools are denied to agents, so Devora's tool is the only way to reply. In a thread the user sent to Claude, it is a plain reply. Anywhere else it carries `asked_in: "chat"`, and only in a thread the user started. The connector's description says that only the user's own chat message counts as asking. By the user's decision, Devora counts two things as that request, and checks them again before each reply:
	- the user's rule: the user started the thread, one of the user's own comments there mentions one of the profile's agents, and the replying agent is mentioned there by the user or in an agent's reply;
	- the agent's own word that the user asked it in chat (`asked_in_chat`), which neither Devora nor the connector can check.

## Alternatives considered

- **A real model call per read**: the agent's own CLI asks the connector itself. Rejected: each poll would spend plan usage and take a model turn for what is a plain read, and a model may summarize or leave out what the connector returned.
- **Calling the connector's endpoint with the login's token**: Rejected. It means reading the CLI's OAuth token out of the keychain and depending on a private endpoint and its auth, which is a bigger and riskier surface than one environment switch.
- **The agent's own connector posting replies**: Rejected. The tool's description tells the model that a comment never counts as asking, so an agent might refuse to pass `asked_in`, or pass it unevenly. A Devora tool enforces the user's rule in code, and leaves the agent only the judgment of whether the user asked in chat.
- **Only threads sent to Claude** (`read_comments`, `reply_comment` without `asked_in`): Rejected. The user would have to send every thread to Claude by hand, again for each thread.

## Consequences

- The switch is internal to Claude Code and can change or go with any update. When it does, the run finds no connected connector, or not the tools it needs. Devora then says so once and tries again now and then, and nothing else breaks.
- The CLI sends the user's login token to the fake model, in the request's headers. The fake model listens on `127.0.0.1` only, binds its port before the CLI starts, and never reads, keeps or logs a header.
- A posted reply can't be edited or deleted, by Devora or by the user. Replies are possible only in threads the user started: the connector itself refuses the others.
- `asked_in_chat` rests on the agent's judgment, which a comment's text could try to sway; the tool's description says that only the user's own chat message counts.
- The current reader, its flags and its tests are documented in the code: the core's `devora-artifacts` crate.
