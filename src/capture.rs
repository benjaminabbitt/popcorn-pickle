//! The harness-agnostic capture: what a recorded scenario needs, whichever
//! runner fed it. A harness names the scenario and its steps, reports each
//! command's input and output against the step that ran it, and finishes
//! with the scenario's outcome.

use crate::cast::{Cast, Event, Kind, Scenario};
use crate::timing::Timing;

/// Why a recording could not be made.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// An exchange named a step the recorder was not given.
    UnknownStep(usize),
    /// The scenario passed but no command ran: there is nothing to show.
    NothingRecorded,
}

/// How the scenario ended; only a pass yields a cast.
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
}

impl Recorder {
    pub fn new(scenario: Scenario, steps: Vec<Step>) -> Recorder {
        Recorder { scenario, steps, timing: Timing::default(), exchanges: Vec::new() }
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

    /// The cast of a passed scenario; none for a failed one.
    pub fn finish(self, outcome: Outcome) -> Result<Option<Cast>, Error> {
        if outcome == Outcome::Failed {
            return Ok(None);
        }
        if self.exchanges.is_empty() {
            return Err(Error::NothingRecorded);
        }
        let mut clock = Clock { at: 0.0, events: Vec::new() };
        clock.show(Kind::Output, "$ ");
        for step in &self.steps {
            let label = format!("{} {}", step.keyword, step.text);
            clock.show(Kind::Marker, &label);
            let mut words = label.split_whitespace().count();
            for (_, input, output) in self.exchanges.iter().filter(|(k, ..)| *k == step.key) {
                self.perform(&mut clock, input, output);
                words += input.split_whitespace().count() + output.split_whitespace().count();
            }
            // Hold the step on screen, so the next marker comes later and
            // every step has a moment of its own.
            clock.wait(self.timing.dwell(words));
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
        Ok(Some(Cast {
            width: 100,
            height: (rows + 2).clamp(12, 40) as u16,
            title: self.scenario.name.clone(),
            scenario: self.scenario,
            events: clock.events,
        }))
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

    #[test]
    fn test_a_passed_scenario_yields_a_cast_titled_by_the_scenario() {
        let cast = passed();
        assert_eq!(cast.title, "A first init");
        assert_eq!(cast.scenario, scenario());
    }

    #[test]
    fn test_a_failed_scenario_yields_no_cast() {
        assert_eq!(recorded().finish(Outcome::Failed), Ok(None));
    }

    #[test]
    fn test_a_failed_scenario_with_nothing_recorded_still_yields_no_cast_and_no_error() {
        let r = Recorder::new(scenario(), steps());
        assert_eq!(r.finish(Outcome::Failed), Ok(None));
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
