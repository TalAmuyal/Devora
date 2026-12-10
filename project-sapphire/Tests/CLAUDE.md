# Unit tests

- The store tests run in parallel on the one main actor, where the store folds its events, so a test that blocks it (a `waitUntilExit()`, a synchronous wait) stalls every other test's `eventually`: await instead, as `runGit` does.
- The unit tests run outside the app's test mode (`DEVORA_TEST_MODE`), so a keychain call there would reach the user's login keychain: a test uses file secrets, or injects the keychain.
