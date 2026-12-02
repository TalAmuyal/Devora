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
