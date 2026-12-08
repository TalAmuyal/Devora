# The native agent transcript

The transcript is native (ADR-014), its own module (`Packages/TranscriptKit`, whose entry point is `TranscriptView`); the web renderer draws only the guide, the previews and the transcript's Mermaid diagrams.
It has its own types (`TranscriptModel.swift`), so it builds and tests without the core; AppShell maps the core's chat values into them (`TranscriptAdapter`).

How it fits together:
- `TranscriptScrollView` is an `NSTableView` of `TranscriptCell`s hosting SwiftUI rows (`TranscriptRow`, or a `PermissionCardView` that the host builds from `AgentChat.questions` through `TranscriptEntry.layout`, never from an item's content), fed `AgentChat.items`; `TranscriptChange` turns each update into a prepend, changes in place with rows added or dropped at either end, or a reload.
- Which rows show is `TranscriptVisibility`: system messages (tools, thinking, the session's notes) only while the chat's `showsSystem` says so, the Messages only switch's inverse; errors and cards always.
- `RowHeights` holds the heights, exact once measured and estimated until then, so the table never waits for a measurement.
- Markdown is parsed once per content by `MarkdownDocument` (`swift-markdown`) and drawn by `MarkdownView`; Mermaid blocks are drawn into images by `MermaidRenderer`, in `WebRendering`'s `WebPalette` colors.
- Outside the transcript (the user inbox), `MarkdownText` draws Markdown the same way, Mermaid blocks as their source, and `LinkedText` draws text as written with its web URLs as links; both open links under the transcript's rule.

Rules every change here keeps:
- Rows are keyed by sequence or request id (`TranscriptEntry.Key`), so a card is diffed, measured and pinned as any row; a saved position is an item's.
- Anything new that changes what a row draws must be part of what makes its measured height exact (`RowHeights`: content, expansion, width, and the `drawn` fingerprint of its diagrams and how its time reads), or the row keeps a stale height.
- Height changes apply without animation and keep the bottom, or the reader's row, in place; the reader never sees an estimated visible row settle.
- An expansion (thinking, tool and notification rows) is the view's, by sequence, so it survives updates, cell reuse and older pages.
- Colors are the system's (`TranscriptTheme`), so every row follows the appearance and the accent by itself; set a theme through the environment, and `MarkdownView` tints links from the theme in effect, since the row's tint is the page's.
- The agent's output is untrusted: links open only `http` and `https` (`TranscriptRow.opensLink`, the one rule), and every link the transcript or the inbox opens goes through `LinkOpening` (the environment's `linkOpening`), never the system directly; nothing native runs content (markup shows as its text), and a notification's text is drawn verbatim.
- Nothing in a row takes the keyboard focus, and a row is one accessibility element, so whatever a row can do is also an accessibility action of it; a cell the table removed for reuse shows nothing, so it exposes no stale row.
- Every Copy goes through `CodeCopy` (the environment's `codeCopy`), never the pasteboard directly.
- Only `reloadData` cuts short a mouse wheel's scroll, which AppKit animates after `scrollWheel(with:)` returns; nothing else the view does cancels it.

Testing:
- Clocks are injected so tests never sleep: the view's `clock` (the rows' times and "today"), `PermissionClickGuard`'s, `CodeCopy.wait` and `MermaidRenderer`'s `sleep`.
- Under `DEVORA_TEST_MODE`: `DEVORA_TEST_PASTEBOARD` names the pasteboard every Copy writes to, so no test writes to the clipboard of whoever's Mac it runs on (the unit tests use pasteboards of their own); `DEVORA_TEST_OPENED_LINKS` names a file every link that would open is appended to instead, so no test opens a browser and a test can see what a click opened; `DEVORA_TEST_PERMISSION_CLICK_DELAY` is a card's click delay in seconds, 0 in a test that clicks a card's button and 60 in the one that shows a click dropped.
- `DEVORA_WHEEL_TRACE` names a file the transcript traces its wheel handling to (`WheelTrace`); the UI tests wait on its `drawing:` lines before a wheel, since a window that gets no display frames doesn't scroll.
- The bridge's `GET /test/agent-chat` answers from the native view (`TranscriptScrollView.observation()`, under `dom`, with `rows` of `chat-<kind>` kinds, the names the scenarios have read since the web transcript); `toggleThinking`, `toggleTool` and `scrollTop` act on it as the reader would.
