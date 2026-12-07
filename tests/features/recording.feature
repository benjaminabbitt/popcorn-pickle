Feature: popcorn-pickle records its own scenarios
  These scenarios are recorded by popcorn-pickle itself: each one that passes
  becomes a cast in samples/. To show what a recording holds, each runs a small
  fixture feature through the same harness (the `dogfood` command), which writes
  its casts under casts/ in a scratch directory, and then looks at those files
  with ordinary tools.

  Scenario: A passing scenario becomes a cast that names it and marks its steps
    A cast exists only because its scenario passed. Its header names the
    scenario, so a page can show the recording beside the Gherkin it came
    from, and every step is a marker on the player's progress bar, so a
    viewer can jump to it.

    When I run `dogfood --input fixtures/greeting.feature`
    Then the output contains "1 scenario (1 passed)"
    When I run `find casts -name '*.cast'`
    Then the output is "casts/fixtures/greeting/the-shell-says-hello.cast"
    When I run `head -1 casts/fixtures/greeting/the-shell-says-hello.cast | jq -r .title`
    Then the output is "The shell says hello"
    When I run `tail -n +2 casts/fixtures/greeting/the-shell-says-hello.cast | jq -r 'select(.[1] == "m") | .[2]'`
    Then the output is:
      """
      When I run `echo hello`
      Then the output is "hello"
      """

  Scenario: A declared secret never reaches the cast
    A recorded run may have a credential in its environment, and a command
    may print it. Declared as a secret, it is replaced by «redacted» wherever
    it is printed whole. Where only part of it is printed, nothing can be
    replaced safely, so the recording fails and no cast is written.

    Given DOGFOOD_TOKEN holds a made-up token, declared as a secret
    When I run `dogfood --input fixtures/token-printed.feature`
    Then the output contains "1 scenario (1 passed)"
    When I run `grep -c "$DOGFOOD_TOKEN" casts/fixtures/token-printed/the-token-is-printed-whole.cast`
    Then the output is "0"
    When I run `grep -o 'the token is «redacted»' casts/fixtures/token-printed/the-token-is-printed-whole.cast`
    Then the output is "the token is «redacted»"
    When I run `dogfood --input fixtures/token-cut.feature`
    Then the output contains "no cast: a fragment of declared secret #0 found in the output"
    When I run `find casts -name '*.cast'`
    Then the output is "casts/fixtures/token-printed/the-token-is-printed-whole.cast"
