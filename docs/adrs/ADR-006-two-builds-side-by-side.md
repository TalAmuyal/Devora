# ADR-006: Multiple Builds Side by Side

## Context

Devora was originally built for macOS using Tauri + TypeScript + xterm.js with the goal of supporting Linux in the future.
Two goals pull it in different directions:

- **Reach:** a build that also runs on Linux.
- **Depth:** a build that provides a native UX throughout. A web stack caps how far that can go.

One build cannot be both portable and a hyper-optimized native app at the same time.

## Decision

- **Multiple builds from one monorepo, shipped side by side** (currently only for macOS, more to come)
	- **Devora Ember** (`project-ember/`): the previous general Mac/Linux build.
		It keeps its name internally, but it is not published.
		It is kept as a baseline until it is fully replaced by a macOS native app and a Linux native app.
	- **Devora Sapphire** (`project-sapphire/`): a native macOS-only build (see ADR-010), published as *the* app for macOS.
- **A shared core enables, with a native UI wrapper**
	Every new feature is designed in the shared core first (ADR-007, ADR-008).
	Sapphire implements it first, and a later native build adopts it when that is worth doing.
	Ember is frozen, and strict parity is not a goal.
- **A Linux native app is a separate track, but this work must not make it harder.**
	No macOS-only API enters the shared core without a trait seam.

## Alternatives considered

- **One app with two modes.** Rejected: it drags the web stack into the native build.
- **Remove Ember now.** Rejected: it is the baseline for Linux until a native build exists.

## Consequences

- The bundler learns a second app name.
- Each app keeps its own state databases (ADR-008), so running both at once is safe.
