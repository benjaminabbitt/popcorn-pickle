//! The dogfood harness: runs `tests/features` with cucumber and records each
//! scenario that passes as a cast, with popcorn-pickle itself.
//!
//! Casts go under `$POPCORN_CASTS` (`just casts` sets it to `samples/`), or
//! `target/casts` by default. Each scenario runs its commands with `sh` in a
//! scratch directory holding a copy of `tests/fixtures`, where
//! `dogfood` on the PATH is this harness again, so a scenario can run a
//! fixture feature and look at the casts it wrote.

use cucumber::gherkin::Step as GherkinStep;
use cucumber::{event::ScenarioFinished, given, then, when, StatsWriter as _, World};
use popcorn_pickle::capture::{Outcome, Recorder, Step};
use popcorn_pickle::cast::Scenario;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

const MANIFEST_DIR: &str = env!("CARGO_MANIFEST_DIR");

/// A made-up token, shaped like a Claude Code OAuth token.
const TOKEN: &str = "sk-ant-oat01-DOGfoodDOGfood0123456789-made-up"; // gitleaks:allow

#[derive(World, Default)]
struct Run {
    recorder: Option<Recorder>,
    /// Where this scenario's commands run.
    dir: PathBuf,
    /// Extra environment for its commands.
    env: Vec<(String, String)>,
    /// The last command's stdout and stderr.
    output: String,
}

impl fmt::Debug for Run {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Run").field("dir", &self.dir).finish_non_exhaustive()
    }
}

impl Run {
    fn recorder(&mut self) -> &mut Recorder {
        self.recorder.as_mut().expect("the before hook made a recorder")
    }

    fn declare(&mut self, value: &str) {
        self.recorder().secret(value).expect("the token is a valid secret");
    }
}

#[given("DOGFOOD_TOKEN holds a made-up token, declared as a secret")]
fn token_made_up(run: &mut Run) {
    run.env.push(("DOGFOOD_TOKEN".into(), TOKEN.into()));
    run.declare(TOKEN);
}

#[given("the token in DOGFOOD_TOKEN is declared as a secret")]
fn token_from_env(run: &mut Run) {
    let token = std::env::var("DOGFOOD_TOKEN").expect("DOGFOOD_TOKEN is set");
    run.declare(&token);
}

#[when(regex = r"^I run `(.*)`$")]
fn i_run(run: &mut Run, step: &GherkinStep, command: String) {
    let bin = run.dir.join("bin");
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    let out = Command::new("sh")
        .arg("-c")
        .arg(&command)
        .current_dir(&run.dir)
        .env("PATH", path)
        .env("POPCORN_CASTS", "casts")
        .envs(run.env.iter().map(|(k, v)| (k, v)))
        .output()
        .expect("sh runs");
    let output = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    run.recorder().exchange(step.position.line, &command, &output).expect("the step is known");
    run.output = output;
}

#[then(expr = "the output is {string}")]
fn output_is(run: &mut Run, expected: String) {
    assert_eq!(run.output.trim_end(), expected);
}

#[then(regex = r"^the output is:$")]
fn output_is_block(run: &mut Run, step: &GherkinStep) {
    let expected = step.docstring.as_deref().expect("a doc string").trim();
    assert_eq!(run.output.trim_end(), expected);
}

#[then(expr = "the output contains {string}")]
fn output_contains(run: &mut Run, expected: String) {
    assert!(run.output.contains(&expected), "{expected:?} not in:\n{}", run.output);
}

/// The feature's path as the cast names it: relative to `tests/`, or else
/// to the directory the harness runs in.
fn feature_path(path: Option<&Path>) -> String {
    let Some(path) = path else { return "unnamed.feature".into() };
    let tests = Path::new(MANIFEST_DIR).join("tests");
    let cwd = std::env::current_dir().unwrap_or_default();
    let relative = path.strip_prefix(&tests).or_else(|_| path.strip_prefix(&cwd)).unwrap_or(path);
    relative.to_string_lossy().into_owned()
}

/// A fresh directory for one scenario's commands: a copy of `fixtures/`, and
/// `bin/dogfood` (this harness).
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(MANIFEST_DIR)
        .join("target/dogfood")
        .join(format!("{}-{}", std::process::id(), popcorn_slug(name)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("bin")).expect("scratch directory");
    let exe = std::env::current_exe().expect("the harness's path");
    std::os::unix::fs::symlink(exe, dir.join("bin/dogfood")).expect("link dogfood");
    // Copied, not linked: cucumber's `--input` glob does not follow links.
    std::fs::create_dir(dir.join("fixtures")).expect("fixtures directory");
    for entry in std::fs::read_dir(Path::new(MANIFEST_DIR).join("tests/fixtures")).expect("tests/fixtures") {
        let from = entry.expect("a fixture").path();
        std::fs::copy(&from, dir.join("fixtures").join(from.file_name().expect("a name"))).expect("copy a fixture");
    }
    dir
}

fn popcorn_slug(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect()
}

fn casts_dir() -> PathBuf {
    std::env::var_os("POPCORN_CASTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(MANIFEST_DIR).join("target/casts"))
}

fn main() {
    let features = Path::new(MANIFEST_DIR).join("tests/features");
    let summary = futures::executor::block_on(
        Run::cucumber()
            .before(|feature, _, scenario, run| {
                Box::pin(async move {
                    let identity = Scenario {
                        feature: feature_path(feature.path.as_deref()),
                        name: scenario.name.clone(),
                        tags: scenario.tags.clone(),
                        description: scenario.description.clone().unwrap_or_default(),
                    };
                    let steps = scenario
                        .steps
                        .iter()
                        .map(|s| Step { key: s.position.line, keyword: s.keyword.trim().into(), text: s.value.clone() })
                        .collect();
                    run.recorder = Some(Recorder::new(identity, steps));
                    run.dir = scratch(&scenario.name);
                })
            })
            .after(|_, _, _, finished, run| {
                Box::pin(async move {
                    let Some(run) = run else { return };
                    let Some(recorder) = run.recorder.take() else { return };
                    let outcome = match finished {
                        ScenarioFinished::StepPassed => Outcome::Passed,
                        _ => Outcome::Failed,
                    };
                    // A failed scenario's directory is kept, to look into.
                    if outcome == Outcome::Passed {
                        let _ = std::fs::remove_dir_all(&run.dir);
                    }
                    // Any error fails the scenario: a panic here is a failed hook.
                    match recorder.finish(outcome) {
                        Err(e) => panic!("{e}"),
                        Ok(Some(cast)) => {
                            cast.write_under(&casts_dir()).expect("the cast is written");
                        }
                        Ok(None) => {}
                    }
                })
            })
            .run(features),
    );
    // Exit without a panic: its message names the thread, which differs from
    // run to run, and a run of this harness is itself recorded.
    if summary.execution_has_failed() {
        std::process::exit(1);
    }
}
