# popcorn-pickle

Records a **passing** gherkin scenario's real test run as an
[asciicast v2](https://docs.asciinema.org/manual/asciicast/v2/) (`.cast`),
for playing in asciinema-player.

## The invariant

**A cast exists only because the scenario it shows passed, and it shows what
that run did.** `Recorder::finish(Outcome::Failed)` returns no cast. Nothing
in this crate runs a command or writes output: the harness reports each
command's input and the output the binary really printed. **Only timing is
made up** (typing speed, pauses), because a test run is instant, **and
declared secrets are removed; a cast that could contain a secret is never
written.**

## Use

A harness (cucumber-rs, or any runner of gherkin) does four things:

1. `Recorder::new(scenario, steps)`: the scenario's identity (feature path,
   name, tags) and its steps, each with a key of the harness's choosing.
2. `recorder.secret(value)` for each secret the run could print (a token
   in its environment), at any time before `finish`.
3. `recorder.exchange(step_key, input, output)` for each command a step ran.
4. `recorder.finish(Outcome::Passed | Outcome::Failed)`. **Any `Err` must
   fail the scenario**, `Error::SecretInCast` above all.
5. On `Some(cast)`: `cast.write_under(dir)`. The path is
   `<feature without extension>/<scenario name slug>.cast`, from the
   scenario itself.

The crate knows no harness and no application.

## Secrets

A secret must never be in a cast in any form: not masked, not a prefix,
not split across keystrokes, not escaped. Two layers, in `finish`:

1. **Redaction, before any timing is made up.** Each declared secret is
   replaced by the fixed marker `«redacted»` in every command's input and
   output, every step label, and the scenario's name (so the title and the
   file name), feature and tags. It is looked for raw, JSON-escaped (once
   and twice), and base64 (standard and URL-safe, at each byte alignment).
   Typing, pacing, dwell and screen height are computed from the redacted
   text, so they reveal nothing of a secret's length.
2. **Verification, fail-closed.** The built cast is scanned whole: its
   output reassembled across events, both as recorded and as a terminal
   shows it (escape sequences, control characters and line breaks
   dropped, so a secret coloured or wrapped mid-way is still one run);
   every marker label; the title and header fields; its path; and the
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

So prose may mention `sk-ant-` or a mask like `sk-ant-oat01-…`, but a
fake fixture token in a step is a failure until it is declared (then the
step shows `«redacted»`).

`cast.write_under` checks the token shapes again, so a cast built or
changed without `finish` is not written with one (`InvalidData`). It does
not know the declared secrets: change a cast after `finish` and it is
unchecked for them.

## What a cast carries

- One **marker** (`"m"` event) per step, labelled `<Keyword> <step text>`,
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
  (`feature`, `scenario`, `tags`), which is not part of asciicast v2 (players
  ignore unknown header keys). A page reads it to join the cast to the
  rendered scenario.
- Output uses `\r\n`, as a terminal wants.

Timing is deterministic: the same run renders the same cast.
