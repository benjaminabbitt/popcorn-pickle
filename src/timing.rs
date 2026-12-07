//! Synthesised timing: a test run is instant, so how fast the input is
//! "typed" and the output "printed" is made up, deterministically (the same
//! run always renders the same cast). A terminal session keeps its real
//! timing instead; only its echoed input is typed out with
//! [`Timing::keystrokes`] (see [`crate::capture::Recorder::session_input`]).

/// How a recorded exchange is paced. Seconds throughout.
#[derive(Clone, Debug, PartialEq)]
pub struct Timing {
    /// Mean delay between typed characters.
    pub keystroke: f64,
    /// Keystroke delays vary by up to this fraction either way.
    pub jitter: f64,
    /// From the last typed character to Enter.
    pub before_enter: f64,
    /// From Enter to the first output.
    pub before_output: f64,
    /// Between output lines.
    pub line: f64,
    /// A command's output is paced to take no longer than this.
    pub output_cap: f64,
    /// From the last output to the next prompt.
    pub after_output: f64,
    /// Every step holds the screen for at least this long after its marker
    /// and its commands, so each step has a moment of its own on the seek
    /// bar.
    pub step_base: f64,
    /// Added to a step's dwell for each word there is to read: its label
    /// (keyword and text) and its commands' input and output.
    pub step_per_word: f64,
    /// No step dwells longer than this, however much it shows.
    pub step_max: f64,
}

impl Default for Timing {
    fn default() -> Timing {
        Timing {
            keystroke: 0.06,
            jitter: 0.5,
            before_enter: 0.35,
            before_output: 0.15,
            line: 0.03,
            output_cap: 4.0,
            after_output: 0.9,
            // A viewer reads a step's label and skims its output: a short
            // label ("Then the command succeeds", 4 words) holds for about a
            // second (0.6 + 4 * 0.12 = 1.08 s), a step with a screenful of
            // output for several, and the cap (reached at about 78 words)
            // keeps a very long output from stalling the cast. Whole
            // milliseconds, so the dwell adds no rounding of its own.
            step_base: 0.6,
            step_per_word: 0.12,
            step_max: 10.0,
        }
    }
}

impl Timing {
    /// The delay before each character of `text`, in order: the mean
    /// keystroke varied by a fixed function of the character and its place.
    pub fn keystrokes(&self, text: &str) -> Vec<f64> {
        text.chars()
            .enumerate()
            .map(|(at, c)| {
                // A fixed mix of the place and the character, in [0, 1).
                let mixed = (at as u32).wrapping_mul(2_654_435_761) ^ (c as u32).wrapping_mul(40_503);
                let unit = f64::from(mixed % 1000) / 1000.0;
                self.keystroke * (1.0 + self.jitter * (2.0 * unit - 1.0))
            })
            .collect()
    }

    /// The delay before each of `lines` output lines: [`Timing::line`], less
    /// when that would run past [`Timing::output_cap`].
    pub fn output_lines(&self, lines: usize) -> f64 {
        self.line.min(self.output_cap / lines.max(1) as f64)
    }

    /// How long a step holds the screen once it has played, for `words`
    /// words to read: [`Timing::step_base`] plus [`Timing::step_per_word`]
    /// each, at most [`Timing::step_max`].
    pub fn dwell(&self, words: usize) -> f64 {
        (self.step_base + self.step_per_word * words as f64).min(self.step_max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_keystrokes_are_one_delay_per_character() {
        assert_eq!(Timing::default().keystrokes("ctxloom").len(), 7);
    }

    #[test]
    fn test_keystrokes_stay_within_the_jitter_of_the_mean() {
        let t = Timing::default();
        for d in t.keystrokes("ctxloom init --bare --format text") {
            assert!(d >= t.keystroke * (1.0 - t.jitter) - 1e-9, "{d}");
            assert!(d <= t.keystroke * (1.0 + t.jitter) + 1e-9, "{d}");
        }
    }

    #[test]
    fn test_keystrokes_are_deterministic() {
        let t = Timing::default();
        assert_eq!(t.keystrokes("init"), t.keystrokes("init"));
    }

    #[test]
    fn test_keystrokes_are_not_all_equal() {
        let delays = Timing::default().keystrokes("ctxloom init --bare");
        assert!(delays.windows(2).any(|w| w[0] != w[1]));
    }

    #[test]
    fn test_output_line_delay_is_the_line_delay_for_short_output() {
        let t = Timing::default();
        assert_eq!(t.output_lines(10), t.line);
    }

    #[test]
    fn test_output_line_delay_shrinks_so_long_output_fits_the_cap() {
        let t = Timing::default();
        let lines = 1000;
        assert!(t.output_lines(lines) * lines as f64 <= t.output_cap + 1e-9);
    }

    #[test]
    fn test_dwell_with_no_words_is_the_base() {
        let t = Timing::default();
        assert_eq!(t.dwell(0), t.step_base);
    }

    #[test]
    fn test_dwell_grows_by_the_per_word_delay() {
        let t = Timing::default();
        assert!((t.dwell(5) - (t.step_base + 5.0 * t.step_per_word)).abs() < 1e-9);
        assert!(t.dwell(6) > t.dwell(5));
    }

    #[test]
    fn test_dwell_is_capped() {
        let t = Timing::default();
        assert_eq!(t.dwell(10_000), t.step_max);
    }

    #[test]
    fn test_default_dwell_is_whole_milliseconds_per_word() {
        let t = Timing::default();
        for words in 0..60 {
            let ms = t.dwell(words) * 1000.0;
            assert!((ms - ms.round()).abs() < 1e-6, "{words}: {ms}");
        }
    }
}
