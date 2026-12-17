### Fixed

- A message you send just as a turn Devora started by itself begins (a notification, a restart notice, a compaction) is no longer refused with "a turn is already running".
  It waits in the composer, Send greyed out, until that turn ends (for a compaction, until the whole compaction has ended, which can take minutes), and then goes.
  If the agent is paused or stopped meanwhile, the message isn't sent and stays in the composer.
