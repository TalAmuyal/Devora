### Added

- The plain prompt editor now completes too, as the Neovim one does: `/` at the start of a prompt offers the agent's skills and commands, each with what it does, and `@` at the start of a word offers the files and folders in its space. It works in the agent chat, the inbox reply and a new inbox message once To names an agent. Up and Down move through the menu, Tab or Return takes a row, and Escape closes it.

### Fixed

- In the inbox, a reply's `/` and `@` completion now works before a new message has been opened. It found no agent for the conversation until then.
