Feature: popcorn-pickle records its own scenarios
  These scenarios are recorded by popcorn-pickle itself: each one becomes a
  cast in samples/. To show what a recording holds, each runs a small fixture
  feature through the same harness, with the cargo command you would type,
  and then looks at the casts it wrote with ordinary tools. Each scenario's
  commands run in a scratch directory, with POPCORN_CASTS set to its casts/,
  so that is where a fixture's casts land (at the repo root, without it,
  they go to target/casts/).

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
    popcorn-pickle can't tell a password from any other string, so the
    harness tells it: before recording, it declares each secret value the
    run might see (an API token in the environment, say) with
    `Recorder::secret`. From then on that exact value is never written to a
    cast.

    Printed whole, it is swapped for «redacted» and the cast is still
    written: this scenario's own recorder declares the token, so the swap
    shows in this very recording, and the checks read the output as it
    shows it. Printed in part (a prefix, a suffix), it can't be swapped
    safely, so the recording fails and no cast is written. Values shaped
    like well-known tokens (sk-ant-…, ghp_…) fail a cast even when nobody
    declared them. (Cargo's own error on a failed run names a path on this
    machine, so its stderr goes to /dev/null.)

    Given DOGFOOD_TOKEN holds a made-up token, which the harness declares as a secret
    When I run `echo "Printing the whole token: $DOGFOOD_TOKEN"`
    Then the output is "Printing the whole token: «redacted»"
    When I run `cargo test -q --test recording -- --input tests/fixtures/token-cut.feature 2>/dev/null`
    Then the output contains "no cast: a fragment of declared secret #0 found in the output"
    When I run `find . -name '*.cast' | wc -l`
    Then the output is "0"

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

  Scenario: A step with no definition is an error, even when failure is expected
    A failure on purpose must be a real step failing. A step that matches no
    definition (a typo, say) does not fail, it is skipped, so it is always
    an error: the run exits non-zero even under @expect-error or
    --expect-error. (Cargo's own error on a failed run names a path on this
    machine, so its stderr goes to /dev/null.)

    When I run `cargo test -q --test recording -- --input tests/fixtures/undefined-step.feature 2>/dev/null; echo "exit code $?"`
    Then the output contains "a step matched no definition, so it was skipped"
    And the output contains "exit code 1"

  Scenario: An interactive terminal session plays back as it really ran
    A shell, or a full-screen program such as an agent's interview, is not
    a series of one-shot commands: the harness drives it on a pty for as
    long as it runs. So its recording is the pty's real output, as it
    arrived, and each step's marker falls where that step really happened.
    Long waits are cut to two seconds (the idle limit), so a slow command
    doesn't stall the replay while a typed answer still reads naturally.
    What the harness types shows as the pty echoed it, typed out at a
    made-up speed: only the timing is invented. The harness runs the
    session with util-linux script, as ctxloom's harness does.

    When I start `sh -i` in a terminal
    And I type `sleep 4; echo "slept $((2 + 2)) seconds"` and press Enter
    Then the terminal shows "slept 4 seconds"
    When I type `printf 'Your name? '; read name` and press Enter
    And I type `Ben` and press Enter
    And I type `echo "Hello, $name"` and press Enter
    Then the terminal shows "Hello, Ben"
    When I type `exit` and press Enter
    Then the session ends with exit code 0
