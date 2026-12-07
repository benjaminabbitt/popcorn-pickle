Feature: popcorn-pickle records its own scenarios
  These scenarios are recorded by popcorn-pickle itself: each one becomes a
  cast in samples/. To show what a recording holds, each runs a small fixture
  feature through the same harness, with the cargo command you would type,
  which writes its casts under casts/ (here, a scratch directory), and then
  looks at those files with ordinary tools.

  Scenario: A passing scenario becomes a cast that names it and marks its steps
    A cast exists only because its scenario passed. Its header names the
    scenario, so a page can show the recording beside the Gherkin it came
    from, and every step is a marker on the player's progress bar, so a
    viewer can jump to it.

    When I run `cargo test -q --test recording -- --input tests/fixtures/greeting.feature`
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
    may print it. Declared as a secret, it is replaced by «redacted» in the
    cast. Below, `echo` prints the real token: the check after it sees the
    token, but this recording shows «redacted» in its place. A fixture run
    then shows the same in a cast file. Where only part of a token is
    printed, nothing can be replaced safely, so the recording fails and no
    cast is written. (Cargo's own error on a failed run names a path on this
    machine, so its stderr goes to /dev/null.)

    Given DOGFOOD_TOKEN holds a made-up token, declared as a secret
    When I run `echo "the token is $DOGFOOD_TOKEN"`
    Then the output holds the real token
    When I run `cargo test -q --test recording -- --input tests/fixtures/token-printed.feature`
    Then the output contains "1 scenario (1 passed)"
    When I run `grep -c "$DOGFOOD_TOKEN" casts/fixtures/token-printed/the-token-is-printed-whole.cast`
    Then the output is "0"
    When I run `grep -o 'the token is «redacted»' casts/fixtures/token-printed/the-token-is-printed-whole.cast`
    Then the output is "the token is «redacted»"
    When I run `cargo test -q --test recording -- --input tests/fixtures/token-cut.feature 2>/dev/null`
    Then the output contains "no cast: a fragment of declared secret #0 found in the output"
    When I run `find casts -name '*.cast'`
    Then the output is "casts/fixtures/token-printed/the-token-is-printed-whole.cast"

  Scenario: A failing scenario still records a cast, marked failed
    A failed run is recorded too, so you can see what went wrong: the cast's
    header says it failed and at which step, and the screen shows the failure
    at that step. A failure is still an error, so the run exits non-zero,
    unless it was expected: a scenario tagged @expect-error, or every
    scenario of a run given --expect-error, fails on purpose (a demo), and
    passing is then the error. (Cargo's own error on a failed run names a
    path on this machine, so its stderr goes to /dev/null.)

    When I run `cargo test -q --test recording -- --input tests/fixtures/failing.feature 2>/dev/null; echo "exit code $?"`
    Then the output contains "exit code 1"
    When I run `head -1 casts/fixtures/failing/the-shell-says-hello-not-goodbye.cast | jq -r .gherkin.failed_step`
    Then the output is:
      """
      Then the output is "goodbye"
      """
    When I run `jq -r '.[2]?' casts/fixtures/failing/the-shell-says-hello-not-goodbye.cast | grep '✗'`
    Then the output contains "✗ failed: Then the output is"
    When I run `cargo test -q --test recording -- --input tests/fixtures/failing.feature --expect-error; echo "exit code $?"`
    Then the output contains "exit code 0"
    When I run `cargo test -q --test recording -- --input tests/fixtures/expect-error.feature; echo "exit code $?"`
    Then the output contains "2 scenarios (1 passed, 1 failed)"
    And the output contains "exit code 0"
