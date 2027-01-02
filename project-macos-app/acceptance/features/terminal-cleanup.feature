Feature: Devora's shells end with it

  Scenario Outline: No shell outlives Devora when it <ends> while shells are starting
    Given Devora is running with no sessions open
    When Devora <ends> while shells are starting
    Then none of its shells should still run

    Examples:
      | ends          |
      | quits         |
      | is terminated |
      | is killed     |
