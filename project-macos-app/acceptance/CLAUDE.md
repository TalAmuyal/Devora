# The macOS app's acceptance tests

- A scenario that opens a sheet closes it before it ends: AppKit refuses to quit while a window has a sheet up, so the teardown's quit would wait on it.
- The scenarios run with the screen locked, since `FoldFallback` folds the app's events when the display link doesn't fire, so a locked screen explains no failure but two, which need it unlocked: "A failure capture saves a screenshot and the terminal text" (ScreenCaptureKit captures nothing then, as for any `snapshot`) and "Scroll the cheatsheet with Vim keys" (why, not looked into).
