### Fixed

- A terminal no longer acts focused while Devora is in the background or another window has the keyboard: its cursor stops blinking, and programs that listen for focus changes (Neovim's FocusLost and autoread, tmux's focus-events) are told when you leave and when you come back.
