Feature: Token cut
  A fixture for recording.feature: a command prints the first 24 characters
  of the token, which is not the whole token, so it cannot be redacted.

  Scenario: Part of the token is printed
    Given the token in DOGFOOD_TOKEN is declared as a secret
    When I run `echo "$DOGFOOD_TOKEN" | cut -c1-24`
    Then the output contains "sk-ant-"
