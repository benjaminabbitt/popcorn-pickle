Feature: Failing
  A fixture for recording.feature: its check fails, so the run fails.

  Scenario: The shell says hello, not goodbye
    When I run `echo hello`
    Then the output is "goodbye"
