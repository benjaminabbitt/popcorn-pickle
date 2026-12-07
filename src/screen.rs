//! Secrets a terminal draws. A cast's output is played through a terminal
//! emulator ([`vt100`]) at the cast's size, a character at a time, and
//! every screen it passes through is read as a viewer would read it: a
//! secret drawn out of order by moving the cursor, over a typo it erases,
//! or across frames is on screen at once though its bytes never are.
//!
//! A screen is read as lines of text: each row, joined to the next where
//! its text reaches the right edge (or wraps), as a wrapped line reads.
//!
//! Every state counts, not only the one a frame ends on: a player renders
//! each event, and anyone can step through a cast's events, or its bytes.
//! A state lasts until something on screen is overwritten, erased or moved,
//! so the lines changed since they were last read are read just before
//! anything is (and at the end of each event, so a leak is named at the
//! event that drew it):
//!
//! - a printed character marks its row changed; if it overwrites another,
//!   that line, if changed, is read first;
//! - a cursor move, colours, a mode in [`QUIET_MODES`], a title, a carriage
//!   return: nothing changes;
//! - a clear or an erase: the changed lines are read first; the blanks it
//!   leaves join nothing (unless a declared secret has a space in it: then
//!   every line counts as changed);
//! - a line feed, or a scroll: the changed lines are read first; once
//!   scrolled, the lines over more than one row are read, the only ones a
//!   scroll can join anew;
//! - anything else (inserting or deleting, the alternate screen, a sequence
//!   not known here): the changed lines are read first, and then every line
//!   counts as changed.
//!
//! Lines read clean are remembered, so an unchanged one is not searched
//! again.

use crate::cast::{Cast, Kind};
use crate::secret::{Leak, Secrets};
use std::collections::HashSet;
use std::num::NonZeroU16;

/// The first output event during which a screen shows a leak, and the leak.
pub(crate) fn find(cast: &Cast, secrets: &Secrets) -> Option<(usize, Leak)> {
    let mut term = Term::new(cast.width, cast.height, secrets);
    for (i, event) in cast.events.iter().enumerate().filter(|(_, e)| e.kind == Kind::Output) {
        for c in event.data.chars() {
            if let Some(leak) = term.feed(c) {
                return Some((i, leak));
            }
        }
        if let Some(leak) = term.flush() {
            return Some((i, leak));
        }
    }
    None
}

/// What a character does to what is on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Effect {
    Nothing,
    /// Prints at the cursor, away from the right edge.
    Print,
    /// Prints at the right edge, so may wrap and scroll.
    Edge,
    /// Moves the cursor down, scrolling at the bottom.
    LineFeed,
    /// Scrolls, or may.
    Scroll,
    /// Blanks cells.
    Erase,
    /// Anything else.
    Other,
}

/// Where the parser is, as the emulator's (vte's) state machine has it,
/// as far as this check needs to know.
#[derive(Clone, Copy)]
enum State {
    Ground,
    /// After ESC.
    Esc,
    /// After ESC and an intermediate byte (the first one kept).
    EscIntermediate(char),
    /// A control sequence: its parameter and intermediate bytes are kept.
    Csi,
    /// An OSC string, which BEL ends (or ESC, starting a sequence).
    Osc,
    /// A DCS, SOS, PM or APC string, which ESC ends (a DCS also a byte
    /// 0x9C).
    Text,
}

struct Term<'a> {
    parser: vt100::Parser,
    rows: u16,
    cols: u16,
    secrets: &'a Secrets,
    /// A declared secret has a space, which an empty cell reads as.
    spaces: bool,
    state: State,
    /// The bytes of the control sequence being read.
    sequence: String,
    /// Lines already read and found clean.
    clean: HashSet<String>,
    /// Rows changed since they were last read.
    changed: Vec<bool>,
}

/// Private modes whose setting changes nothing on screen: cursor keys (1),
/// autowrap (7), blink (12), cursor shown (25), mouse reporting (1000 to
/// 1015), bracketed paste (2004), synchronised output (2026). Others, the
/// alternate screen above all, get the screen read.
const QUIET_MODES: &[&str] = &["1", "7", "12", "25", "1000", "1002", "1003", "1004", "1005", "1006", "1015", "2004", "2026"];

impl<'a> Term<'a> {
    fn new(cols: u16, rows: u16, secrets: &'a Secrets) -> Term<'a> {
        // A cast is at least a cell; should one not be, read it as one.
        let cols = NonZeroU16::new(cols).unwrap_or(NonZeroU16::MIN);
        let rows = NonZeroU16::new(rows).unwrap_or(NonZeroU16::MIN);
        Term {
            parser: vt100::Parser::new(rows, cols, 0),
            rows: rows.get(),
            cols: cols.get(),
            secrets,
            spaces: secrets.has_space(),
            state: State::Ground,
            sequence: String::new(),
            clean: HashSet::new(),
            changed: vec![false; usize::from(rows.get())],
        }
    }

    /// Play `c`, reading first what it could overwrite, erase or move,
    /// then what it could have joined: a leak there, if any.
    fn feed(&mut self, c: char) -> Option<Leak> {
        let before = self.parser.screen().cursor_position();
        let mut buf = [0u8; 4];
        let bytes = c.encode_utf8(&mut buf);
        let effect = self.step(c);
        let effect = match effect {
            _ if effect != Effect::Print => effect,
            _ if before.1 + 2 >= self.cols => Effect::Edge,
            _ => effect,
        };
        let mut unchanged = false;
        match effect {
            Effect::Nothing => {}
            Effect::Print => {
                let cell = self.parser.screen().cell(before.0, before.1);
                let shown = cell.map_or("", vt100::Cell::contents);
                unchanged = shown == bytes;
                // Wide characters can clear the cells beside them.
                let plain = c.is_ascii() && !cell.is_some_and(|c| c.is_wide() || c.is_wide_continuation());
                let overwrites = !unchanged && (!plain || !shown.is_empty() || self.spaces);
                if overwrites && self.line_changed(before.0) {
                    let (first, last) = self.line_around(before.0);
                    if let Some(leak) = self.read_line(first, last) {
                        return Some(leak);
                    }
                }
            }
            _ => {
                if let Some(leak) = self.flush() {
                    return Some(leak);
                }
            }
        }
        self.parser.process(bytes.as_bytes());
        let after = self.parser.screen().cursor_position();
        match effect {
            Effect::Nothing => None,
            Effect::Print => {
                if !unchanged {
                    self.changed[usize::from(before.0)] = true;
                }
                None
            }
            Effect::Edge => {
                self.changed[usize::from(after.0.min(self.rows - 1))] = true;
                self.changed[usize::from(before.0)] = true;
                self.read_joined()
            }
            Effect::LineFeed if after.0 == before.0 + 1 => None,
            Effect::LineFeed | Effect::Scroll => self.read_joined(),
            Effect::Erase if !self.spaces => None,
            Effect::Erase | Effect::Other => {
                self.changed.fill(true);
                None
            }
        }
    }

    /// Follow the parser's state past `c` and say what `c` will do to the
    /// screen. When unsure, [`Effect::Other`].
    fn step(&mut self, c: char) -> Effect {
        // From anywhere but the ground state, as in vte: CAN and SUB
        // cancel a sequence, ESC starts a new one.
        if !matches!(self.state, State::Ground) {
            match c {
                '\u{18}' | '\u{1a}' => {
                    self.state = State::Ground;
                    return Effect::Other;
                }
                '\u{1b}' => {
                    self.state = State::Esc;
                    return Effect::Nothing;
                }
                _ => {}
            }
        }
        match self.state {
            State::Ground => match c {
                '\u{1b}' => {
                    self.state = State::Esc;
                    Effect::Nothing
                }
                // Carriage return, backspace, tab, bell: the cursor moves.
                '\r' | '\u{8}' | '\t' | '\u{7}' => Effect::Nothing,
                '\n' | '\u{b}' | '\u{c}' => Effect::LineFeed,
                c if c.is_control() => Effect::Other,
                _ => Effect::Print,
            },
            State::Esc => match c {
                '[' => {
                    self.sequence.clear();
                    self.state = State::Csi;
                    Effect::Nothing
                }
                ']' => {
                    self.state = State::Osc;
                    Effect::Nothing
                }
                'P' | 'X' | '^' | '_' => {
                    self.state = State::Text;
                    Effect::Nothing
                }
                ' '..='/' => {
                    self.state = State::EscIntermediate(c);
                    Effect::Nothing
                }
                // Save and restore the cursor, keypad modes, the end of a
                // string.
                '7' | '8' | '=' | '>' | '\\' => {
                    self.state = State::Ground;
                    Effect::Nothing
                }
                // Index, next line, reverse index: a line feed, up or down.
                'D' | 'E' | 'M' => {
                    self.state = State::Ground;
                    Effect::Scroll
                }
                '0'..='~' => {
                    self.state = State::Ground;
                    Effect::Other
                }
                // A control character acts here; anything else is ignored.
                _ => Effect::Other,
            },
            State::EscIntermediate(first) => match c {
                ' '..='/' => Effect::Nothing,
                '0'..='~' => {
                    self.state = State::Ground;
                    // Designating a character set changes what is drawn
                    // next, not what is drawn.
                    if matches!(first, '(' | ')' | '*' | '+') {
                        Effect::Nothing
                    } else {
                        Effect::Other
                    }
                }
                _ => Effect::Other,
            },
            State::Csi => match c {
                ' '..='?' => {
                    self.sequence.push(c);
                    Effect::Nothing
                }
                '@'..='~' => {
                    self.state = State::Ground;
                    match csi(&self.sequence, c) {
                        Csi::Quiet => Effect::Nothing,
                        Csi::Erase => Effect::Erase,
                        Csi::Scroll => Effect::Scroll,
                        Csi::Other => Effect::Other,
                    }
                }
                // A control character acts inside a sequence.
                _ => Effect::Other,
            },
            State::Osc => {
                if c == '\u{7}' {
                    self.state = State::Ground;
                }
                Effect::Nothing
            }
            State::Text => {
                // vte ends a DCS at a byte 0x9C, which a character's UTF-8
                // can hold.
                let mut buf = [0u8; 4];
                if c.encode_utf8(&mut buf).bytes().any(|b| b == 0x9c) {
                    self.state = State::Ground;
                }
                Effect::Nothing
            }
        }
    }

    /// Whether `row`'s text runs on into the next row: it wrapped, or it
    /// reaches the right edge.
    fn runs_on(&self, row: u16) -> bool {
        let screen = self.parser.screen();
        screen.row_wrapped(row) || screen.cell(row, self.cols - 1).is_some_and(vt100::Cell::has_contents)
    }

    /// The first and last rows of the line `row` is part of.
    fn line_around(&self, row: u16) -> (u16, u16) {
        let mut first = row;
        while first > 0 && self.runs_on(first - 1) {
            first -= 1;
        }
        let mut last = row;
        while last + 1 < self.rows && self.runs_on(last) {
            last += 1;
        }
        (first, last)
    }

    /// The text of cells `from` to `to` (exclusive) of the line starting at
    /// row `first`, counted along the line: an empty cell is a space, a
    /// wide character's second cell nothing.
    fn text(&self, first: u16, from: usize, to: usize) -> String {
        let screen = self.parser.screen();
        let cols = usize::from(self.cols);
        let mut text = String::new();
        for at in from..to {
            // `at` is within the line's rows, so these fit.
            let (row, col) = (first + (at / cols) as u16, (at % cols) as u16);
            match screen.cell(row, col) {
                Some(cell) if cell.is_wide_continuation() => {}
                Some(cell) if cell.has_contents() => text.push_str(cell.contents()),
                _ => text.push(' '),
            }
        }
        text
    }

    /// Whether a row of the line `row` is part of has changed since read.
    fn line_changed(&self, row: u16) -> bool {
        let (first, last) = self.line_around(row);
        self.changed[usize::from(first)..=usize::from(last)].contains(&true)
    }

    /// Read rows `first` to `last` as one line, and mark them read.
    fn read_line(&mut self, first: u16, last: u16) -> Option<Leak> {
        self.changed[usize::from(first)..=usize::from(last)].fill(false);
        let text = self.text(first, 0, usize::from(last - first + 1) * usize::from(self.cols));
        if self.clean.contains(&text) {
            return None;
        }
        if let Some((_, leak)) = self.secrets.find(&text) {
            return Some(leak);
        }
        self.clean.insert(text);
        None
    }

    /// Read every line with a row changed since read.
    fn flush(&mut self) -> Option<Leak> {
        let mut row = 0;
        while row < self.rows {
            if !self.changed[usize::from(row)] {
                row += 1;
                continue;
            }
            let (first, last) = self.line_around(row);
            if let Some(leak) = self.read_line(first, last) {
                return Some(leak);
            }
            row = last + 1;
        }
        None
    }

    /// Read every line over more than one row.
    fn read_joined(&mut self) -> Option<Leak> {
        let mut first = 0;
        while first < self.rows {
            let (_, last) = self.line_around(first);
            if last > first {
                if let Some(leak) = self.read_line(first, last) {
                    return Some(leak);
                }
            }
            first = last + 1;
        }
        None
    }
}

/// What a control sequence does to what is on screen.
#[derive(Debug, PartialEq, Eq)]
enum Csi {
    /// Nothing: it moves the cursor, sets colours, scroll margins or the
    /// cursor's shape, saves or restores the cursor, asks for a report, or
    /// sets a mode in [`QUIET_MODES`].
    Quiet,
    /// Blanks cells: erases in the display or the line, or characters.
    Erase,
    /// Scrolls up or down.
    Scroll,
    /// Anything else.
    Other,
}

/// What the control sequence with parameter bytes `sequence` and final `c`
/// does to the screen.
fn csi(sequence: &str, c: char) -> Csi {
    let plain = sequence.chars().all(|c| c.is_ascii_digit() || c == ';' || c == ':');
    let selective = sequence.strip_prefix('?').is_some_and(|p| p.chars().all(|c| c.is_ascii_digit() || c == ';'));
    match c {
        // SGR; cursor up, down, forward, back, next and previous line,
        // column, position; row; column and row relative; margins; save and
        // restore; status and device reports.
        'm' | 'A'..='H' | 'f' | 'd' | '`' | 'a' | 'e' | 'r' | 's' | 'u' | 'n' | 'c' if plain => Csi::Quiet,
        // DECSCUSR: the cursor's shape.
        'q' if sequence.strip_suffix(' ').is_some_and(|p| p.chars().all(|c| c.is_ascii_digit())) => Csi::Quiet,
        'h' | 'l' if sequence.strip_prefix('?').is_some_and(|m| m.split(';').all(|m| QUIET_MODES.contains(&m))) => {
            Csi::Quiet
        }
        'J' | 'K' if plain || selective => Csi::Erase,
        'X' if plain => Csi::Erase,
        'S' | 'T' if plain => Csi::Scroll,
        _ => Csi::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_control_sequences_are_told_apart_by_what_they_do_to_the_screen() {
        for (sequence, c) in [("1;31", 'm'), ("38:2:1:2:3", 'm'), ("12;40", 'H'), ("?25;2004", 'l'), ("2 ", 'q'), ("3;20", 'r')] {
            assert_eq!(csi(sequence, c), Csi::Quiet, "{sequence}{c}");
        }
        for (sequence, c) in [("2", 'J'), ("", 'K'), ("?1", 'K'), ("8", 'X')] {
            assert_eq!(csi(sequence, c), Csi::Erase, "{sequence}{c}");
        }
        assert_eq!(csi("3", 'S'), Csi::Scroll);
        for (sequence, c) in [("3", 'P'), ("2", '@'), ("1", 'L'), ("?1049", 'h'), ("4", 'h'), ("?25;1049", 'l'), ("8;24;80", 't'), ("?1;2", 'm')] {
            assert_eq!(csi(sequence, c), Csi::Other, "{sequence}{c}");
        }
    }

    #[test]
    fn test_a_line_that_reaches_the_right_edge_runs_on_into_the_next_row() {
        let secrets = Secrets::default();
        let mut term = Term::new(10, 3, &secrets);
        for c in "0123456789\x1b[2;1Habc\x1b[3;1Hdef".chars() {
            term.feed(c);
        }
        assert_eq!(term.line_around(1), (0, 1));
        assert_eq!(term.line_around(2), (2, 2));
    }
}
