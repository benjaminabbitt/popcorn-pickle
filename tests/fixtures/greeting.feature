Feature: Greeting
  A fixture for recording.feature: one passing scenario to record.

  Scenario: The shell says hello
    When I run `echo hello`
    Then the output is "hello"
