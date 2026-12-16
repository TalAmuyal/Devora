# The editor's host plugin and vendored config

- A host callback (a timer, an autocommand) catches its errors and logs them through the `devora_log` notification, never raising them: a Lua error shows as output, and the host spends the next key on closing it, so a failed draft save looked like a lost Escape in a UI test.
