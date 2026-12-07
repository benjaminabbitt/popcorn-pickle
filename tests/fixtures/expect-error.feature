Feature: Expect error
  A fixture for recording.feature: a scenario that fails on purpose (tagged
  expect-error), beside one that passes.

  Scenario: The shell says hello
    When I run `echo hello`
    Then the output is "hello"

  @expect-error
  Scenario: The shell says hello, not goodbye
    When I run `echo hello`
    Then the output is "goodbye"
