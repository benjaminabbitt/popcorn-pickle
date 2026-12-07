# popcorn-pickle

Records a **passing** gherkin scenario's real test run as an
[asciicast v2](https://docs.asciinema.org/manual/asciicast/v2/) (`.cast`),
for playing in asciinema-player.

## The invariant

**A cast exists only because the scenario it shows passed, and it shows what
that run did.** `Recorder::finish(Outcome::Failed)` returns no cast. Nothing
in this crate runs a command or writes output: the harness reports each
command's input and the output the binary really printed. Only timing is
made up (typing speed, pauses), because a test run is instant.

## Use

A harness (cucumber-rs, or any runner of gherkin) does four things:

1. `Recorder::new(scenario, steps)`: the scenario's identity (feature path,
   name, tags) and its steps, each with a key of the harness's choosing.
2. `recorder.exchange(step_key, input, output)` for each command a step ran.
3. `recorder.finish(Outcome::Passed | Outcome::Failed)`.
4. On `Some(cast)`: `cast.write_under(dir)`. The path is
   `<feature without extension>/<scenario name slug>.cast`, from the
   scenario itself.

The crate knows no harness and no application.

## What a cast carries

- One **marker** (`"m"` event) per step, labelled `<Keyword> <step text>`,
  at the moment that step's command starts being typed. asciinema-player
  shows markers on its progress bar, and `seek({marker: i})` jumps to one.
- The header holds `title` (the scenario name) and a `gherkin` object
  (`feature`, `scenario`, `tags`), which is not part of asciicast v2 (players
  ignore unknown header keys). A page reads it to join the cast to the
  rendered scenario.
- Output uses `\r\n`, as a terminal wants.

Timing is deterministic: the same run renders the same cast.
