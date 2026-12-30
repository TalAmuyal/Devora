# The native agent transcript

- The agent's output is untrusted, whatever draws it: a link opens only through `LinkOpening` (the environment's `linkOpening`, `http` and `https` only), never the system directly, and nothing native runs content (markup shows as its text).
- Every Copy goes through `CodeCopy`, never the pasteboard directly: the tests redirect it, so a direct write would land on the clipboard of whoever's Mac they run on.
