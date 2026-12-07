Feature: Undefined step
  A fixture for recording.feature: tagged expect-error, but its last step
  has no definition, so it is skipped rather than failed.

  @expect-error
  Scenario: A step nobody defined
    When I run `echo hello`
    Then the shell is polite
