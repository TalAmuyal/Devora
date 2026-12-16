# The embedded Neovim editor

- Nothing goes in `neovim/` but the editor's runtime files, since the bundler copies the whole directory into the app; that is why this file is here.
- A host callback in `neovim/host.lua` (a timer, an autocommand) catches its errors and logs them through the `devora_log` notification, never raising them: a Lua error shows as output, and the host spends the next key on closing it, so a failed draft save looked like a lost Escape in a UI test.
