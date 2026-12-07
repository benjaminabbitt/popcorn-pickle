//! The dogfood harness: runs `tests/features` with cucumber and records each
//! scenario as a cast, passing or failing, with popcorn-pickle itself.
//!
//! A scenario tagged `@expect-error`, or every scenario of a run given
//! `--expect-error`, fails on purpose (a demo): its failure is recorded and
//! the run still passes, while its passing fails the run. Any other failure
//! is recorded too, and fails the run.
//!
//! Casts go under `$POPCORN_CASTS` (`just casts` sets it to `samples/`), or
//! `target/casts` by default. Each scenario runs its commands with `sh` in a
//! scratch directory holding a copy of `tests/fixtures`, where
//! `dogfood` on the PATH is this harness again, so a scenario can run a
//! fixture feature and look at the casts it wrote.

use cucumber::event::{ScenarioFinished, StepError};
use cucumber::gherkin::Step as GherkinStep;
use cucumber::{cli, given, then, when, StatsWriter as _, World};
use popcorn_pickle::capture::{Outcome, Recorder, Step};
use popcorn_pickle::cast::Scenario;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

const MANIFEST_DIR: &str = env!("CARGO_MANIFEST_DIR");

/// A made-up token, shaped like a Claude Code OAuth token.
const TOKEN: &str = "sk-ant-oat01-DOGfoodDOGfood0123456789-made-up"; // gitleaks:allow

/// Scenarios that failed as expected, and that ended otherwise than expected
/// without failing a hook (an unexpected failure).
static EXPECTED_FAILURES: AtomicUsize = AtomicUsize::new(0);
static UNEXPECTED_FAILURES: AtomicUsize = AtomicUsize::new(0);

/// The tag that marks a scenario as a failure on purpose.
const EXPECT_ERROR: &str = "expect-error";

#[derive(cli::Args)]
struct Cli {
    /// Expect every scenario of this run to fail (a demo): a failure is
    /// recorded and passes, a pass is the error.
    #[arg(long)]
    expect_error: bool,
}

#[derive(World, Default)]
struct Run {
    recorder: Option<Recorder>,
    /// The step running, by line: the one that failed, if one does.
    step: usize,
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
    /// Note the step now running.
    fn at(&mut self, step: &GherkinStep) {
        self.step = step.position.line;
    }

    fn recorder(&mut self) -> &mut Recorder {
        self.recorder.as_mut().expect("the before hook made a recorder")
    }

    fn declare(&mut self, value: &str) {
        self.recorder().secret(value).expect("the token is a valid secret");
    }
}

#[given("DOGFOOD_TOKEN holds a made-up token, declared as a secret")]
fn token_made_up(run: &mut Run, step: &GherkinStep) {
    run.at(step);
    run.env.push(("DOGFOOD_TOKEN".into(), TOKEN.into()));
    run.declare(TOKEN);
}

#[given("the token in DOGFOOD_TOKEN is declared as a secret")]
fn token_from_env(run: &mut Run, step: &GherkinStep) {
    run.at(step);
    let token = std::env::var("DOGFOOD_TOKEN").expect("DOGFOOD_TOKEN is set");
    run.declare(&token);
}

#[when(regex = r"^I run `(.*)`$")]
fn i_run(run: &mut Run, step: &GherkinStep, command: String) {
    run.at(step);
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

/// The command printed the token itself: the run saw it, whatever its cast
/// shows.
#[then("the output holds the real token")]
fn output_holds_the_token(run: &mut Run, step: &GherkinStep) {
    run.at(step);
    let token = run.env.iter().find(|(k, _)| k == "DOGFOOD_TOKEN").map(|(_, v)| v.clone()).expect("DOGFOOD_TOKEN");
    // Never the token in the message: it is not declared to cucumber's output.
    assert!(run.output.contains(&token), "the output does not hold the token");
}

#[then(expr = "the output is {string}")]
fn output_is(run: &mut Run, step: &GherkinStep, expected: String) {
    run.at(step);
    assert_eq!(run.output.trim_end(), expected);
}

#[then(regex = r"^the output is:$")]
fn output_is_block(run: &mut Run, step: &GherkinStep) {
    run.at(step);
    let expected = step.docstring.as_deref().expect("a doc string").trim();
    assert_eq!(run.output.trim_end(), expected);
}

#[then(expr = "the output contains {string}")]
fn output_contains(run: &mut Run, step: &GherkinStep, expected: String) {
    run.at(step);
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

/// What a failed step said: its panic message as written.
fn failure_message(error: &StepError) -> String {
    match error {
        StepError::Panic(info) => info
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| info.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_else(|| error.to_string()),
        other => other.to_string(),
    }
}

fn main() {
    let features = Path::new(MANIFEST_DIR).join("tests/features");
    let opts = cli::Opts::<_, _, _, Cli>::parsed();
    let expect_all = opts.custom.expect_error;
    let summary = futures::executor::block_on(
        Run::cucumber()
            .before(move |feature, _, scenario, run| {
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
                    let mut recorder = Recorder::new(identity, steps);
                    if expect_all || scenario.tags.iter().any(|t| t == EXPECT_ERROR) {
                        recorder.expect_failure();
                    }
                    run.recorder = Some(recorder);
                    run.dir = scratch(&scenario.name);
                })
            })
            .after(|_, _, _, finished, run| {
                Box::pin(async move {
                    let Some(run) = run else { return };
                    let Some(mut recorder) = run.recorder.take() else { return };
                    let outcome = match finished {
                        ScenarioFinished::StepPassed => Outcome::Passed,
                        ScenarioFinished::StepFailed(_, _, error) => {
                            recorder.failed_at(run.step, &failure_message(error)).expect("the step is known");
                            Outcome::Failed
                        }
                        _ => Outcome::Failed,
                    };
                    let step_failed = matches!(finished, ScenarioFinished::StepFailed(..));
                    match recorder.finish(outcome) {
                        Ok(cast) => {
                            if let Some(cast) = cast {
                                cast.write_under(&casts_dir()).expect("the cast is written");
                            }
                            if outcome == Outcome::Failed && step_failed {
                                EXPECTED_FAILURES.fetch_add(1, Ordering::SeqCst);
                            }
                            let _ = std::fs::remove_dir_all(&run.dir);
                        }
                        // The scenario has failed already; its cast shows
                        // where. Its directory is kept, to look into.
                        Err(e @ popcorn_pickle::capture::Error::ScenarioFailed(_)) => {
                            e.cast().expect("a failed run's cast").write_under(&casts_dir()).expect("the cast is written");
                            UNEXPECTED_FAILURES.fetch_add(1, Ordering::SeqCst);
                        }
                        // Any other error fails the scenario: a panic here
                        // is a failed hook. A pass that was expected to fail
                        // still writes its cast first.
                        Err(e) => {
                            if let Some(cast) = e.cast() {
                                cast.write_under(&casts_dir()).expect("the cast is written");
                            }
                            panic!("{e}")
                        }
                    }
                })
            })
            .with_cli(opts)
            .run(features),
    );
    // Failures on purpose are not failures of the run; anything else is.
    let expected = EXPECTED_FAILURES.load(Ordering::SeqCst);
    if expected > 0 {
        println!("{expected} failed as expected");
    }
    let failed = summary.parsing_errors() > 0
        || summary.hook_errors() > 0
        || summary.failed_steps() > expected
        || UNEXPECTED_FAILURES.load(Ordering::SeqCst) > 0;
    // Exit without a panic: its message names the thread, which differs from
    // run to run, and a run of this harness is itself recorded.
    if failed {
        std::process::exit(1);
    }
}
