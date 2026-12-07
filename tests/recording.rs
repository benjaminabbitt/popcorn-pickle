//! The dogfood harness: runs `tests/features` with cucumber and records each
//! scenario as a cast, passing or failing, with popcorn-pickle itself.
//!
//! A scenario tagged `@expect-error`, or every scenario of a run given
//! `--expect-error`, fails on purpose (a demo): its failure is recorded and
//! the run still passes, while its passing fails the run. Any other failure
//! is recorded too, and fails the run. A step that matches no definition is
//! skipped, not failed, and is always an error, expected or not.
//!
//! Casts go under `$POPCORN_CASTS` (`just casts` sets it to `samples/`), or
//! `target/casts` by default. Each scenario runs its commands with `sh` in a
//! scratch directory under `target/`, with `$POPCORN_CASTS` set to its
//! `casts/`. A scenario runs a fixture feature the way a reader would, with
//! `cargo test -q --test recording -- --input tests/fixtures/<name>.feature`
//! (cargo finds this package above the scratch directory and runs the test
//! from the package root), then looks at the casts that run wrote.
//!
//! A scenario can also drive a terminal session: `When I start `<command>`
//! in a terminal` runs it on a pty with util-linux `script`, as ctxloom's
//! harness does. A thread reads the pty's output as it comes, noting each
//! read's time and the step running; the steps type into it and wait for
//! what it shows; and the recorder gets the reads and the typing with
//! their real times (session mode).

use cucumber::event::{ScenarioFinished, StepError};
use cucumber::gherkin::Step as GherkinStep;
use cucumber::{cli, given, then, when, StatsWriter as _, World};
use popcorn_pickle::capture::{Outcome, Recorder, Step};
use popcorn_pickle::cast::Scenario;
use popcorn_pickle::secret::REDACTED;
use std::fmt;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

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
    /// The values declared as secrets.
    secrets: Vec<String>,
    /// The last command's stdout and stderr as its cast shows them: each
    /// declared secret replaced by «redacted». The checks look at this, so a
    /// step reads as what is on screen.
    output: String,
    /// The terminal session the scenario drives, if it started one.
    session: Option<Session>,
}

/// What a session's pty gave its reader: the step running, when, the bytes.
type Reads = Arc<Mutex<Vec<(usize, Duration, Vec<u8>)>>>;

/// A command running on a pty under `script`.
struct Session {
    child: Child,
    stdin: Option<ChildStdin>,
    /// The session's clock starts here.
    start: Instant,
    /// The step running, for the reader to note against each read.
    step: Arc<AtomicUsize>,
    reads: Reads,
    /// How many reads are already handed to the recorder.
    recorded: usize,
    reader: Option<JoinHandle<()>>,
}

/// How long a step waits for a session to show something.
const SESSION_WAIT: Duration = Duration::from_secs(20);

impl fmt::Debug for Run {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Run").field("dir", &self.dir).finish_non_exhaustive()
    }
}

impl Run {
    /// Note the step now running.
    fn at(&mut self, step: &GherkinStep) {
        self.step = step.position.line;
        if let Some(session) = &self.session {
            session.step.store(self.step, Ordering::SeqCst);
        }
    }

    fn session(&mut self) -> &mut Session {
        self.session.as_mut().expect("a step started a terminal session")
    }

    /// Hand the session's new reads to the recorder.
    fn record_reads(&mut self) {
        let Some(session) = self.session.as_mut() else { return };
        let reads = session.reads.lock().expect("the reads");
        let new: Vec<_> = reads[session.recorded..].to_vec();
        drop(reads);
        session.recorded += new.len();
        for (step, at, bytes) in new {
            self.recorder().session_output(step, at, &bytes).expect("the step is known");
        }
    }

    /// Everything the session has shown so far, as its cast shows it.
    fn screen(&mut self) -> String {
        let reads = self.session().reads.lock().expect("the reads");
        let bytes: Vec<u8> = reads.iter().flat_map(|(_, _, b)| b.iter().copied()).collect();
        drop(reads);
        let text = String::from_utf8_lossy(&bytes).into_owned();
        self.secrets.iter().fold(text, |out, secret| out.replace(secret.as_str(), REDACTED))
    }

    /// Wait until the session has shown nothing new for a moment: before
    /// typing, so what is typed follows what the program printed; after,
    /// so the echo and the program's prompt reply belong to the step that
    /// typed.
    fn settle(&mut self) {
        let deadline = Instant::now() + SESSION_WAIT;
        let mut seen = usize::MAX;
        while Instant::now() < deadline {
            let now = self.session().reads.lock().expect("the reads").len();
            if now == seen {
                return;
            }
            seen = now;
            std::thread::sleep(Duration::from_millis(300));
        }
    }

    fn recorder(&mut self) -> &mut Recorder {
        self.recorder.as_mut().expect("the before hook made a recorder")
    }

    fn declare(&mut self, value: &str) {
        self.recorder().secret(value).expect("the token is a valid secret");
        self.secrets.push(value.to_string());
    }
}

#[given("DOGFOOD_TOKEN holds a made-up token, which the harness declares as a secret")]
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
    // One pipe for stdout and stderr, as a terminal has one screen: the
    // output is recorded in the order it was printed.
    let (mut reader, writer) = std::io::pipe().expect("a pipe");
    let mut child = {
        let mut sh = Command::new("sh");
        sh.arg("-c")
            .arg(&command)
            .current_dir(&run.dir)
            .env("POPCORN_CASTS", run.dir.join("casts"))
            .envs(run.env.iter().map(|(k, v)| (k, v)))
            .stdin(std::process::Stdio::null())
            .stdout(writer.try_clone().expect("a second writer"))
            .stderr(writer);
        // `sh` drops here, closing this process's writers, so the read
        // below ends when the command's do.
        sh.spawn().expect("sh runs")
    };
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut reader, &mut bytes).expect("the command's output");
    child.wait().expect("sh ends");
    let output = String::from_utf8_lossy(&bytes).into_owned();
    run.recorder().exchange(step.position.line, &command, &output).expect("the step is known");
    run.output = run.secrets.iter().fold(output, |out, secret| out.replace(secret.as_str(), REDACTED));
}

#[when(regex = r"^I start `(.*)` in a terminal$")]
fn start_session(run: &mut Run, step: &GherkinStep, command: String) {
    // `script` runs the command on a pty of its own and copies what the
    // pty shows to its stdout, and its stdin to the pty: the pty echoes
    // what is typed, as a terminal would. `-e` returns the command's exit
    // code, `-f` flushes each write.
    let (mut reader, writer) = std::io::pipe().expect("a pipe");
    let mut script = Command::new("script");
    script
        .args(["-qefc", &command, "/dev/null"])
        .current_dir(&run.dir)
        .env("POPCORN_CASTS", run.dir.join("casts"))
        .env("PS1", "$ ")
        .envs(run.env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::piped())
        .stdout(writer.try_clone().expect("a second writer"))
        .stderr(writer);
    let mut child = script.spawn().expect("script runs");
    drop(script);
    let start = Instant::now();
    let reads: Reads = Arc::default();
    let current = Arc::new(AtomicUsize::new(step.position.line));
    let thread = {
        let (reads, current) = (reads.clone(), current.clone());
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n @ 1..) = std::io::Read::read(&mut reader, &mut buf) {
                let read = (current.load(Ordering::SeqCst), start.elapsed(), buf[..n].to_vec());
                reads.lock().expect("the reads").push(read);
            }
        })
    };
    run.session = Some(Session {
        stdin: child.stdin.take(),
        child,
        start,
        step: current,
        reads,
        recorded: 0,
        reader: Some(thread),
    });
    run.at(step);
    // Wait for the program to show something (a prompt).
    let deadline = Instant::now() + SESSION_WAIT;
    while run.screen().is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    run.record_reads();
}

#[when(regex = r"^I type `(.*)` and press Enter$")]
fn type_line(run: &mut Run, step: &GherkinStep, text: String) {
    run.at(step);
    run.settle();
    run.record_reads();
    let line = format!("{text}\n");
    let session = run.session();
    let at = session.start.elapsed();
    let stdin = session.stdin.as_mut().expect("the session's input is open");
    stdin.write_all(line.as_bytes()).and_then(|()| stdin.flush()).expect("the session takes input");
    run.recorder().session_input(step.position.line, at, &line).expect("the step is known");
    // The echo, and whatever the program prints at once, belong to this
    // step: wait for it before the next step begins.
    run.settle();
    run.record_reads();
}

#[then(expr = "the terminal shows {string}")]
fn terminal_shows(run: &mut Run, step: &GherkinStep, expected: String) {
    run.at(step);
    let deadline = Instant::now() + SESSION_WAIT;
    while !run.screen().contains(&expected) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    run.record_reads();
    let screen = run.screen();
    assert!(screen.contains(&expected), "{expected:?} not shown:\n{screen}");
}

#[then(expr = "the session ends with exit code {int}")]
fn session_ends(run: &mut Run, step: &GherkinStep, code: i32) {
    run.at(step);
    let session = run.session();
    drop(session.stdin.take());
    let status = session.child.wait().expect("the session ends");
    session.reader.take().expect("a reader").join().expect("the reader ends");
    run.record_reads();
    assert_eq!(status.code(), Some(code));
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
    let cwd = std::env::current_dir().unwrap_or_default();
    // As given on the command line (`./tests/...` or `tests/...`), or absolute.
    let path: PathBuf = path.components().filter(|c| *c != std::path::Component::CurDir).collect();
    let path = path.strip_prefix(&cwd).unwrap_or(&path);
    let tests = Path::new(MANIFEST_DIR).join("tests");
    let relative = path.strip_prefix(&tests).or_else(|_| path.strip_prefix("tests")).unwrap_or(path);
    relative.to_string_lossy().into_owned()
}

/// A fresh directory for one scenario's commands, under `target/` so that
/// `cargo` run there finds this package.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(MANIFEST_DIR)
        .join("target/dogfood")
        .join(format!("{}-{}", std::process::id(), popcorn_slug(name)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch directory");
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
                    // A session still running (its scenario failed) is
                    // stopped; what it showed up to then is recorded.
                    if let Some(session) = run.session.as_mut() {
                        drop(session.stdin.take());
                        let _ = session.child.kill();
                        let _ = session.child.wait();
                        if let Some(reader) = session.reader.take() {
                            let _ = reader.join();
                        }
                    }
                    run.record_reads();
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
                    let result = recorder.finish(outcome);
                    // A failure on purpose must be a step failing. A step that
                    // matched no definition (a typo) was skipped, not failed:
                    // always an error, expected or not. The cast shows how far
                    // the run got.
                    if matches!(finished, ScenarioFinished::StepSkipped) {
                        if let Some(cast) = result.as_ref().ok().or_else(|| result.as_ref().err().and_then(|e| e.cast())) {
                            cast.write_under(&casts_dir()).expect("the cast is written");
                        }
                        if let Err(e @ popcorn_pickle::capture::Error::SecretInCast { .. }) = &result {
                            panic!("{e}");
                        }
                        panic!("a step matched no definition, so it was skipped: an error, even when failure is expected");
                    }
                    match result {
                        Ok(cast) => {
                            cast.write_under(&casts_dir()).expect("the cast is written");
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
