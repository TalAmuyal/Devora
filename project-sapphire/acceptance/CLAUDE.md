# Sapphire acceptance tests

- A scenario that opens a sheet closes it before it ends: AppKit refuses to quit while a window has a sheet up, so the teardown's quit would wait on it.
- The scenarios need an unlocked screen: with the screen locked, the display link doesn't fire, so the app's events never fold.
	Whether the store's `FoldFallback` (which folds with the display off) also covers a locked screen hasn't been checked.
