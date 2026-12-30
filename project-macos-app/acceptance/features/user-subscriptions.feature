Feature: The user's own subscriptions
  The user subscribes, from the inbox, to a pull request, a command or a timer, as an agent does. Each one reports
  into the inbox: one conversation for each subscription, one message for each thing it found.

  Background:
    Given an origin-backed profile "Work" with repo "api"
    And Devora is running with no sessions open
    When the user opens the inbox

  Scenario: The user subscribes to a command, whose lines arrive in one conversation, and removes it there
    Given a script that prints "Build 41 passed" and "Build 42 passed"
    When the user subscribes to the script as "Nightly build"
    Then the user's subscriptions list "Nightly build"
    And the inbox's card counts 1 subscription
    When the user opens the conversation "Nightly build"
    Then the open conversation shows "Build 41 passed" and "Build 42 passed" from "Subscription #1"
    When the user removes the open conversation's subscription
    Then the inbox's card counts 0 subscriptions
    And the inbox lists "Nightly build" as read

  Scenario: A command must start with its program's absolute path
    When the user subscribes to the command "scripts/report.sh" as "Nightly build"
    Then the subscribe form says "absolute path"
    And the inbox's card counts 0 subscriptions

  Scenario: A timer messages the user once, and leaves the list
    When the user subscribes to a timer due in 2 seconds as "Review the notes"
    Then the inbox lists "Review the notes" as unread
    And the inbox's card counts 0 subscriptions

  Scenario: A structured command's lines each go to their key's own conversation, which shows its subscription
    Given a script that prints structured lines for "435" titled "Structured subscriptions", for "403" untitled, and a plain line
    When the user subscribes to the script as "Mentions", structured
    Then the inbox lists "Structured subscriptions" as unread
    And the inbox lists "Mentions: 403" as unread
    And the inbox lists "Mentions" as unread
    When the user opens the conversation "Structured subscriptions"
    Then the open conversation shows "First mention." and "Second mention." from "Subscription #1"
    And the open conversation's footer says "Structured: one conversation per key"
    When the user opens the conversation "Mentions"
    Then the open conversation shows "Not a structured message (not JSON); posted as it came.\n\nnot a structured line" from "Subscription #1"
