# popcorn-pickle

Records a gherkin scenario's real test run, passing or failing, as an
[asciicast v2](https://docs.asciinema.org/manual/asciicast/v2/) (`.cast`),
for playing in asciinema-player.

It is for CLI and TUI applications only: it records terminal I/O, so it fits
command-line tools and full-screen terminal apps, not GUI, web or API-only
systems, where there is no terminal session to record.

<img src="samples/features/recording/a-passing-scenario-becomes-a-cast-that-names-it-and-marks-its-steps.gif" width="860" alt="A recorded scenario: it runs a fixture feature, then checks the cast that run wrote with find, head and jq">

This crate records its own scenarios (`tests/features/recording.feature`).
Above, sped up, is the GIF of
[one of those casts](samples/features/recording/a-passing-scenario-becomes-a-cast-that-names-it-and-marks-its-steps.cast);
`just casts` re-records them into `samples/` and renders the GIFs with
[agg](https://github.com/asciinema/agg).

## The invariant

**A cast shows what the run really did, passing or failing.** Everything
recorded from the run is real I/O, except redaction: every command shown
was actually run, exactly as shown, and every output is what it really
printed (stdout and stderr in the order printed). No stand-in binaries or
links, no paraphrased or staged text. Nothing in this crate runs a command
or writes output: the harness reports each command's input and the output
the binary really printed. **Only timing is made up** (typing speed,
pauses), because a test run is instant, and **declared secrets become
`«redacted»`**. popcorn-pickle draws only the frame: the `$ ` prompt, the
step markers (labelled with the step text as written), and, in a failed
run, the `✗ failed: <step>` line above the harness's real failure message.

**A failure is an error unless it was expected.** A failed run's cast is
marked failed, at the step that failed, and is still written, so you can see
what went wrong; but `finish` returns it inside `Error::ScenarioFailed`, and
the harness fails the run. A failure is recorded as a success only when the
recorder was told to expect it (`Recorder::expect_failure()`): a deliberate
failure, for a demo. Then a pass is the error.

**Secrets never reach a cast.** Values the harness declares as secret
(see [Secrets](#secrets)) are removed, and a cast that could contain a
secret is never produced, whatever the outcome or the expectation.

## Use

A harness (cucumber-rs, or any runner of gherkin) does these things:

1. `Recorder::new(scenario, steps)`: the scenario's identity (feature path,
   name, tags, description) and its steps, each with a key of the harness's choosing.
2. `recorder.expect_failure()` if the scenario is meant to fail (a demo).
3. `recorder.secret(value)` for each secret the run could print (a token
   in its environment), at any time before `finish`.
4. `recorder.exchange(step_key, input, output)` for each command a step ran.
5. If a step failed: `recorder.failed_at(step_key, message)`, with what the
   harness reports about it (an assertion's message).
6. `recorder.finish(Outcome::Passed | Outcome::Failed)`:
   - `Ok(cast)`: a pass, or a failure that was expected.
   - `Err(Error::ScenarioFailed(cast))`: an unexpected failure.
   - `Err(Error::PassedButExpectedToFail(cast))`: a pass that was meant to
     fail.
   - `Err(Error::SecretInCast { .. })` (and the other errors): no cast.

   **Any `Err` must fail the scenario**, `Error::SecretInCast` above all.
   `err.cast()` gives the cast an error still carries.
7. Write the cast with `cast.write_under(dir)`. The path is
   `<feature without extension>/<scenario name slug>.cast`, from the
   scenario itself.

The crate knows no harness and no application.

## Failures

<img src="samples/features/recording/a-failing-scenario-still-records-a-cast-marked-failed.gif" width="860" alt="A recorded scenario: it runs a failing fixture with cargo, shows the exit code, finds the failed step in the cast's header and on its screen, then runs it again expecting the failure">

A failed run is recorded up to the step that failed: that step's marker and
commands, then a red `✗ failed: <step>` line and the harness's message (an
assertion's left and right, say). The steps after it did not run, so they
have no marker. The header's `gherkin` object gains `"outcome": "failed"`
and `"failed_step": "<Keyword> <step text>"` (without `failed_at`, only the
outcome, every step is marked, and `✗ failed` closes the cast).

This crate's own harness (`tests/recording.rs`) records failures in two
ways:

- **The `@expect-error` tag.** A scenario tagged `@expect-error` fails on
  purpose, for a demo. Its failure is recorded and the run still passes;
  if it passes, the run fails. Other scenarios in the same run must pass as
  usual.
- **The `--expect-error` flag.** For an ad-hoc run, it expects failure of
  every scenario in that run:
  `cargo test --test recording -- --input tests/fixtures/failing.feature --expect-error`.

Without either, a failure fails the run (non-zero exit), and its cast is
still written, so you can see what went wrong. An expected failure must be
a real step failing: a step that matches no definition (a typo) is skipped,
not failed, and is always an error, even under `@expect-error` or
`--expect-error`.

## Secrets

popcorn-pickle can't tell a password from any other string, so the harness
tells it: before recording, it **declares** each secret value the run might
see (an API token in the environment, say) with `recorder.secret(value)`.
From then on that exact value is never written to a cast. Printed whole, it
is swapped for `«redacted»` and the cast is still written. Printed in part
(a prefix, a suffix), it can't be swapped safely, so the recording fails
and no cast is written. Values shaped like well-known tokens (`sk-ant-…`, <!-- gitleaks:allow -->
`ghp_…`) fail a cast even when nobody declared them. <!-- gitleaks:allow -->

<img src="samples/features/recording/a-declared-secret-never-reaches-the-cast.gif" width="860" alt="A recorded scenario: echo prints the token in DOGFOOD_TOKEN, and the recording shows «redacted» in its place; then a fixture that prints part of the token writes no cast">

Above, `echo "Printing the whole token: $DOGFOOD_TOKEN"` printed the real
token; this scenario's own recorder declared it, so its recording shows
`«redacted»` in its place.

A secret must never be in a cast in any form: not masked, not a prefix,
not split across keystrokes, not escaped. Two layers, in `finish`:

1. **Redaction, before any timing is made up.** Each declared secret is
   replaced by the fixed marker `«redacted»` in every command's input and
   output, every step label, and the scenario's name (so the title and the
   file name), feature, tags and description. It is looked for raw, JSON-escaped (once
   and twice), and base64 (standard and URL-safe, at each byte alignment).
   Typing, pacing, dwell and screen height are computed from the redacted
   text, so they reveal nothing of a secret's length.
2. **Verification, fail-closed.** The built cast is scanned whole: its
   output reassembled across events, both as recorded and as a terminal
   shows it (escape sequences, control characters and line breaks
   dropped, so a secret coloured or wrapped mid-way is still one run);
   every marker label; the title and header fields (description included); its path; and the
   rendered asciicast text. If a declared secret in any form above, any
   12 characters of one (`FRAGMENT_CHARS`, taken after a token's public
   prefix), or a token-shaped string is found, `finish` returns
   `Error::SecretInCast { place, leak }` and no cast. The error names the
   place (event, marker, header field, line) and the kind, never the text.

`recorder.secret` refuses a value under 8 characters (`MIN_SECRET_CHARS`)
or with a control character (trim a token read from a file): too short a
value would redact ordinary text.

Token shapes (`secret::TOKEN_PATTERNS`) fail a cast whether declared or
not:

| name | shape |
| --- | --- |
| `anthropic` | `sk-ant-` then 8+ of `[A-Za-z0-9_-]` (API keys, Claude Code OAuth tokens) |
| `github-pat` | `github_pat_` then 20+ |
| `github-ghp`, `-gho`, `-ghu`, `-ghs`, `-ghr` | `ghp_` (etc.) then 20+ |

So prose may mention `sk-ant-` or a mask like `sk-ant-oat01-…`, but a <!-- gitleaks:allow -->
fake fixture token in a step is a failure until it is declared (then the
step shows `«redacted»`).

A `Cast` comes only from `finish` and cannot be changed after: its fields
are private, read through `width()`, `height()`, `title()`, `scenario()`,
`events()`, `duration()` and `render()`. `cast.write_under` checks the token
shapes again before writing, and writes nothing if one is there
(`InvalidData`).

### Limitations

What the check does not see, accepted as known risks:

- **Text drawn with cursor control.** There is no terminal emulator: escape
  sequences and control characters are dropped, not acted on. Output that
  draws text with backspaces, carriage returns or cursor movement (a
  spinner, a progress bar, a TUI) can assemble a secret on screen that the
  check does not see. Run agents in plain-text or print mode when
  recording.
- **Encodings beyond those listed.** A declared secret is looked for raw,
  JSON-escaped (once and twice, as `serde_json` escapes: `\"` and `\\`
  only) and base64. Not: percent-encoding (`%2B`, `+` for space), hex,
  `\uXXXX` or `\/` escapes from other JSON encoders, or a change of case
  (except in the file name, which is lower-cased and checked). Fragments
  are looked for raw only. A token made only of `[A-Za-z0-9_-]` reads the
  same percent-encoded and JSON-escaped, so those two matter only for
  secrets with other characters; hex and case changes apply to any.
- **Secrets in memory.** Declared secrets are held as plain `String`s for
  the recorder's life and are not zeroed when it is dropped.
- **Outside this crate.** What the harness itself logs or prints on failure
  (an exchange in a panic message, say) is the harness's to keep clean.

## What a cast carries

- One **marker** (`"m"` event) per step that ran (in a failed run, up to
  the failing step), labelled `<Keyword> <step text>`,
  at the moment that step begins: just before its command (if any) starts
  being typed. asciinema-player shows markers on its progress bar, and
  `seek({marker: i})` jumps to one.
- Every step has a **moment of its own**: marker times strictly increase,
  and the last marker is strictly before the cast's end (the player hides a
  marker at or after the end). After a step's marker and its commands, the
  screen holds for a **dwell** scaled by what there is to read: the words of
  the step's label and of its commands' input and output, at
  `Timing::dwell(words)` = `min(step_base + step_per_word * words,
  step_max)` (defaults 0.6 s, 0.12 s, 10 s). The cast closes with an empty
  output event after the last step's dwell.
- The header holds `title` (the scenario name) and a `gherkin` object
  (`feature`, `scenario`, `tags`, `description` when the scenario has
  one, and `outcome` and `failed_step` when the run failed), which is not part of asciicast v2 (players ignore unknown header
  keys). A page reads it to join the cast to the rendered scenario.
- `description` is the free text under the `Scenario:` line (its purpose
  and context, while the steps stay literal), for a page to show beside
  the recording. Line breaks are kept (`\n` in the JSON string); blank
  lines at either end and the indentation the lines share (spaces and
  tabs) are removed, relative indentation kept. It is redacted and checked
  like the name. With no description the key is absent, and the header is
  byte-for-byte what it was before the field existed; likewise a passing
  run's header has no `outcome` or `failed_step`.
- Output uses `\r\n`, as a terminal wants.

Timing is deterministic: the same run renders the same cast.

## Why "popcorn-pickle"?

popcorn-pickle turns a [Gherkin](https://cucumber.io/docs/gherkin/)
scenario's run into an [asciinema](https://asciinema.org) recording you can sit back
and watch. Hence the name, which is a double bill:

- 🥒 **Pickle.** A gherkin is a small pickled cucumber.
  [Cucumber](https://cucumber.io) writes its scenarios in Gherkin, and when it
  compiles one for running, it calls the result a
  [*pickle*](https://github.com/cucumber/messages). Those pickles are what
  this crate records.
- 🍿 **Popcorn.** asciinema is "ASCII cinema", and you can't watch a movie
  without popcorn.

As for the pairing: in Texas, it's already on the menu. Movie theaters there
have sold whole dill pickles at the concession stand, right next to the
popcorn, since at least the 1950s. A 1954 *Dallas Morning News* piece noted a
theater holding out against the "new trend", and a 1957 one traced the habit
back to the state's German settlers
([Garden & Gun](https://gardenandgun.com/the-strange-salty-joy-of-pickles-at-the-movies)).
You'll find it in a few other states too, but Texas is still where it's at home
([Tasting Table](https://www.tastingtable.com/2168112/pickles-popcorn-texas-movie-theater-food/)).

So grab a pickle, grab some popcorn, and watch your tests pass.
