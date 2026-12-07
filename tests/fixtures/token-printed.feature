Feature: Token printed
  A fixture for recording.feature: a command prints the whole token.

  Scenario: The token is printed whole
    Given the token in DOGFOOD_TOKEN is declared as a secret
    When I run `echo "the token is $DOGFOOD_TOKEN"`
    Then the output contains "the token is"
