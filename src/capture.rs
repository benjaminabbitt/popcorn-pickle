//! The harness-agnostic capture: what a recorded scenario needs, whichever
//! runner fed it. A harness names the scenario and its steps, reports each
//! command's input and output against the step that ran it (an exchange),
//! or a terminal session's real output and input as they happened, and
//! finishes with the scenario's outcome. A failed run is recorded too,
//! marked failed, and is an error unless the recorder was told to expect
//! it.

use crate::cast::{Cast, Event, Kind, Scenario};
use crate::secret::{Leak, Place, Refused, Secrets, MIN_SECRET_CHARS};
use crate::timing::Timing;
use std::fmt;
use std::time::Duration;

/// The longest pause a session's replay keeps, unless
/// [`Recorder::idle_limit`] says otherwise: a longer real wait (an agent
/// thinking) plays as this long, as asciinema's `idle_time_limit` does.
pub const DEFAULT_IDLE_LIMIT: Duration = Duration::from_secs(2);

/// Why a recording could not be made.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// An exchange named a step the recorder was not given.
    UnknownStep(usize),
    /// The scenario passed but no command ran: there is nothing to show.
    NothingRecorded,
    /// [`Recorder::secret`] was given fewer than [`MIN_SECRET_CHARS`]
    /// characters: too short to redact without redacting ordinary text.
    SecretTooShort,
    /// [`Recorder::secret`] was given a value with a control character
    /// (a line break, an escape): trim it before declaring it.
    SecretUnprintable,
    /// The cast built could contain a secret, so there is none. Names where
    /// and what kind, never the text that matched. A harness must fail the
    /// scenario on this, as on any error from [`Recorder::finish`].
    SecretInCast { place: Place, leak: Leak },
    /// The scenario failed and failure was not expected. The cast of the
    /// failed run (checked for secrets like any other) is carried, so the
    /// harness can write it, then fail the scenario. See [`Error::cast`].
    ScenarioFailed(Box<Cast>),
    /// [`Recorder::expect_failure`] was called but the scenario passed. The
    /// cast of the passing run is carried, as for [`Error::ScenarioFailed`].
    PassedButExpectedToFail(Box<Cast>),
}

impl Error {
    /// The cast an error still carries: only [`Error::ScenarioFailed`] and
    /// [`Error::PassedButExpectedToFail`] have one. Never a cast that
    /// failed its secret check: that is [`Error::SecretInCast`], with none.
    pub fn cast(&self) -> Option<&Cast> {
        match self {
            Error::ScenarioFailed(cast) | Error::PassedButExpectedToFail(cast) => Some(cast),
            _ => None,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::UnknownStep(key) => write!(f, "an exchange named step {key}, which the recorder was not given"),
            Error::NothingRecorded => write!(f, "the scenario passed but no command ran"),
            Error::SecretTooShort => {
                write!(f, "a secret must have at least {MIN_SECRET_CHARS} characters")
            }
            Error::SecretUnprintable => write!(f, "a secret must not contain control characters"),
            Error::SecretInCast { place, leak } => {
                write!(f, "no cast: {leak} found in {place}")
            }
            Error::ScenarioFailed(_) => write!(f, "the scenario failed (its cast shows where)"),
            Error::PassedButExpectedToFail(_) => write!(f, "the scenario passed but was expected to fail"),
        }
    }
}

impl std::error::Error for Error {}

/// How the scenario ended. Either way there is a cast (unless it could
/// hold a secret); a failure is an error unless it was expected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Passed,
    Failed,
}

/// One step of the scenario as written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    /// What the harness will name this step by when it reports an exchange
    /// against it: any value unique within the scenario (a line number, an
    /// ordinal).
    pub key: usize,
    pub keyword: String,
    pub text: String,
}

/// What a terminal session did at a moment: what the pty gave its reader,
/// or what the harness sent it.
enum Io {
    Output(Vec<u8>),
    Input(String),
}

pub struct Recorder {
    scenario: Scenario,
    steps: Vec<Step>,
    timing: Timing,
    exchanges: Vec<(usize, String, String)>,
    /// A terminal session's I/O: the step it came in, and when (from any
    /// fixed origin: only the gaps count).
    session: Vec<(usize, Duration, Io)>,
    idle_limit: Duration,
    /// The session's pty size, columns and rows, if the harness gave it.
    size: Option<(u16, u16)>,
    secrets: Secrets,
    expect_failure: bool,
    /// The step that failed, and what the harness said about it.
    failure: Option<(usize, String)>,
}

impl Recorder {
    pub fn new(scenario: Scenario, steps: Vec<Step>) -> Recorder {
        Recorder {
            scenario,
            steps,
            timing: Timing::default(),
            exchanges: Vec::new(),
            session: Vec::new(),
            idle_limit: DEFAULT_IDLE_LIMIT,
            size: None,
            secrets: Secrets::default(),
            expect_failure: false,
            failure: None,
        }
    }

    /// This scenario is meant to fail (a deliberate failure, for a demo):
    /// [`Recorder::finish`] then returns the cast of a failed run as `Ok`,
    /// and a pass is the error ([`Error::PassedButExpectedToFail`]).
    pub fn expect_failure(&mut self) {
        self.expect_failure = true;
    }

    /// The step that failed, and what the harness reports about it (an
    /// assertion's message). The cast stops at that step, the later steps
    /// having not run, and shows `✗ failed: <step>` and `message` after its
    /// commands. Redacted and checked like everything else.
    pub fn failed_at(&mut self, step: usize, message: &str) -> Result<(), Error> {
        if !self.steps.iter().any(|s| s.key == step) {
            return Err(Error::UnknownStep(step));
        }
        self.failure = Some((step, message.to_string()));
        Ok(())
    }

    /// A value that must never reach the cast (a token in the run's
    /// environment). Declare it any time before [`Recorder::finish`]; it is
    /// redacted from every input, output, step label and scenario field,
    /// and the cast is checked for it. Refused, rather than redacting
    /// ordinary text, if shorter than [`MIN_SECRET_CHARS`] characters or
    /// carrying a control character.
    pub fn secret(&mut self, value: &str) -> Result<(), Error> {
        self.secrets.add(value).map_err(|refused| match refused {
            Refused::TooShort => Error::SecretTooShort,
            Refused::Unprintable => Error::SecretUnprintable,
        })
    }

    /// A command a step ran: `input` as it was typed, `output` as the binary
    /// printed it (the harness merges its streams as it sees fit).
    pub fn exchange(&mut self, step: usize, input: &str, output: &str) -> Result<(), Error> {
        if !self.steps.iter().any(|s| s.key == step) {
            return Err(Error::UnknownStep(step));
        }
        self.exchanges.push((step, input.to_string(), output.to_string()));
        Ok(())
    }

    /// What a terminal session's pty gave its reader during `step`: `bytes`
    /// as read, which arrived at `at` (from any fixed origin, such as the
    /// session's start; only the gaps count). Shown exactly as read, at its
    /// real time, with pauses longer than [`Recorder::idle_limit`] cut to
    /// that. The chunks of a session are one stream: a character, or a
    /// secret, split across two reads is decoded, and redacted, whole.
    /// Bytes that are not UTF-8 show as U+FFFD (an asciicast is text).
    pub fn session_output(&mut self, step: usize, at: Duration, bytes: &[u8]) -> Result<(), Error> {
        self.known(step)?;
        self.session.push((step, at, Io::Output(bytes.to_vec())));
        Ok(())
    }

    /// What the harness sent the session's pty during `step` (keys, a
    /// message and its Enter), at `at` on the same clock as
    /// [`Recorder::session_output`]. A terminal never draws its input, so
    /// neither does the cast: if the output that follows starts with the
    /// pty's echo of it, that echo is typed out at the synthesised typing
    /// speed, which is the only time a session's replay makes up. Input
    /// nothing echoes is never shown.
    pub fn session_input(&mut self, step: usize, at: Duration, text: &str) -> Result<(), Error> {
        self.known(step)?;
        self.session.push((step, at, Io::Input(text.to_string())));
        Ok(())
    }

    /// The longest pause a session's replay keeps ([`DEFAULT_IDLE_LIMIT`]
    /// unless set): a longer real wait plays as this long.
    pub fn idle_limit(&mut self, limit: Duration) {
        self.idle_limit = limit;
    }

    /// The session's pty size, which the cast then has: a full-screen
    /// program draws for the size it was given. Without it a cast is 100
    /// columns wide and as tall as its output, within 12 to 40 rows.
    pub fn terminal_size(&mut self, cols: u16, rows: u16) {
        self.size = Some((cols, rows));
    }

    fn known(&self, step: usize) -> Result<(), Error> {
        if self.steps.iter().any(|s| s.key == step) {
            Ok(())
        } else {
            Err(Error::UnknownStep(step))
        }
    }

    /// The cast of the run, passed or failed.
    ///
    /// A failed run's cast is marked failed (its header names the outcome
    /// and, given [`Recorder::failed_at`], the failing step) and comes back
    /// inside [`Error::ScenarioFailed`], unless [`Recorder::expect_failure`]
    /// was called; then it is `Ok`, and a pass is
    /// [`Error::PassedButExpectedToFail`].
    ///
    /// Declared secrets are redacted from everything the cast is built from
    /// before any timing is synthesised, and the built cast is verified as a
    /// whole: if it could still hold a secret (a declared one in any form
    /// looked for, a fragment of one, or a token-shaped string), the result
    /// is [`Error::SecretInCast`] and there is no cast, whatever the
    /// outcome or expectation. A harness must fail the scenario on any
    /// `Err` (writing the cast first, if it carries one).
    pub fn finish(self, outcome: Outcome) -> Result<Cast, Error> {
        let session_shows = self.session.iter().any(|(_, _, io)| matches!(io, Io::Output(b) if !b.is_empty()));
        if outcome == Outcome::Passed && self.exchanges.is_empty() && !session_shows {
            return Err(Error::NothingRecorded);
        }
        // A pass has no failing step, whatever the harness reported.
        let failure = match outcome {
            Outcome::Passed => None,
            Outcome::Failed => self.failure.as_ref(),
        };
        // Redact at the boundary: nothing below sees a declared secret, so
        // keystrokes, line pacing and dwell can neither split one nor
        // reveal its length.
        let redact = |text: &str| self.secrets.redact(text);
        let scenario = Scenario {
            feature: redact(&self.scenario.feature),
            name: redact(&self.scenario.name),
            tags: self.scenario.tags.iter().map(|t| redact(t)).collect(),
            description: dedent(&redact(&self.scenario.description)),
        };
        let exchanges: Vec<(usize, String, String)> = self
            .exchanges
            .iter()
            .map(|(key, input, output)| (*key, redact(input), redact(output)))
            .collect();
        // The steps that ran: up to the failing one, when the harness named it.
        let ran = match failure {
            Some((key, _)) => self.steps.iter().position(|s| s.key == *key).map_or(self.steps.len(), |i| i + 1),
            None => self.steps.len(),
        };
        let ran = &self.steps[..ran];
        let mut session = self.session_played(ran);
        let mut clock = Clock { at: 0.0, events: Vec::new() };
        let mut screen = Screen { at_prompt: !session_shows, at_line_start: true };
        if screen.at_prompt {
            clock.show(Kind::Output, "$ ");
        }
        let mut replay = Replay { last: None, echo: None, enter: false };
        let mut previous_marker: Option<f64> = None;
        let mut failed_step = None;
        for (index, step) in ran.iter().enumerate() {
            let label = redact(&format!("{} {}", step.keyword, step.text));
            let played: Vec<Played> = session.iter().take_while(|p| p.step == step.key).cloned().collect();
            session.drain(..played.len());
            // A step's marker lands on its first session event, after the
            // pause before it, and at least a step's base dwell after the
            // last marker, so every step has a moment of its own.
            if let Some(first) = played.first() {
                clock.wait(replay.gap(first.at, self.idle_limit));
            }
            if let Some(previous) = previous_marker {
                clock.at = clock.at.max(previous + self.timing.step_base);
            }
            clock.show(Kind::Marker, &label);
            previous_marker = Some(clock.at);
            let mut words = label.split_whitespace().count();
            for (i, p) in played.iter().enumerate() {
                if i > 0 {
                    clock.wait(replay.gap(p.at, self.idle_limit));
                }
                replay.last = Some(p.at);
                match &p.io {
                    Shown::Input(text) => replay.input(text),
                    Shown::Output(text) => {
                        words += text.split_whitespace().count();
                        replay.output(&self.timing, &mut clock, &mut screen, text);
                    }
                }
            }
            for (_, input, output) in exchanges.iter().filter(|(k, ..)| *k == step.key) {
                if !screen.at_prompt {
                    clock.show(Kind::Output, if screen.at_line_start { "$ " } else { "\r\n$ " });
                }
                self.perform(&mut clock, input, output);
                screen = Screen { at_prompt: true, at_line_start: false };
                words += input.split_whitespace().count() + output.split_whitespace().count();
            }
            let failed_here = failure.filter(|(key, _)| *key == step.key);
            if let Some((_, message)) = failed_here {
                let message = redact(message);
                words += message.split_whitespace().count();
                screen.leave_line(&mut clock);
                show_failure(&mut clock, Some(&label), &message);
                failed_step = Some(label);
            }
            // Hold the step on screen, so the next marker comes later and
            // every step has a moment of its own. A session's step needs no
            // hold but the last: its real time is its moment.
            let last = failed_here.is_some() || index + 1 == ran.len();
            if played.is_empty() || last {
                clock.wait(self.timing.dwell(words));
            }
            if failed_here.is_some() {
                // The later steps did not run: they get no marker.
                break;
            }
        }
        if outcome == Outcome::Failed && failed_step.is_none() {
            // Failed, but not at a step the harness named.
            screen.leave_line(&mut clock);
            show_failure(&mut clock, None, "");
            clock.wait(self.timing.dwell(1));
        }
        // Close after the last step's dwell: a player hides a marker that is
        // not before the end, so the cast must end strictly after it. An
        // empty output changes nothing on screen.
        clock.show(Kind::Output, "");
        let rows = clock
            .events
            .iter()
            .filter(|e| e.kind == Kind::Output)
            .map(|e| e.data.matches('\n').count())
            .sum::<usize>();
        let (width, height) = self.size.unwrap_or((100, (rows + 2).clamp(12, 40) as u16));
        let cast = Cast {
            width,
            height,
            title: scenario.name.clone(),
            scenario,
            events: clock.events,
            outcome,
            failed_step,
        };
        // Fail closed: a cast that could hold a secret is not returned, in
        // an error or otherwise.
        crate::secret::verify(&cast, &self.secrets)
            .map_err(|(place, leak)| Error::SecretInCast { place, leak })?;
        match (outcome, self.expect_failure) {
            (Outcome::Passed, false) | (Outcome::Failed, true) => Ok(cast),
            (Outcome::Failed, false) => Err(Error::ScenarioFailed(Box::new(cast))),
            (Outcome::Passed, true) => Err(Error::PassedButExpectedToFail(Box::new(cast))),
        }
    }

    /// The session's I/O of the steps that ran, in step order and, within
    /// a step, in time order; its output decoded and redacted as one
    /// stream, so a character or a secret split across reads is whole.
    /// Input is redacted on its own: it is never shown, only matched
    /// against its echo.
    fn session_played(&self, ran: &[Step]) -> Vec<Played> {
        let mut ordered: Vec<&(usize, Duration, Io)> = Vec::new();
        for step in ran {
            let start = ordered.len();
            ordered.extend(self.session.iter().filter(|(key, ..)| *key == step.key));
            ordered[start..].sort_by_key(|(_, at, _)| *at);
        }
        let reads: Vec<&[u8]> = ordered
            .iter()
            .filter_map(|(_, _, io)| match io {
                Io::Output(bytes) => Some(bytes.as_slice()),
                Io::Input(_) => None,
            })
            .collect();
        let mut outputs = self.secrets.redact_stream(&decode(&reads)).into_iter();
        ordered
            .into_iter()
            .map(|(step, at, io)| Played {
                step: *step,
                at: at.as_secs_f64(),
                io: match io {
                    Io::Output(_) => Shown::Output(outputs.next().expect("one text per read")),
                    Io::Input(text) => Shown::Input(self.secrets.redact(text)),
                },
            })
            .collect()
    }

    /// Type `input` after the prompt already shown, "print" `output`, and
    /// show the next prompt.
    fn perform(&self, clock: &mut Clock, input: &str, output: &str) {
        let timing = &self.timing;
        for (c, delay) in input.chars().zip(timing.keystrokes(input)) {
            clock.wait(delay);
            clock.show(Kind::Output, &c.to_string());
        }
        clock.wait(timing.before_enter);
        clock.show(Kind::Output, "\r\n");
        clock.wait(timing.before_output);
        let lines: Vec<&str> = output.lines().collect();
        let delay = timing.output_lines(lines.len());
        for line in lines {
            clock.wait(delay);
            clock.show(Kind::Output, &format!("{line}\r\n"));
        }
        clock.wait(timing.after_output);
        clock.show(Kind::Output, "$ ");
    }
}

/// Replace the prompt left after the step's commands with a red
/// `✗ failed: <step>` line, then the harness's message as it is, a line
/// at a time.
fn show_failure(clock: &mut Clock, label: Option<&str>, message: &str) {
    let what = label.map_or("✗ failed".to_string(), |l| format!("✗ failed: {l}"));
    clock.show(Kind::Output, &format!("\r\x1b[K\x1b[1;31m{what}\x1b[0m\r\n"));
    for line in message.lines() {
        clock.wait(0.05);
        clock.show(Kind::Output, &format!("{line}\r\n"));
    }
}

/// `reads` decoded as one UTF-8 stream, a text per read: a character
/// split across reads belongs to the read that completes it. Invalid bytes,
/// and a character the stream ends inside, become U+FFFD.
fn decode(reads: &[&[u8]]) -> Vec<String> {
    let mut texts = Vec::with_capacity(reads.len());
    let mut carry: Vec<u8> = Vec::new();
    for (i, read) in reads.iter().enumerate() {
        carry.extend_from_slice(read);
        let mut text = String::new();
        let mut rest: &[u8] = &carry;
        loop {
            match std::str::from_utf8(rest) {
                Ok(valid) => {
                    text.push_str(valid);
                    rest = &[];
                    break;
                }
                Err(e) => {
                    let (valid, bad) = rest.split_at(e.valid_up_to());
                    text.push_str(std::str::from_utf8(valid).expect("valid up to here"));
                    match e.error_len() {
                        Some(len) => {
                            text.push(char::REPLACEMENT_CHARACTER);
                            rest = &bad[len..];
                        }
                        // Cut off: wait for the next read.
                        None => {
                            rest = bad;
                            break;
                        }
                    }
                }
            }
        }
        let rest = rest.to_vec();
        carry = if i + 1 == reads.len() && !rest.is_empty() {
            text.push(char::REPLACEMENT_CHARACTER);
            Vec::new()
        } else {
            rest
        };
        texts.push(text);
    }
    texts
}

/// One moment of a session, ready to replay: redacted, at its real time in
/// seconds.
#[derive(Clone)]
struct Played {
    step: usize,
    at: f64,
    io: Shown,
}

#[derive(Clone)]
enum Shown {
    Output(String),
    Input(String),
}

/// Where the cursor was left: on popcorn's own `$ ` prompt, and at the
/// start of a line.
struct Screen {
    at_prompt: bool,
    at_line_start: bool,
}

impl Screen {
    /// Before the failure line: a line of its own, unless on the prompt
    /// (which the failure line replaces) or at a line's start already.
    fn leave_line(&mut self, clock: &mut Clock) {
        if !self.at_prompt && !self.at_line_start {
            clock.show(Kind::Output, "\r\n");
            self.at_line_start = true;
        }
    }
}

/// A session being replayed: the real time of its last event, and the
/// echo still to type of the last input sent.
struct Replay {
    last: Option<f64>,
    /// The input's characters, and how many of them are typed already.
    echo: Option<(Vec<char>, usize)>,
    /// The input ended with Enter: pause before what follows its echo.
    enter: bool,
}

impl Replay {
    /// The pause before an event at `at`: the real one, cut to `limit`.
    fn gap(&self, at: f64, limit: Duration) -> f64 {
        self.last.map_or(0.0, |last| (at - last).max(0.0).min(limit.as_secs_f64()))
    }

    fn input(&mut self, text: &str) {
        let keys = text.trim_end_matches(['\r', '\n']);
        self.enter = keys.len() < text.len();
        self.echo = Some((keys.chars().collect(), 0));
    }

    /// Show `text`, a session's output, at the clock's time; if it begins
    /// with the echo of the last input, type that echo out first.
    fn output(&mut self, timing: &Timing, clock: &mut Clock, screen: &mut Screen, text: &str) {
        if text.is_empty() {
            return;
        }
        let mut rest = text;
        if let Some((keys, typed)) = self.echo.as_mut() {
            let delays = timing.keystrokes(&keys.iter().collect::<String>());
            let mut chars = rest.chars();
            while let (Some(&key), Some(c)) = (keys.get(*typed), chars.clone().next()) {
                if key != c {
                    break;
                }
                if *typed > 0 {
                    clock.wait(delays[*typed]);
                }
                clock.show(Kind::Output, &c.to_string());
                chars.next();
                *typed += 1;
            }
            let matched = rest.len() - chars.as_str().len();
            rest = chars.as_str();
            let done = *typed == keys.len();
            if done || !rest.is_empty() || matched == 0 {
                // Typed in full, or the output went its own way.
                let enter = done && self.enter;
                self.echo = None;
                self.enter = enter;
            }
        }
        if !rest.is_empty() {
            if self.enter && self.echo.is_none() {
                clock.wait(timing.before_enter);
                self.enter = false;
            }
            clock.show(Kind::Output, rest);
        }
        screen.at_prompt = false;
        screen.at_line_start = text.ends_with('\n');
    }
}

/// A description block as written under its `Scenario:` line: blank lines
/// at either end dropped, the indentation its lines share removed (relative
/// indentation kept), trailing spaces trimmed, lines joined with `\n`.
fn dedent(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    let Some(first) = lines.iter().position(|l| !l.is_empty()) else {
        return String::new();
    };
    let last = lines.iter().rposition(|l| !l.is_empty()).unwrap_or(first);
    let lines = &lines[first..=last];
    let indent = lines
        .iter()
        .filter(|l| !l.is_empty())
        .map(|l| l.len() - l.trim_start_matches([' ', '\t']).len())
        .min()
        .unwrap_or(0);
    lines
        .iter()
        .map(|l| if l.is_empty() { "" } else { &l[indent..] })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The recording's time so far, and its events.
struct Clock {
    at: f64,
    events: Vec<Event>,
}

impl Clock {
    fn wait(&mut self, seconds: f64) {
        self.at += seconds;
    }

    fn show(&mut self, kind: Kind, data: &str) {
        let time = (self.at * 1000.0).round() / 1000.0;
        self.events.push(Event { time, kind, data: data.to_string() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn scenario() -> Scenario {
        Scenario {
            feature: "cli/init.feature".into(),
            name: "A first init".into(),
            tags: vec!["cast".into()],
            description: String::new(),
        }
    }

    fn steps() -> Vec<Step> {
        vec![
            Step { key: 10, keyword: "Given".into(), text: "an empty project".into() },
            Step { key: 11, keyword: "When".into(), text: "I run \"ctxloom init\"".into() },
            Step { key: 12, keyword: "Then".into(), text: "the command succeeds".into() },
        ]
    }

    fn recorded() -> Recorder {
        let mut r = Recorder::new(scenario(), steps());
        r.exchange(11, "ctxloom init --bare", "initialised\nnext: edit\n").unwrap();
        r
    }

    const CANARY: &str = "canary-secret-0123456789";
    const TOKEN: &str = "sk-ant-oat01-FAKEfakeFAKEfake0123456789-not-real"; // gitleaks:allow

    /// No trace of `secret` in the cast: not in its rendered text, raw or
    /// JSON-escaped, and not in its output reassembled across events.
    fn assert_absent(cast: &Cast, secret: &str) {
        let rendered = cast.render();
        let escaped = serde_json::to_string(secret).unwrap();
        let escaped = &escaped[1..escaped.len() - 1];
        assert!(!rendered.contains(secret), "{rendered}");
        assert!(!rendered.contains(escaped), "{rendered}");
        assert!(!shown(cast).contains(secret));
        assert!(!rendered.contains(&secret[..12]), "{rendered}");
    }

    fn passed() -> Cast {
        recorded().finish(Outcome::Passed).unwrap()
    }

    fn markers(cast: &Cast) -> Vec<(f64, String)> {
        cast.events
            .iter()
            .filter(|e| e.kind == Kind::Marker)
            .map(|e| (e.time, e.data.clone()))
            .collect()
    }

    fn shown(cast: &Cast) -> String {
        cast.events
            .iter()
            .filter(|e| e.kind == Kind::Output)
            .map(|e| e.data.as_str())
            .collect()
    }

    // --- secrets ---

    #[test]
    fn test_a_secret_in_a_typed_command_is_redacted_before_it_is_typed() {
        let mut r = recorded();
        r.secret(CANARY).unwrap();
        r.exchange(12, &format!("login --token {CANARY}"), "ok\n").unwrap();
        let cast = r.finish(Outcome::Passed).unwrap();
        assert_absent(&cast, CANARY);
        assert!(shown(&cast).contains("$ login --token «redacted»\r\nok\r\n"), "{}", shown(&cast));
    }

    #[test]
    fn test_a_secret_in_output_is_redacted() {
        let mut r = Recorder::new(scenario(), steps());
        r.secret(TOKEN).unwrap();
        r.exchange(11, "env", &format!("TOKEN={TOKEN}\nok\n")).unwrap();
        let cast = r.finish(Outcome::Passed).unwrap();
        assert_absent(&cast, TOKEN);
        assert!(shown(&cast).contains("TOKEN=«redacted»\r\n"));
    }

    #[test]
    fn test_a_secret_on_two_output_lines_is_redacted_on_both() {
        let mut r = Recorder::new(scenario(), steps());
        r.secret(CANARY).unwrap();
        r.exchange(11, "x", &format!("a {CANARY}\nb {CANARY}\n")).unwrap();
        let cast = r.finish(Outcome::Passed).unwrap();
        assert_absent(&cast, CANARY);
        assert_eq!(shown(&cast).matches("«redacted»").count(), 2);
    }

    #[test]
    fn test_a_secret_wrapped_across_two_output_lines_yields_no_cast() {
        let mut r = Recorder::new(scenario(), steps());
        r.secret(CANARY).unwrap();
        let (a, b) = CANARY.split_at(10);
        r.exchange(11, "x", &format!("{a}\n{b}\n")).unwrap();
        assert!(matches!(r.finish(Outcome::Passed), Err(Error::SecretInCast { place: Place::Output(_), .. })));
    }

    #[test]
    fn test_a_secret_a_session_draws_in_pieces_by_moving_the_cursor_yields_no_cast() {
        // No read holds the secret in one run, so nothing is redacted; the
        // screen shows it whole.
        let mut r = Recorder::new(scenario(), steps());
        r.secret(CANARY).unwrap();
        r.terminal_size(80, 24);
        r.session_output(11, secs(0.0), b"\x1b[2J\x1b[1;17H23456789").unwrap();
        r.session_output(11, secs(0.1), b"\x1b[1;9Hecret-01\x1b[1;1Hcanary-s").unwrap();
        r.session_output(11, secs(0.2), b"\x1b[2J").unwrap();
        let result = r.finish(Outcome::Passed);
        assert!(
            matches!(result, Err(Error::SecretInCast { place: Place::Output(_), leak: Leak::Declared(0) })),
            "{result:?}"
        );
    }

    #[test]
    fn test_a_secret_in_a_step_label_is_redacted_and_not_counted_by_its_length() {
        let mut steps = steps();
        steps[0].text = format!("the token {CANARY}");
        let mut r = Recorder::new(scenario(), steps);
        r.secret(CANARY).unwrap();
        r.exchange(11, "x", "").unwrap();
        let cast = r.finish(Outcome::Passed).unwrap();
        assert_absent(&cast, CANARY);
        assert_eq!(markers(&cast)[0].1, "Given the token «redacted»");
    }

    #[test]
    fn test_a_secret_in_the_scenario_name_feature_or_tags_is_redacted() {
        let scenario = Scenario {
            feature: format!("cli/{CANARY}.feature"),
            name: format!("Login with {CANARY}"),
            tags: vec![CANARY.into()],
            description: String::new(),
        };
        let mut r = Recorder::new(scenario, steps());
        r.secret(CANARY).unwrap();
        r.exchange(11, "x", "").unwrap();
        let cast = r.finish(Outcome::Passed).unwrap();
        assert_absent(&cast, CANARY);
        assert_eq!(cast.title, "Login with «redacted»");
        assert_eq!(cast.scenario.name, "Login with «redacted»");
        assert_eq!(cast.scenario.feature, "cli/«redacted».feature");
        assert_eq!(cast.scenario.tags, ["«redacted»"]);
        assert!(!cast.scenario.cast_path().to_string_lossy().contains("canary"));
    }

    fn described(description: &str) -> Recorder {
        let scenario = Scenario { description: description.into(), ..scenario() };
        let mut r = Recorder::new(scenario, steps());
        r.exchange(11, "x", "").unwrap();
        r
    }

    #[test]
    fn test_the_description_is_carried_with_its_common_indentation_trimmed() {
        let text = "\n    Why this scenario exists.\n\n    It shows:\n      - one thing\n    \n";
        let cast = described(text).finish(Outcome::Passed).unwrap();
        assert_eq!(cast.scenario().description, "Why this scenario exists.\n\nIt shows:\n  - one thing");
        let header: serde_json::Value = serde_json::from_str(cast.render().lines().next().unwrap()).unwrap();
        assert_eq!(header["gherkin"]["description"], "Why this scenario exists.\n\nIt shows:\n  - one thing");
    }

    #[test]
    fn test_only_spaces_and_tabs_count_as_indentation() {
        let cast = described("  \u{3000}wide\n  narrow").finish(Outcome::Passed).unwrap();
        assert_eq!(cast.scenario().description, "\u{3000}wide\nnarrow");
        // Other Unicode spaces are text: never cut, whatever their width.
        let cast = described("\u{3000}a\n \u{3000}b").finish(Outcome::Passed).unwrap();
        assert_eq!(cast.scenario().description, "\u{3000}a\n \u{3000}b");
    }

    #[test]
    fn test_an_already_flush_description_is_unchanged() {
        let cast = described("One line.\nAnother.").finish(Outcome::Passed).unwrap();
        assert_eq!(cast.scenario().description, "One line.\nAnother.");
    }

    #[test]
    fn test_no_description_leaves_the_header_without_one() {
        let cast = described("").finish(Outcome::Passed).unwrap();
        assert!(!cast.render().contains("description"));
        let blank = described("  \n \n").finish(Outcome::Passed).unwrap();
        assert_eq!(blank.render(), cast.render());
    }

    #[test]
    fn test_a_secret_in_the_description_is_redacted() {
        let mut r = described(&format!("  Logs in with\n  {CANARY} as the token."));
        r.secret(CANARY).unwrap();
        let cast = r.finish(Outcome::Passed).unwrap();
        assert_absent(&cast, CANARY);
        assert_eq!(cast.scenario().description, "Logs in with\n«redacted» as the token.");
    }

    #[test]
    fn test_an_undeclared_token_in_the_description_yields_no_cast() {
        let r = described(&format!("Uses {TOKEN}."));
        assert_eq!(
            r.finish(Outcome::Passed),
            Err(Error::SecretInCast { place: Place::Description, leak: Leak::Token("anthropic") })
        );
    }

    #[test]
    fn test_a_json_escaped_secret_in_output_is_redacted() {
        let secret = r#"canary"quote\back-0123456789"#;
        let mut r = Recorder::new(scenario(), steps());
        r.secret(secret).unwrap();
        let json = serde_json::json!({ "token": secret }).to_string();
        r.exchange(11, "cat creds.json", &json).unwrap();
        r.exchange(11, &format!("echo '{secret}'"), secret).unwrap();
        let cast = r.finish(Outcome::Passed).unwrap();
        assert_absent(&cast, secret);
        assert!(shown(&cast).contains(r#"{"token":"«redacted»"}"#), "{}", shown(&cast));
    }

    #[test]
    fn test_a_secret_declared_after_its_exchange_is_still_redacted() {
        let mut r = Recorder::new(scenario(), steps());
        r.exchange(11, "env", &format!("T={CANARY}")).unwrap();
        r.secret(CANARY).unwrap();
        assert_absent(&r.finish(Outcome::Passed).unwrap(), CANARY);
    }

    #[test]
    fn test_an_undeclared_token_in_output_yields_an_error_and_no_cast() {
        let mut r = Recorder::new(scenario(), steps());
        r.exchange(11, "env", &format!("ANTHROPIC_API_KEY={TOKEN}\n")).unwrap();
        assert!(matches!(
            r.finish(Outcome::Passed),
            Err(Error::SecretInCast { place: Place::Output(_), leak: Leak::Token("anthropic") })
        ));
    }

    #[test]
    fn test_a_printed_prefix_of_a_declared_secret_yields_no_cast() {
        let mut r = Recorder::new(scenario(), steps());
        r.secret(CANARY).unwrap();
        r.exchange(11, "whoami", &format!("token {}...\n", &CANARY[..16])).unwrap();
        assert!(matches!(
            r.finish(Outcome::Passed),
            Err(Error::SecretInCast { leak: Leak::Fragment(0), .. })
        ));
    }

    #[test]
    fn test_a_declared_secret_that_never_appears_changes_nothing() {
        let mut r = recorded();
        r.secret(CANARY).unwrap();
        r.secret(TOKEN).unwrap();
        assert_eq!(r.finish(Outcome::Passed).unwrap(), passed());
    }

    #[test]
    fn test_the_redaction_reveals_nothing_of_the_secret_length() {
        let run = |secret: &str| {
            let mut steps = steps();
            steps[0].text = format!("the token {secret}");
            let mut r = Recorder::new(scenario(), steps);
            r.secret(secret).unwrap();
            r.exchange(11, &format!("login {secret}"), &format!("{secret}\n")).unwrap();
            r.finish(Outcome::Passed).unwrap()
        };
        // Same cast, timing and size included, whatever the length.
        assert_eq!(run("abcdefgh").render(), run(TOKEN).render());
    }

    #[test]
    fn test_a_too_short_or_empty_secret_is_refused() {
        let mut r = recorded();
        assert_eq!(r.secret(""), Err(Error::SecretTooShort));
        assert_eq!(r.secret("short"), Err(Error::SecretTooShort));
        assert_eq!(r.secret("token\n0123456789"), Err(Error::SecretUnprintable));
    }

    #[test]
    fn test_a_failed_scenario_with_a_secret_yields_no_cast_even_when_failure_is_expected() {
        for expect in [false, true] {
            let mut r = Recorder::new(scenario(), steps());
            if expect {
                r.expect_failure();
            }
            r.exchange(11, "env", TOKEN).unwrap();
            assert!(matches!(r.finish(Outcome::Failed), Err(Error::SecretInCast { .. })), "{expect}");
        }
    }

    #[test]
    fn test_a_passed_scenario_expected_to_fail_with_a_secret_yields_no_cast() {
        let mut r = Recorder::new(scenario(), steps());
        r.expect_failure();
        r.exchange(11, "env", TOKEN).unwrap();
        assert!(matches!(r.finish(Outcome::Passed), Err(Error::SecretInCast { .. })));
    }

    #[test]
    fn test_a_secret_in_the_failure_message_is_redacted() {
        let mut r = recorded();
        r.secret(CANARY).unwrap();
        r.failed_at(11, &format!("expected {CANARY}")).unwrap();
        let cast = r.finish(Outcome::Failed).unwrap_err().cast().unwrap().clone();
        assert_absent(&cast, CANARY);
        assert!(shown(&cast).contains("expected «redacted»"), "{}", shown(&cast));
    }

    #[test]
    fn test_a_token_in_the_failure_message_yields_no_cast() {
        let mut r = recorded();
        r.expect_failure();
        r.failed_at(11, &format!("expected {TOKEN}")).unwrap();
        assert!(matches!(r.finish(Outcome::Failed), Err(Error::SecretInCast { place: Place::Output(_), .. })));
    }

    #[test]
    fn test_errors_never_show_the_secret_in_display_or_debug() {
        let mut r = Recorder::new(scenario(), steps());
        r.secret(CANARY).unwrap();
        r.exchange(11, "x", &format!("{}\n", &CANARY[..16])).unwrap();
        let fragment = r.finish(Outcome::Passed).unwrap_err();
        let mut r = Recorder::new(scenario(), steps());
        r.exchange(11, "x", TOKEN).unwrap();
        let token = r.finish(Outcome::Passed).unwrap_err();
        let refused = recorded().secret("tiny-pw").unwrap_err();
        let mut r = Recorder::new(scenario(), steps());
        r.secret(CANARY).unwrap();
        r.secret(TOKEN).unwrap();
        r.exchange(11, CANARY, TOKEN).unwrap();
        r.failed_at(11, &format!("{CANARY} != {TOKEN}")).unwrap();
        let failed = r.finish(Outcome::Failed).unwrap_err();
        assert!(failed.cast().is_some());
        for e in [fragment, token, refused, failed] {
            for text in [format!("{e}"), format!("{e:?}"), format!("{e:#?}")] {
                for secret in [CANARY, TOKEN, "tiny-pw"] {
                    assert!(!text.contains(&secret[..7]), "{text}");
                }
                assert!(!text.contains("oat01"), "{text}");
            }
        }
    }

    #[test]
    fn test_a_secret_anywhere_in_random_runs_never_reaches_a_cast() {
        // Property: whatever surrounds or splits it, a declared secret is
        // either redacted or there is no cast.
        let mut seed: u64 = 42;
        let mut below = |n: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            ((seed >> 33) as usize) % n
        };
        let (mut casts, mut refused) = (0, 0);
        let alphabet: Vec<char> = "ab \n-_\"\\\u{1b}[m".chars().collect();
        for round in 0..300 {
            let secret = if round % 2 == 0 { CANARY } else { TOKEN };
            let noise = |below: &mut dyn FnMut(usize) -> usize| -> String {
                (0..below(8)).map(|_| alphabet[below(alphabet.len())]).collect()
            };
            // The secret whole, or cut by noise.
            let cut = below(secret.len() + 1);
            let body = if below(3) == 0 {
                format!("{}{}{}", &secret[..cut], noise(&mut below), &secret[cut..])
            } else {
                secret.to_string()
            };
            let text = format!("{}{}{}", noise(&mut below), body, noise(&mut below));
            let mut r = Recorder::new(scenario(), steps());
            r.secret(secret).unwrap();
            match below(3) {
                0 => r.exchange(11, &text, "").unwrap(),
                1 => r.exchange(11, "x", &text).unwrap(),
                _ => r.exchange(11, "x", &serde_json::json!({ "t": text }).to_string()).unwrap(),
            }
            match r.finish(Outcome::Passed) {
                Ok(cast) => {
                    assert_absent(&cast, secret);
                    casts += 1;
                }
                Err(Error::SecretInCast { .. }) => refused += 1,
                other => panic!("{other:?}"),
            }
        }
        // Both ways out were exercised.
        assert!(casts > 100 && refused > 10, "{casts} casts, {refused} refused");
    }

    #[test]
    fn test_a_passed_scenario_yields_a_cast_titled_by_the_scenario() {
        let cast = passed();
        assert_eq!(cast.title, "A first init");
        assert_eq!(cast.scenario, scenario());
    }

    // --- failures ---

    fn failed_at_11() -> Recorder {
        let mut r = recorded();
        r.failed_at(11, "assertion failed\n  left: 1\n right: 2").unwrap();
        r
    }

    #[test]
    fn test_a_failed_scenario_is_an_error_that_still_carries_its_cast() {
        let err = failed_at_11().finish(Outcome::Failed).unwrap_err();
        assert!(matches!(err, Error::ScenarioFailed(_)), "{err:?}");
        let cast = err.cast().expect("the cast of the failed run");
        assert_eq!(cast.outcome(), Outcome::Failed);
        assert_eq!(cast.failed_step(), Some("When I run \"ctxloom init\""));
        assert_eq!(cast.title(), "A first init");
    }

    #[test]
    fn test_a_failed_scenario_expected_to_fail_yields_its_cast() {
        let mut r = failed_at_11();
        r.expect_failure();
        let cast = r.finish(Outcome::Failed).unwrap();
        assert_eq!(cast.outcome(), Outcome::Failed);
    }

    #[test]
    fn test_a_passed_scenario_expected_to_fail_is_an_error_that_still_carries_its_cast() {
        let mut r = recorded();
        r.expect_failure();
        let err = r.finish(Outcome::Passed).unwrap_err();
        assert!(matches!(err, Error::PassedButExpectedToFail(_)), "{err:?}");
        assert_eq!(err.cast().unwrap().outcome(), Outcome::Passed);
        assert!(err.to_string().contains("expected to fail"), "{err}");
    }

    #[test]
    fn test_a_passed_cast_is_marked_passed_with_no_failing_step() {
        let cast = passed();
        assert_eq!(cast.outcome(), Outcome::Passed);
        assert_eq!(cast.failed_step(), None);
    }

    #[test]
    fn test_the_failing_step_shows_its_failure_on_screen_after_its_commands() {
        let cast = failed_at_11().finish(Outcome::Failed).unwrap_err().cast().unwrap().clone();
        let screen = shown(&cast);
        let output = screen.find("next: edit").unwrap();
        let failure = screen.find("✗ failed: When I run \"ctxloom init\"").expect(&screen);
        assert!(output < failure, "{screen}");
        assert!(screen.contains("assertion failed\r\n  left: 1\r\n right: 2\r\n"), "{screen}");
    }

    #[test]
    fn test_steps_after_the_failing_one_did_not_run_and_are_not_marked() {
        let cast = failed_at_11().finish(Outcome::Failed).unwrap_err().cast().unwrap().clone();
        let labels: Vec<String> = markers(&cast).into_iter().map(|(_, l)| l).collect();
        assert_eq!(labels, ["Given an empty project", "When I run \"ctxloom init\""]);
        assert!(markers(&cast).last().unwrap().0 < cast.duration());
    }

    #[test]
    fn test_a_failure_with_no_known_step_marks_every_step_and_says_so_at_the_end() {
        let cast = recorded().finish(Outcome::Failed).unwrap_err().cast().unwrap().clone();
        assert_eq!(cast.failed_step(), None);
        assert_eq!(markers(&cast).len(), 3);
        assert!(shown(&cast).contains("✗ failed\x1b[0m\r\n"), "{}", shown(&cast));
    }

    #[test]
    fn test_a_failed_scenario_with_nothing_recorded_still_yields_its_cast() {
        let mut r = Recorder::new(scenario(), steps());
        r.failed_at(10, "no project").unwrap();
        let err = r.finish(Outcome::Failed).unwrap_err();
        assert!(shown(err.cast().unwrap()).contains("no project"));
    }

    #[test]
    fn test_a_failure_at_an_unknown_step_is_refused() {
        let mut r = recorded();
        assert_eq!(r.failed_at(99, "x"), Err(Error::UnknownStep(99)));
    }

    #[test]
    fn test_a_passed_scenario_with_no_command_is_an_error_not_an_empty_cast() {
        let r = Recorder::new(scenario(), steps());
        assert_eq!(r.finish(Outcome::Passed), Err(Error::NothingRecorded));
    }

    #[test]
    fn test_an_exchange_for_an_unknown_step_is_refused() {
        let mut r = Recorder::new(scenario(), steps());
        assert_eq!(r.exchange(99, "x", "y"), Err(Error::UnknownStep(99)));
    }

    #[test]
    fn test_one_marker_per_step_labelled_keyword_then_text_in_order() {
        let labels: Vec<String> = markers(&passed()).into_iter().map(|(_, l)| l).collect();
        assert_eq!(
            labels,
            ["Given an empty project", "When I run \"ctxloom init\"", "Then the command succeeds"]
        );
    }

    #[test]
    fn test_the_first_marker_is_at_time_zero() {
        assert_eq!(markers(&passed())[0].0, 0.0);
    }

    #[test]
    fn test_every_step_has_its_own_strictly_later_marker_time() {
        let m = markers(&passed());
        assert!(m.windows(2).all(|w| w[0].0 < w[1].0), "{m:?}");
    }

    #[test]
    fn test_steps_without_commands_get_distinct_times_before_and_after_the_command() {
        let mut steps = steps();
        steps.insert(1, Step { key: 20, keyword: "And".into(), text: "a daemon".into() });
        steps.push(Step { key: 21, keyword: "And".into(), text: "the output says so".into() });
        let mut r = Recorder::new(scenario(), steps);
        r.exchange(11, "ctxloom init --bare", "initialised\n").unwrap();
        let m = markers(&r.finish(Outcome::Passed).unwrap());
        assert_eq!(m.len(), 5);
        assert!(m.windows(2).all(|w| w[0].0 < w[1].0), "{m:?}");
    }

    #[test]
    fn test_the_last_marker_is_strictly_before_the_end_of_the_cast() {
        let cast = passed();
        let last = markers(&cast).last().unwrap().0;
        assert!(last < cast.duration(), "{last} vs {}", cast.duration());
    }

    #[test]
    fn test_a_step_without_a_command_dwells_by_the_words_of_its_label() {
        let m = markers(&passed());
        // "Given an empty project": four words.
        let dwell = Timing::default().dwell(4);
        assert!((m[1].0 - m[0].0 - dwell).abs() < 1e-9, "{m:?}");
    }

    #[test]
    fn test_a_step_with_more_words_dwells_longer_up_to_the_cap() {
        let gap = |text: &str| {
            let steps = vec![
                Step { key: 1, keyword: "Given".into(), text: text.into() },
                Step { key: 2, keyword: "When".into(), text: "I run it".into() },
            ];
            let mut r = Recorder::new(scenario(), steps);
            r.exchange(2, "x", "").unwrap();
            let m = markers(&r.finish(Outcome::Passed).unwrap());
            m[1].0 - m[0].0
        };
        let short = gap("a project");
        let long = gap("a project with a daemon serving for this home and two engines");
        let huge = gap(&"word ".repeat(500));
        assert!(long > short, "{long} vs {short}");
        assert!(huge > long, "{huge} vs {long}");
        assert!((huge - Timing::default().step_max).abs() < 1e-9, "{huge}");
    }

    #[test]
    fn test_a_command_step_dwells_by_the_words_of_its_input_and_output_too() {
        let gap = |output: &str| {
            let mut r = Recorder::new(scenario(), steps());
            r.exchange(11, "ctxloom init", output).unwrap();
            let cast = r.finish(Outcome::Passed).unwrap();
            let prompt = cast.events.iter().rfind(|e| e.data == "$ ").unwrap().time;
            markers(&cast)[2].0 - prompt
        };
        assert!(gap("one two three four five six") > gap("one"));
    }

    #[test]
    fn test_a_step_marker_precedes_the_typing_of_its_command() {
        let cast = passed();
        let at = markers(&cast)[1].0;
        let first_typed = cast
            .events
            .iter()
            .find(|e| e.kind == Kind::Output && e.data == "c")
            .unwrap();
        assert!(first_typed.time > at);
    }

    #[test]
    fn test_the_typed_command_appears_after_a_prompt_then_the_output_with_crlf() {
        assert_eq!(
            shown(&passed()),
            "$ ctxloom init --bare\r\ninitialised\r\nnext: edit\r\n$ "
        );
    }

    #[test]
    fn test_the_command_is_typed_one_character_at_a_time() {
        let cast = passed();
        let typed: Vec<_> = cast
            .events
            .iter()
            .filter(|e| e.kind == Kind::Output && e.data.len() == 1 && e.data != "\n")
            .collect();
        assert!(typed.len() >= "ctxloom init --bare".len() - 1);
    }

    #[test]
    fn test_the_step_after_a_command_is_marked_after_the_output_is_shown() {
        let cast = passed();
        let last_marker = markers(&cast)[2].0;
        let last_line = cast
            .events
            .iter()
            .rfind(|e| e.kind == Kind::Output && e.data.contains("next: edit"))
            .unwrap();
        assert!(last_marker >= last_line.time);
    }

    #[test]
    fn test_event_times_never_go_backwards() {
        let cast = passed();
        assert!(cast.events.windows(2).all(|w| w[0].time <= w[1].time));
    }

    #[test]
    fn test_event_times_are_whole_milliseconds() {
        for e in passed().events {
            assert_eq!((e.time * 1000.0).round() / 1000.0, e.time);
        }
    }

    #[test]
    fn test_the_same_run_renders_the_same_cast() {
        assert_eq!(passed().render(), passed().render());
    }

    #[test]
    fn test_output_without_a_trailing_newline_still_returns_to_a_fresh_line() {
        let mut r = Recorder::new(scenario(), steps());
        r.exchange(11, "ctxloom version", "1.2.3").unwrap();
        let cast = r.finish(Outcome::Passed).unwrap();
        assert_eq!(shown(&cast), "$ ctxloom version\r\n1.2.3\r\n$ ");
    }

    #[test]
    fn test_a_command_with_no_output_shows_the_next_prompt_directly() {
        let mut r = Recorder::new(scenario(), steps());
        r.exchange(11, "true", "").unwrap();
        let cast = r.finish(Outcome::Passed).unwrap();
        assert_eq!(shown(&cast), "$ true\r\n$ ");
    }

    #[test]
    fn test_two_commands_in_one_step_are_shown_in_the_order_reported() {
        let mut r = Recorder::new(scenario(), steps());
        r.exchange(11, "first", "1\n").unwrap();
        r.exchange(11, "second", "2\n").unwrap();
        let text = shown(&r.finish(Outcome::Passed).unwrap());
        assert!(text.find("first").unwrap() < text.find("second").unwrap());
    }

    #[test]
    fn test_exchanges_follow_step_order_not_report_order() {
        let mut r = Recorder::new(scenario(), steps());
        r.exchange(12, "later", "b\n").unwrap();
        r.exchange(11, "earlier", "a\n").unwrap();
        let text = shown(&r.finish(Outcome::Passed).unwrap());
        assert!(text.find("earlier").unwrap() < text.find("later").unwrap());
    }

    #[test]
    fn test_the_screen_is_wide_and_tall_enough_for_the_output_within_limits() {
        let cast = passed();
        assert_eq!(cast.width, 100);
        assert!((12..=40).contains(&cast.height));
        let mut r = Recorder::new(scenario(), steps());
        r.exchange(11, "x", &"line\n".repeat(500)).unwrap();
        assert_eq!(r.finish(Outcome::Passed).unwrap().height, 40);
    }

    #[test]
    fn test_a_long_output_is_paced_within_the_cap() {
        let mut r = Recorder::new(scenario(), steps());
        r.exchange(11, "x", &"line\n".repeat(1000)).unwrap();
        let cast = r.finish(Outcome::Passed).unwrap();
        let lines: Vec<_> = cast.events.iter().filter(|e| e.data == "line\r\n").collect();
        let span = lines.last().unwrap().time - lines.first().unwrap().time;
        assert!(span <= Timing::default().output_cap + 1e-9, "{span}");
        // Typing, the cap, and at most one capped dwell per step.
        let t = Timing::default();
        let bound = 10.0 + 3.0 * t.step_max;
        assert!(cast.duration() < bound, "{}", cast.duration());
    }

    // --- exchanges render as they did before sessions ---

    #[test]
    fn test_exchange_casts_render_byte_for_byte_as_before_sessions() {
        let described = Scenario { description: "Why.".into(), ..scenario() };
        let mut r = Recorder::new(described.clone(), steps());
        r.exchange(11, "ctxloom init --bare", "initialised\nnext: edit\n").unwrap();
        r.exchange(12, "true", "").unwrap();
        assert_eq!(r.finish(Outcome::Passed).unwrap().render(), include_str!("../tests/golden/exchange-passed.cast"));
        let mut r = Recorder::new(described, steps());
        r.exchange(11, "ctxloom init --bare", "initialised\n").unwrap();
        r.failed_at(11, "assertion failed\n  left: 1").unwrap();
        r.expect_failure();
        assert_eq!(r.finish(Outcome::Failed).unwrap().render(), include_str!("../tests/golden/exchange-failed.cast"));
    }

    // --- sessions ---

    fn secs(s: f64) -> Duration {
        Duration::from_secs_f64(s)
    }

    /// The output events' times and data, markers left out.
    fn outputs(cast: &Cast) -> Vec<(f64, String)> {
        cast.events.iter().filter(|e| e.kind == Kind::Output).map(|e| (e.time, e.data.clone())).collect()
    }

    fn time_of(cast: &Cast, data: &str) -> f64 {
        cast.events.iter().find(|e| e.kind == Kind::Output && e.data == data).expect(data).time
    }

    /// A session: the prompt at 0 s, an answer typed at 1 s, its echo and
    /// the reply at 1.01 s, and the end of the session 100 s later.
    fn session() -> Recorder {
        let mut r = Recorder::new(scenario(), steps());
        r.session_output(10, secs(0.0), b"Your name? ").unwrap();
        r.session_input(11, secs(1.0), "Ben\n").unwrap();
        r.session_output(11, secs(1.01), b"Ben\r\nHello, Ben\r\n").unwrap();
        r.session_output(12, secs(101.0), b"bye\r\n").unwrap();
        r
    }

    #[test]
    fn test_a_session_shows_exactly_the_bytes_the_pty_produced_and_nothing_else() {
        let cast = session().finish(Outcome::Passed).unwrap();
        // No `$ ` prompt is drawn, and the input is not drawn: the pty's
        // echo of it is the only copy on screen.
        assert_eq!(shown(&cast), "Your name? Ben\r\nHello, Ben\r\nbye\r\n");
    }

    #[test]
    fn test_a_session_keeps_the_real_gaps_between_chunks() {
        let mut r = Recorder::new(scenario(), steps());
        r.session_output(11, secs(5.0), b"one\r\n").unwrap();
        r.session_output(11, secs(5.25), b"two\r\n").unwrap();
        r.session_output(11, secs(6.5), b"three\r\n").unwrap();
        let cast = r.finish(Outcome::Passed).unwrap();
        let one = time_of(&cast, "one\r\n");
        assert!((time_of(&cast, "two\r\n") - one - 0.25).abs() < 1e-9);
        assert!((time_of(&cast, "three\r\n") - one - 1.5).abs() < 1e-9);
    }

    #[test]
    fn test_a_long_pause_in_a_session_is_capped_at_the_idle_limit() {
        let cast = session().finish(Outcome::Passed).unwrap();
        let gap = time_of(&cast, "bye\r\n") - time_of(&cast, "\r\nHello, Ben\r\n");
        assert!((gap - DEFAULT_IDLE_LIMIT.as_secs_f64()).abs() < 1e-9, "{gap}");
        let mut r = session();
        r.idle_limit(secs(0.5));
        let cast = r.finish(Outcome::Passed).unwrap();
        let gap = time_of(&cast, "bye\r\n") - time_of(&cast, "\r\nHello, Ben\r\n");
        assert!((gap - 0.5).abs() < 1e-9, "{gap}");
    }

    #[test]
    fn test_the_echo_of_input_is_typed_out_at_the_synthesised_typing_speed() {
        let cast = session().finish(Outcome::Passed).unwrap();
        let o = outputs(&cast);
        let typed: Vec<&str> = o.iter().map(|(_, d)| d.as_str()).skip(1).take(4).collect();
        assert_eq!(typed, ["B", "e", "n", "\r\nHello, Ben\r\n"]);
        let t = Timing::default();
        let delays = t.keystrokes("Ben");
        assert!((o[2].0 - o[1].0 - delays[1]).abs() < 2e-3, "{o:?}");
        assert!((o[3].0 - o[2].0 - delays[2]).abs() < 2e-3, "{o:?}");
        assert!((o[4].0 - o[3].0 - t.before_enter).abs() < 2e-3, "{o:?}");
    }

    #[test]
    fn test_an_echo_split_across_chunks_is_still_typed() {
        let mut r = Recorder::new(scenario(), steps());
        r.session_input(11, secs(1.0), "Ben\n").unwrap();
        r.session_output(11, secs(1.01), b"Be").unwrap();
        r.session_output(11, secs(1.02), b"n\r\nhi\r\n").unwrap();
        let cast = r.finish(Outcome::Passed).unwrap();
        let data: Vec<String> = outputs(&cast).into_iter().map(|(_, d)| d).collect();
        assert_eq!(data, ["B", "e", "n", "\r\nhi\r\n", ""]);
    }

    #[test]
    fn test_input_that_is_not_echoed_is_never_shown() {
        let mut r = Recorder::new(scenario(), steps());
        r.session_input(11, secs(1.0), "secret answer\n").unwrap();
        r.session_output(11, secs(1.2), b"\x1b[2J(redrawn)\r\n").unwrap();
        let cast = r.finish(Outcome::Passed).unwrap();
        assert_eq!(shown(&cast), "\x1b[2J(redrawn)\r\n");
    }

    #[test]
    fn test_a_step_marker_lands_on_the_steps_first_event() {
        let cast = session().finish(Outcome::Passed).unwrap();
        let m = markers(&cast);
        assert_eq!(m[0].0, 0.0);
        assert_eq!(m[0].0, time_of(&cast, "Your name? "));
        // Step 11 begins with the input it sent; its echo follows.
        assert!(m[1].0 < time_of(&cast, "B"), "{m:?}");
        assert_eq!(m[2].0, time_of(&cast, "bye\r\n"));
        assert!(m[2].0 < cast.duration());
    }

    #[test]
    fn test_session_steps_whose_events_coincide_still_get_moments_of_their_own() {
        let mut r = Recorder::new(scenario(), steps());
        r.session_output(10, secs(1.0), b"a").unwrap();
        r.session_output(11, secs(1.0), b"b").unwrap();
        r.session_output(12, secs(1.0001), b"c").unwrap();
        let cast = r.finish(Outcome::Passed).unwrap();
        let m = markers(&cast);
        assert!(m.windows(2).all(|w| w[1].0 - w[0].0 >= Timing::default().step_base - 1e-9), "{m:?}");
        assert!(m.last().unwrap().0 < cast.duration());
        assert!(cast.events.windows(2).all(|w| w[0].time <= w[1].time));
    }

    #[test]
    fn test_events_reported_out_of_order_play_in_time_order_within_their_step() {
        let mut r = Recorder::new(scenario(), steps());
        r.session_output(11, secs(2.0), b"second").unwrap();
        r.session_output(11, secs(1.0), b"first ").unwrap();
        assert_eq!(shown(&r.finish(Outcome::Passed).unwrap()), "first second");
    }

    #[test]
    fn test_a_character_split_across_reads_is_decoded_whole() {
        let mut r = Recorder::new(scenario(), steps());
        let e = "é".as_bytes();
        r.session_output(11, secs(0.0), &[b'c', b'a', b'f', e[0]]).unwrap();
        r.session_output(11, secs(0.1), &[e[1], b'!']).unwrap();
        assert_eq!(shown(&r.finish(Outcome::Passed).unwrap()), "café!");
    }

    #[test]
    fn test_the_terminal_size_is_the_casts() {
        let mut r = session();
        r.terminal_size(132, 43);
        let cast = r.finish(Outcome::Passed).unwrap();
        assert_eq!((cast.width(), cast.height()), (132, 43));
    }

    #[test]
    fn test_session_io_for_an_unknown_step_is_refused() {
        let mut r = Recorder::new(scenario(), steps());
        assert_eq!(r.session_output(99, secs(0.0), b"x"), Err(Error::UnknownStep(99)));
        assert_eq!(r.session_input(99, secs(0.0), "x"), Err(Error::UnknownStep(99)));
    }

    #[test]
    fn test_a_session_with_input_but_no_output_has_nothing_to_show() {
        let mut r = Recorder::new(scenario(), steps());
        r.session_input(11, secs(0.0), "x\n").unwrap();
        assert_eq!(r.finish(Outcome::Passed), Err(Error::NothingRecorded));
    }

    #[test]
    fn test_an_exchange_after_session_output_starts_on_a_fresh_prompt() {
        let mut r = Recorder::new(scenario(), steps());
        r.session_output(11, secs(0.0), b"Your name? ").unwrap();
        r.exchange(12, "cat answer", "Ben\n").unwrap();
        assert_eq!(shown(&r.finish(Outcome::Passed).unwrap()), "Your name? \r\n$ cat answer\r\nBen\r\n$ ");
    }

    // --- sessions: secrets ---

    /// `text` cut into chunks at the given byte offsets, a second apart.
    fn chunked(text: &str, cuts: &[usize]) -> Recorder {
        let mut r = Recorder::new(scenario(), steps());
        let mut from = 0;
        for (i, cut) in cuts.iter().copied().chain([text.len()]).enumerate() {
            r.session_output(11, secs(i as f64), &text.as_bytes()[from..cut]).unwrap();
            from = cut;
        }
        r
    }

    #[test]
    fn test_a_secret_split_across_session_chunks_is_redacted_whole() {
        let text = format!("token: {CANARY} ok\r\n");
        // Cut inside the secret: after "token: canary-se", and again later.
        let mut r = chunked(&text, &[16, 25]);
        r.secret(CANARY).unwrap();
        let cast = r.finish(Outcome::Passed).unwrap();
        assert_absent(&cast, CANARY);
        assert_eq!(shown(&cast), "token: «redacted» ok\r\n");
        // «redacted» appears when the secret began to arrive; the chunk
        // left empty is dropped, and the rest keeps its own time, 2 s on.
        let o = outputs(&cast);
        assert_eq!(o[0].1, "token: «redacted»");
        assert_eq!(o[1].1, " ok\r\n");
        assert!((o[1].0 - o[0].0 - 2.0).abs() < 1e-9, "{o:?}");
    }

    #[test]
    fn test_a_secret_cut_at_every_byte_of_a_session_is_redacted_whole() {
        let text = format!("[{TOKEN}]");
        let cuts: Vec<usize> = (1..text.len()).collect();
        let mut r = chunked(&text, &cuts);
        r.secret(TOKEN).unwrap();
        let cast = r.finish(Outcome::Passed).unwrap();
        assert_absent(&cast, TOKEN);
        assert_eq!(shown(&cast), "[«redacted»]");
    }

    #[test]
    fn test_a_secret_split_across_session_chunks_by_an_escape_sequence_yields_no_cast() {
        let (a, b) = CANARY.split_at(10);
        let mut r = Recorder::new(scenario(), steps());
        r.secret(CANARY).unwrap();
        r.session_output(11, secs(0.0), format!("{a}\x1b[1m").as_bytes()).unwrap();
        r.session_output(11, secs(0.1), format!("{b}\r\n").as_bytes()).unwrap();
        assert!(matches!(r.finish(Outcome::Passed), Err(Error::SecretInCast { place: Place::Output(_), .. })));
    }

    #[test]
    fn test_a_prefix_of_a_secret_across_session_chunks_yields_no_cast() {
        let (a, b) = CANARY[..16].split_at(6);
        let mut r = Recorder::new(scenario(), steps());
        r.secret(CANARY).unwrap();
        r.session_output(11, secs(0.0), a.as_bytes()).unwrap();
        r.session_output(11, secs(0.1), format!("{b}...\r\n").as_bytes()).unwrap();
        assert!(matches!(r.finish(Outcome::Passed), Err(Error::SecretInCast { leak: Leak::Fragment(0), .. })));
    }

    #[test]
    fn test_an_undeclared_token_across_session_chunks_yields_no_cast() {
        let (a, b) = TOKEN.split_at(9);
        let mut r = Recorder::new(scenario(), steps());
        r.session_output(10, secs(0.0), a.as_bytes()).unwrap();
        r.session_output(11, secs(0.1), b.as_bytes()).unwrap();
        assert!(matches!(
            r.finish(Outcome::Passed),
            Err(Error::SecretInCast { leak: Leak::Token("anthropic"), .. })
        ));
    }

    #[test]
    fn test_a_secret_split_across_the_chunks_of_two_steps_is_redacted_whole() {
        let (a, b) = CANARY.split_at(12);
        let mut r = Recorder::new(scenario(), steps());
        r.secret(CANARY).unwrap();
        r.session_output(10, secs(0.0), format!("> {a}").as_bytes()).unwrap();
        r.session_output(11, secs(0.5), format!("{b} <\r\n").as_bytes()).unwrap();
        let cast = r.finish(Outcome::Passed).unwrap();
        assert_absent(&cast, CANARY);
        assert_eq!(shown(&cast), "> «redacted» <\r\n");
    }

    #[test]
    fn test_a_typed_secret_is_redacted_in_its_echo_and_typed_out_whatever_its_length() {
        let run = |secret: &str| {
            let mut r = Recorder::new(scenario(), steps());
            r.secret(secret).unwrap();
            r.session_output(10, secs(0.0), b"Token? ").unwrap();
            r.session_input(11, secs(1.0), &format!("{secret}\n")).unwrap();
            r.session_output(11, secs(1.01), format!("{secret}\r\nok\r\n").as_bytes()).unwrap();
            r.finish(Outcome::Passed).unwrap()
        };
        let cast = run(TOKEN);
        assert_absent(&cast, TOKEN);
        assert_eq!(shown(&cast), "Token? «redacted»\r\nok\r\n");
        // Typed one character of «redacted» at a time.
        assert!(outputs(&cast).iter().any(|(_, d)| d == "«"), "{:?}", outputs(&cast));
        assert_eq!(cast.render(), run("abcdefgh").render());
    }

    #[test]
    fn test_a_secret_anywhere_in_randomly_chunked_sessions_never_reaches_a_cast() {
        // Property: however the pty's reads cut the stream, a declared
        // secret is redacted whole or there is no cast; and what is shown
        // is what redacting the whole stream gives.
        let mut seed: u64 = 7;
        let mut below = |n: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            ((seed >> 33) as usize) % n.max(1)
        };
        let alphabet: Vec<char> = "ab \n-_\"\\\u{1b}[mé".chars().collect();
        let (mut casts, mut refused) = (0, 0);
        for round in 0..400 {
            let secret = if round % 2 == 0 { CANARY } else { TOKEN };
            let mut noise = |n: usize| -> String { (0..n).map(|_| alphabet[below(alphabet.len())]).collect() };
            let (n1, n2, n3) = (round % 5, round % 3, round % 7);
            let cut = round % (secret.len() + 1);
            // Whole, or interrupted by noise (an escape, a line break).
            let body = if round % 4 == 0 {
                format!("{}{}{}", &secret[..cut], noise(n1 + 1), &secret[cut..])
            } else {
                secret.to_string()
            };
            let text = format!("{}{}{}", noise(n2), body, noise(n3));
            let mut cuts: Vec<usize> = (0..round % 6).map(|i| (round * 7 + i * 13) % (text.len() + 1)).collect();
            cuts.retain(|c| text.is_char_boundary(*c));
            cuts.sort_unstable();
            cuts.dedup();
            let mut r = chunked(&text, &cuts);
            r.secret(secret).unwrap();
            match r.finish(Outcome::Passed) {
                Ok(cast) => {
                    assert_absent(&cast, secret);
                    casts += 1;
                }
                Err(Error::SecretInCast { .. }) => refused += 1,
                Err(Error::NothingRecorded) => {}
                other => panic!("{other:?}"),
            }
        }
        assert!(casts > 100 && refused > 10, "{casts} casts, {refused} refused");
    }

    // --- sessions: failures ---

    #[test]
    fn test_a_failed_session_shows_its_failure_after_the_failing_steps_output() {
        let mut r = session();
        r.failed_at(11, "expected \"Hello, Bob\"").unwrap();
        let err = r.finish(Outcome::Failed).unwrap_err();
        assert!(matches!(err, Error::ScenarioFailed(_)), "{err:?}");
        let cast = err.cast().unwrap();
        let screen = shown(cast);
        assert!(screen.starts_with("Your name? Ben\r\nHello, Ben\r\n"), "{screen}");
        assert!(screen.contains("✗ failed: When I run \"ctxloom init\""), "{screen}");
        assert!(screen.contains("expected \"Hello, Bob\"\r\n"), "{screen}");
        // Step 12 did not run: no marker, and its output is not shown.
        assert!(!screen.contains("bye"), "{screen}");
        assert_eq!(markers(cast).len(), 2);
        assert!(markers(cast).last().unwrap().0 < cast.duration());
        assert_eq!(cast.failed_step(), Some("When I run \"ctxloom init\""));
    }

    #[test]
    fn test_a_failure_mid_line_in_a_session_starts_on_a_line_of_its_own() {
        let mut r = Recorder::new(scenario(), steps());
        r.session_output(11, secs(0.0), b"Your name? ").unwrap();
        r.failed_at(11, "timed out").unwrap();
        r.expect_failure();
        let cast = r.finish(Outcome::Failed).unwrap();
        // The prompt the program printed stays; the failure goes below it.
        assert!(shown(&cast).starts_with("Your name? \r\n\r\x1b[K\x1b[1;31m✗ failed"), "{}", shown(&cast));
    }

    #[test]
    fn test_a_session_expected_to_fail_that_passes_is_an_error() {
        let mut r = session();
        r.expect_failure();
        assert!(matches!(r.finish(Outcome::Passed), Err(Error::PassedButExpectedToFail(_))));
    }

    #[test]
    fn test_a_failed_session_with_a_secret_split_across_chunks_yields_no_cast_even_when_expected() {
        let (a, b) = TOKEN.split_at(20);
        let mut r = Recorder::new(scenario(), steps());
        r.expect_failure();
        r.session_output(11, secs(0.0), a.as_bytes()).unwrap();
        r.session_output(11, secs(0.1), format!("\x1b[0m{b}").as_bytes()).unwrap();
        r.failed_at(11, "boom").unwrap();
        assert!(matches!(r.finish(Outcome::Failed), Err(Error::SecretInCast { .. })));
    }
}
