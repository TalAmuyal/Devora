Feature: Hangs the watchdog names

  @blocked
  Scenario: A step blocked on a child process
    When a step waits synchronously for a child process that doesn't end

  @lingering
  Scenario: A run that doesn't exit
    When a step leaves something for the process to wait for

  @passing
  Scenario: A run that ends
    When a step passes

  @outline
  Scenario Outline: An outline whose second row blocks
    When a step <does>

    Examples:
      | does                                                     |
      | passes                                                   |
      | waits synchronously for a child process that doesn't end |

  @stopped
  Scenario: A run the harness stops
    When a step passes
    And a step asks the watchdog to stop the run, and goes on waiting
