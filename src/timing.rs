//! Synthesised timing: a test run is instant, so how fast the input is
//! "typed" and the output "printed" is made up, deterministically (the same
//! run always renders the same cast).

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
}

impl Default for Timing {
    fn default() -> Timing {
        Timing {
            keystroke: 0.06,
            jitter: 0.5,
            before_enter: 0.35,
            before_output: 0.15,
            line: 0.03,
            output_cap: 2.5,
            after_output: 0.9,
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
}
