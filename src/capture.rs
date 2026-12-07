//! The harness-agnostic capture: what a recorded scenario needs, whichever
//! runner fed it. A harness names the scenario and its steps, reports each
//! command's input and output against the step that ran it, and finishes
//! with the scenario's outcome. A failed run is recorded too, marked
//! failed, and is an error unless the recorder was told to expect it.

use crate::cast::{Cast, Event, Kind, Scenario};
use crate::secret::{Leak, Place, Refused, Secrets, MIN_SECRET_CHARS};
use crate::timing::Timing;
use std::fmt;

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

pub struct Recorder {
    scenario: Scenario,
    steps: Vec<Step>,
    timing: Timing,
    exchanges: Vec<(usize, String, String)>,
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

    /// The cast of the run, passed or failed.
    ///
    /// A failed run's cast is marked failed (its header names the outcome
    /// and, given [`Recorder::failed_at`], the failing step) and comes back
    /// inside [`Error::ScenarioFailed`], unless [`Recorder::expect_failure`]
    /// was called; then it is `Ok`, and a pass is
    /// [`Error::PassedButExpectedToFail`]. The result is always `Some` on
    /// `Ok`.
    ///
    /// Declared secrets are redacted from everything the cast is built from
    /// before any timing is synthesised, and the built cast is verified as a
    /// whole: if it could still hold a secret (a declared one in any form
    /// looked for, a fragment of one, or a token-shaped string), the result
    /// is [`Error::SecretInCast`] and there is no cast, whatever the
    /// outcome or expectation. A harness must fail the scenario on any
    /// `Err` (writing the cast first, if it carries one).
    pub fn finish(self, outcome: Outcome) -> Result<Option<Cast>, Error> {
        if outcome == Outcome::Passed && self.exchanges.is_empty() {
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
        let mut clock = Clock { at: 0.0, events: Vec::new() };
        clock.show(Kind::Output, "$ ");
        let mut failed_step = None;
        for step in &self.steps {
            let label = redact(&format!("{} {}", step.keyword, step.text));
            clock.show(Kind::Marker, &label);
            let mut words = label.split_whitespace().count();
            for (_, input, output) in exchanges.iter().filter(|(k, ..)| *k == step.key) {
                self.perform(&mut clock, input, output);
                words += input.split_whitespace().count() + output.split_whitespace().count();
            }
            let failed_here = failure.filter(|(key, _)| *key == step.key);
            if let Some((_, message)) = failed_here {
                let message = redact(message);
                words += message.split_whitespace().count();
                show_failure(&mut clock, Some(&label), &message);
                failed_step = Some(label);
            }
            // Hold the step on screen, so the next marker comes later and
            // every step has a moment of its own.
            clock.wait(self.timing.dwell(words));
            if failed_here.is_some() {
                // The later steps did not run: they get no marker.
                break;
            }
        }
        if outcome == Outcome::Failed && failed_step.is_none() {
            // Failed, but not at a step the harness named.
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
        let cast = Cast {
            width: 100,
            height: (rows + 2).clamp(12, 40) as u16,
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
            (Outcome::Passed, false) | (Outcome::Failed, true) => Ok(Some(cast)),
            (Outcome::Failed, false) => Err(Error::ScenarioFailed(Box::new(cast))),
            (Outcome::Passed, true) => Err(Error::PassedButExpectedToFail(Box::new(cast))),
        }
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
        recorded().finish(Outcome::Passed).unwrap().expect("a cast")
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
        let cast = r.finish(Outcome::Passed).unwrap().unwrap();
        assert_absent(&cast, CANARY);
        assert!(shown(&cast).contains("$ login --token «redacted»\r\nok\r\n"), "{}", shown(&cast));
    }

    #[test]
    fn test_a_secret_in_output_is_redacted() {
        let mut r = Recorder::new(scenario(), steps());
        r.secret(TOKEN).unwrap();
        r.exchange(11, "env", &format!("TOKEN={TOKEN}\nok\n")).unwrap();
        let cast = r.finish(Outcome::Passed).unwrap().unwrap();
        assert_absent(&cast, TOKEN);
        assert!(shown(&cast).contains("TOKEN=«redacted»\r\n"));
    }

    #[test]
    fn test_a_secret_on_two_output_lines_is_redacted_on_both() {
        let mut r = Recorder::new(scenario(), steps());
        r.secret(CANARY).unwrap();
        r.exchange(11, "x", &format!("a {CANARY}\nb {CANARY}\n")).unwrap();
        let cast = r.finish(Outcome::Passed).unwrap().unwrap();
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
    fn test_a_secret_in_a_step_label_is_redacted_and_not_counted_by_its_length() {
        let mut steps = steps();
        steps[0].text = format!("the token {CANARY}");
        let mut r = Recorder::new(scenario(), steps);
        r.secret(CANARY).unwrap();
        r.exchange(11, "x", "").unwrap();
        let cast = r.finish(Outcome::Passed).unwrap().unwrap();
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
        let cast = r.finish(Outcome::Passed).unwrap().unwrap();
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
        let cast = described(text).finish(Outcome::Passed).unwrap().unwrap();
        assert_eq!(cast.scenario().description, "Why this scenario exists.\n\nIt shows:\n  - one thing");
        let header: serde_json::Value = serde_json::from_str(cast.render().lines().next().unwrap()).unwrap();
        assert_eq!(header["gherkin"]["description"], "Why this scenario exists.\n\nIt shows:\n  - one thing");
    }

    #[test]
    fn test_only_spaces_and_tabs_count_as_indentation() {
        let cast = described("  \u{3000}wide\n  narrow").finish(Outcome::Passed).unwrap().unwrap();
        assert_eq!(cast.scenario().description, "\u{3000}wide\nnarrow");
        // Other Unicode spaces are text: never cut, whatever their width.
        let cast = described("\u{3000}a\n \u{3000}b").finish(Outcome::Passed).unwrap().unwrap();
        assert_eq!(cast.scenario().description, "\u{3000}a\n \u{3000}b");
    }

    #[test]
    fn test_an_already_flush_description_is_unchanged() {
        let cast = described("One line.\nAnother.").finish(Outcome::Passed).unwrap().unwrap();
        assert_eq!(cast.scenario().description, "One line.\nAnother.");
    }

    #[test]
    fn test_no_description_leaves_the_header_without_one() {
        let cast = described("").finish(Outcome::Passed).unwrap().unwrap();
        assert!(!cast.render().contains("description"));
        let blank = described("  \n \n").finish(Outcome::Passed).unwrap().unwrap();
        assert_eq!(blank.render(), cast.render());
    }

    #[test]
    fn test_a_secret_in_the_description_is_redacted() {
        let mut r = described(&format!("  Logs in with\n  {CANARY} as the token."));
        r.secret(CANARY).unwrap();
        let cast = r.finish(Outcome::Passed).unwrap().unwrap();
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
        let cast = r.finish(Outcome::Passed).unwrap().unwrap();
        assert_absent(&cast, secret);
        assert!(shown(&cast).contains(r#"{"token":"«redacted»"}"#), "{}", shown(&cast));
    }

    #[test]
    fn test_a_secret_declared_after_its_exchange_is_still_redacted() {
        let mut r = Recorder::new(scenario(), steps());
        r.exchange(11, "env", &format!("T={CANARY}")).unwrap();
        r.secret(CANARY).unwrap();
        assert_absent(&r.finish(Outcome::Passed).unwrap().unwrap(), CANARY);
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
        assert_eq!(r.finish(Outcome::Passed).unwrap().unwrap(), passed());
    }

    #[test]
    fn test_the_redaction_reveals_nothing_of_the_secret_length() {
        let run = |secret: &str| {
            let mut steps = steps();
            steps[0].text = format!("the token {secret}");
            let mut r = Recorder::new(scenario(), steps);
            r.secret(secret).unwrap();
            r.exchange(11, &format!("login {secret}"), &format!("{secret}\n")).unwrap();
            r.finish(Outcome::Passed).unwrap().unwrap()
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
                Ok(Some(cast)) => {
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
        let cast = r.finish(Outcome::Failed).unwrap().expect("a cast");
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
        let m = markers(&r.finish(Outcome::Passed).unwrap().unwrap());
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
            let m = markers(&r.finish(Outcome::Passed).unwrap().unwrap());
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
            let cast = r.finish(Outcome::Passed).unwrap().unwrap();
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
        let cast = r.finish(Outcome::Passed).unwrap().unwrap();
        assert_eq!(shown(&cast), "$ ctxloom version\r\n1.2.3\r\n$ ");
    }

    #[test]
    fn test_a_command_with_no_output_shows_the_next_prompt_directly() {
        let mut r = Recorder::new(scenario(), steps());
        r.exchange(11, "true", "").unwrap();
        let cast = r.finish(Outcome::Passed).unwrap().unwrap();
        assert_eq!(shown(&cast), "$ true\r\n$ ");
    }

    #[test]
    fn test_two_commands_in_one_step_are_shown_in_the_order_reported() {
        let mut r = Recorder::new(scenario(), steps());
        r.exchange(11, "first", "1\n").unwrap();
        r.exchange(11, "second", "2\n").unwrap();
        let text = shown(&r.finish(Outcome::Passed).unwrap().unwrap());
        assert!(text.find("first").unwrap() < text.find("second").unwrap());
    }

    #[test]
    fn test_exchanges_follow_step_order_not_report_order() {
        let mut r = Recorder::new(scenario(), steps());
        r.exchange(12, "later", "b\n").unwrap();
        r.exchange(11, "earlier", "a\n").unwrap();
        let text = shown(&r.finish(Outcome::Passed).unwrap().unwrap());
        assert!(text.find("earlier").unwrap() < text.find("later").unwrap());
    }

    #[test]
    fn test_the_screen_is_wide_and_tall_enough_for_the_output_within_limits() {
        let cast = passed();
        assert_eq!(cast.width, 100);
        assert!((12..=40).contains(&cast.height));
        let mut r = Recorder::new(scenario(), steps());
        r.exchange(11, "x", &"line\n".repeat(500)).unwrap();
        assert_eq!(r.finish(Outcome::Passed).unwrap().unwrap().height, 40);
    }

    #[test]
    fn test_a_long_output_is_paced_within_the_cap() {
        let mut r = Recorder::new(scenario(), steps());
        r.exchange(11, "x", &"line\n".repeat(1000)).unwrap();
        let cast = r.finish(Outcome::Passed).unwrap().unwrap();
        let lines: Vec<_> = cast.events.iter().filter(|e| e.data == "line\r\n").collect();
        let span = lines.last().unwrap().time - lines.first().unwrap().time;
        assert!(span <= Timing::default().output_cap + 1e-9, "{span}");
        // Typing, the cap, and at most one capped dwell per step.
        let t = Timing::default();
        let bound = 10.0 + 3.0 * t.step_max;
        assert!(cast.duration() < bound, "{}", cast.duration());
    }
}
