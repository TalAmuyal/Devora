Feature: Launches that fail

  @closed-port
  Scenario: Stand-in whose bridge can't be reached
    When the stand-in app is launched

  @silent
  Scenario: Stand-in that never starts its bridge, first
    When the stand-in app is launched

  @silent
  Scenario: Stand-in that never starts its bridge, second
    When the stand-in app is launched

  @silent
  Scenario: Stand-in that never starts its bridge, third
    When the stand-in app is launched

  @silent
  Scenario: Stand-in that never starts its bridge, never reached
    When the stand-in app is launched

  @windowserver
  Scenario: Stand-in waiting on WindowServer
    When the stand-in app is launched

  @windowserver
  Scenario: Stand-in waiting on WindowServer, never reached
    When the stand-in app is launched

  @windowserver
  Scenario: Stand-in waiting on WindowServer, never reached either
    When the stand-in app is launched

  @stuck-quit
  Scenario: Stand-in that never quits
    When the stand-in app is shut down
