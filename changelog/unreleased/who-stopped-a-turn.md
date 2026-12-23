### Changed

- When something other than you stops an agent's turn, the chat says who: "Turn stopped: a permission check denied an action", "Turn stopped by a hook or a service" or "Turn stopped by another Claude session", in place of "Turn ended with an error". Such a stop shows even with system messages off, but no longer in red. A turn you stop shows as before. It needs Claude Code 2.1.335 or later; with an older one, these turns still end with an error.
