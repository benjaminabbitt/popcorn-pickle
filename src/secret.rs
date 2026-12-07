//! Keeping secrets out of casts.
//!
//! A harness declares each secret its run could print (an OAuth token in the
//! environment, an API key). Two layers keep one out of a cast:
//!
//! 1. **Redaction**, at the boundary: every declared secret, in each
//!    encoding listed in the README (raw, JSON-escaped, base64), is replaced by the fixed
//!    [`REDACTED`] marker in every input, output, step label and scenario
//!    field before any timing is synthesised. Keystroke splitting, line
//!    pacing and dwell are computed from redacted text, so none of them can
//!    fragment a secret past the redactor or reveal its length.
//! 2. **Verification**, fail-closed: the built cast is scanned as a whole
//!    (its output reassembled across events, with and without terminal
//!    control sequences; every screen that output draws, played through a
//!    terminal emulator at the cast's size; every marker label; the title
//!    and header fields; its path; and the rendered asciicast text). If any
//!    declared secret, a long fragment of one, or a token-shaped string
//!    ([`TOKEN_PATTERNS`]) is found, there is no cast: the caller gets the
//!    [`Place`] and the [`Leak`] kind, never the text that matched.

use crate::cast::{Cast, Kind};
use std::collections::HashSet;
use std::fmt;

/// What a redacted secret becomes. Fixed: it says nothing about the
/// secret's length, prefix or kind.
pub const REDACTED: &str = "«redacted»";

/// The fewest characters a declared secret may have. A shorter value would
/// redact ordinary text (and is no secret worth the name); it is refused.
pub const MIN_SECRET_CHARS: usize = 8;

/// A run of this many characters of a declared secret, found anywhere in a
/// cast, fails it: a printed prefix or suffix ("sk-ant-oat01-AbCdEfGh…") is <!-- gitleaks:allow -->
/// a leak even though the whole value is not there. Windows are taken after
/// a token pattern's public prefix, which every such token shares.
pub const FRAGMENT_CHARS: usize = 12;

/// A token shape: `prefix` followed by at least `min_tail` characters of
/// `[A-Za-z0-9_-]`. Found anywhere in a cast, declared or not, it fails it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TokenPattern {
    /// Named in errors in place of what matched.
    pub name: &'static str,
    pub prefix: &'static str,
    pub min_tail: usize,
}

/// Credential shapes no cast may contain, declared or not.
///
/// - `anthropic`: `sk-ant-` then 8 or more token characters (API keys
///   `sk-ant-api03-…`, Claude Code OAuth tokens `sk-ant-oat01-…`). The <!-- gitleaks:allow -->
///   tail minimum lets prose mention the bare prefix, or a mask such as
///   `sk-ant-oat01-…`, but not a token or a revealing part of one. <!-- gitleaks:allow -->
/// - `github-*`: GitHub tokens (`ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_`,
///   `github_pat_`) with 20 or more token characters after the prefix.
pub const TOKEN_PATTERNS: &[TokenPattern] = &[
    TokenPattern { name: "anthropic", prefix: "sk-ant-", min_tail: 8 },
    TokenPattern { name: "github-pat", prefix: "github_pat_", min_tail: 20 },
    TokenPattern { name: "github-ghp", prefix: "ghp_", min_tail: 20 },
    TokenPattern { name: "github-gho", prefix: "gho_", min_tail: 20 },
    TokenPattern { name: "github-ghu", prefix: "ghu_", min_tail: 20 },
    TokenPattern { name: "github-ghs", prefix: "ghs_", min_tail: 20 },
    TokenPattern { name: "github-ghr", prefix: "ghr_", min_tail: 20 },
];

/// Where in a cast a secret was found. Indexes, never content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Title,
    /// The header's `gherkin.feature`.
    Feature,
    /// The header's `gherkin.scenario`.
    Scenario,
    /// The header's `gherkin.tags[i]`.
    Tag(usize),
    /// The header's `gherkin.description`.
    Description,
    /// The label of the marker at this event index.
    Marker(usize),
    /// The output: reassembled across events, the event index where the
    /// match begins; or on a screen the output draws, the event during
    /// which it was there.
    Output(usize),
    /// The path the cast would be written at.
    Path,
    /// The rendered asciicast text, at this line (0 is the header).
    Rendered(usize),
}

/// What was found. Indexes and pattern names, never content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leak {
    /// The declared secret at this index (declaration order), in one of
    /// its encodings.
    Declared(usize),
    /// [`FRAGMENT_CHARS`] or more characters of the declared secret at
    /// this index.
    Fragment(usize),
    /// A string of the [`TOKEN_PATTERNS`] shape of this name.
    Token(&'static str),
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Place::Title => write!(f, "the title"),
            Place::Feature => write!(f, "the header's feature"),
            Place::Scenario => write!(f, "the header's scenario name"),
            Place::Tag(i) => write!(f, "the header's tag {i}"),
            Place::Description => write!(f, "the header's description"),
            Place::Marker(i) => write!(f, "the marker at event {i}"),
            Place::Output(i) => write!(f, "the output from event {i}"),
            Place::Path => write!(f, "the cast's path"),
            Place::Rendered(i) => write!(f, "line {i} of the rendered cast"),
        }
    }
}

impl fmt::Display for Leak {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Leak::Declared(i) => write!(f, "declared secret #{i}"),
            Leak::Fragment(i) => write!(f, "a fragment of declared secret #{i}"),
            Leak::Token(name) => write!(f, "a token shaped like {name}"),
        }
    }
}

/// Why a value was refused as a secret.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    TooShort,
    Unprintable,
}

/// One declared secret and what is searched for.
struct Secret {
    /// Encodings to redact and to look for: the raw value first.
    forms: Vec<String>,
    /// Windows of `width` characters to look for ([`FRAGMENT_CHARS`], or
    /// the whole body of a shorter secret).
    fragments: HashSet<String>,
    width: usize,
    /// Every character of every form: anything found lies in a run of these.
    alphabet: Alphabet,
    /// The fewest characters anything looked for has.
    shortest: usize,
    /// The value as [`crate::sink`]'s path slug would spell it, if long
    /// enough to look for.
    slug: Option<String>,
}

/// A set of characters, quick to test.
struct Alphabet {
    ascii: [bool; 128],
    other: Vec<char>,
}

impl Alphabet {
    fn of<'a>(texts: impl IntoIterator<Item = &'a str>) -> Alphabet {
        let mut alphabet = Alphabet { ascii: [false; 128], other: Vec::new() };
        for c in texts.into_iter().flat_map(str::chars) {
            match usize::try_from(u32::from(c)) {
                Ok(i) if i < 128 => alphabet.ascii[i] = true,
                _ if !alphabet.other.contains(&c) => alphabet.other.push(c),
                _ => {}
            }
        }
        alphabet
    }

    fn has(&self, c: char) -> bool {
        match usize::try_from(u32::from(c)) {
            Ok(i) if i < 128 => self.ascii[i],
            _ => self.other.contains(&c),
        }
    }

    /// The byte ranges of `text` made only of this alphabet's characters,
    /// `min` or more of them. Anything of `min` or more characters spelled
    /// in this alphabet lies within one.
    fn runs(&self, text: &str, min: usize) -> Vec<(usize, usize)> {
        let mut runs = Vec::new();
        let (mut start, mut count) = (0, 0);
        for (at, c) in text.char_indices() {
            if self.has(c) {
                if count == 0 {
                    start = at;
                }
                count += 1;
            } else {
                if count >= min {
                    runs.push((start, at));
                }
                count = 0;
            }
        }
        if count >= min {
            runs.push((start, text.len()));
        }
        runs
    }
}

/// The characters of every token shape: [`TOKEN_PATTERNS`]' prefixes are
/// spelled in it too.
fn token_alphabet() -> Alphabet {
    Alphabet::of(["ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"])
}

/// The declared secrets. Its `Debug` shows how many, never a value.
#[derive(Default)]
pub(crate) struct Secrets {
    declared: Vec<Secret>,
}

impl fmt::Debug for Secrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Secrets({} declared)", self.declared.len())
    }
}

impl Secrets {
    /// Declare `value`. Redacted in these encodings: the raw value; its
    /// JSON-escaped form and that escaped again (a secret inside JSON
    /// output, and that JSON inside a JSON string); and its base64 forms,
    /// standard and URL-safe, at each of the three byte alignments (the
    /// characters that depend on the secret's bytes alone), as an
    /// `Authorization: Basic` header or a debug dump would print it.
    pub(crate) fn add(&mut self, value: &str) -> Result<(), Refused> {
        if value.chars().count() < MIN_SECRET_CHARS {
            return Err(Refused::TooShort);
        }
        // Lines are split and `\n` becomes `\r\n` on the way into a cast,
        // and a terminal acts on control characters: a value carrying one
        // could reach the cast in a form not looked for.
        if value.chars().any(char::is_control) {
            return Err(Refused::Unprintable);
        }
        let once = json_escape(value);
        let twice = json_escape(&once);
        let mut forms = vec![value.to_string(), once, twice];
        for alphabet in [STD, URL] {
            for align in 0..3 {
                let mut bytes = vec![0u8; align];
                bytes.extend_from_slice(value.as_bytes());
                let encoded = base64(&bytes, alphabet);
                // Characters whose six bits all come from the value.
                let start = (8 * align).div_ceil(6);
                let end = (8 * (align + value.len())) / 6;
                forms.push(encoded[start..end].to_string());
            }
        }
        let mut unique = Vec::new();
        for form in forms {
            if !form.is_empty() && !unique.contains(&form) {
                unique.push(form);
            }
        }
        // Fragments of what is secret: after a token pattern's prefix,
        // which every token of that kind shares.
        let body = TOKEN_PATTERNS
            .iter()
            .find_map(|p| value.strip_prefix(p.prefix))
            .unwrap_or(value);
        let chars: Vec<char> = body.chars().collect();
        let width = FRAGMENT_CHARS.min(chars.len());
        let fragments = if chars.len() < MIN_SECRET_CHARS {
            HashSet::new()
        } else {
            chars.windows(width).map(|w| w.iter().collect()).collect()
        };
        let slug = crate::sink::slug(value);
        let slug = (slug.chars().count() >= MIN_SECRET_CHARS).then_some(slug);
        let alphabet = Alphabet::of(unique.iter().map(String::as_str));
        let shortest = unique.iter().map(|f| f.chars().count()).chain([width]).min().unwrap_or(width);
        self.declared.push(Secret { forms: unique, fragments, width, alphabet, shortest, slug });
        Ok(())
    }

    /// `text` with every declared secret's every form replaced by
    /// [`REDACTED`], longest form first, so a secret that contains another
    /// is replaced whole.
    pub(crate) fn redact(&self, text: &str) -> String {
        let mut forms: Vec<&str> =
            self.declared.iter().flat_map(|s| s.forms.iter().map(String::as_str)).collect();
        forms.sort_by_key(|f| std::cmp::Reverse(f.len()));
        let mut text = text.to_string();
        for form in forms {
            if text.contains(form) {
                text = text.replace(form, REDACTED);
            }
        }
        text
    }

    /// `chunks` redacted as the one text they make, then cut back where
    /// they were: what [`Secrets::redact`] makes of their concatenation,
    /// with each [`REDACTED`] in the chunk where its secret began. A secret
    /// split across chunk boundaries (a pty read ending mid-token) is
    /// replaced whole; the chunks it ran on into lose its rest, and may be
    /// left empty. Same forms, same order, as [`Secrets::redact`].
    pub(crate) fn redact_stream(&self, chunks: &[String]) -> Vec<String> {
        let mut forms: Vec<&str> =
            self.declared.iter().flat_map(|s| s.forms.iter().map(String::as_str)).collect();
        forms.sort_by_key(|f| std::cmp::Reverse(f.len()));
        // The joined text and, for each byte, the chunk it belongs to. The
        // owners never decrease, so the chunks can be cut back in order.
        let mut text = chunks.concat();
        let mut owner: Vec<usize> =
            chunks.iter().enumerate().flat_map(|(i, c)| std::iter::repeat_n(i, c.len())).collect();
        for form in forms {
            if !text.contains(form) {
                continue;
            }
            let (mut next, mut next_owner) = (String::new(), Vec::new());
            let mut from = 0;
            for (at, _) in text.match_indices(form) {
                next.push_str(&text[from..at]);
                next_owner.extend_from_slice(&owner[from..at]);
                next.push_str(REDACTED);
                next_owner.extend(std::iter::repeat_n(owner[at], REDACTED.len()));
                from = at + form.len();
            }
            next.push_str(&text[from..]);
            next_owner.extend_from_slice(&owner[from..]);
            (text, owner) = (next, next_owner);
        }
        let mut out = vec![String::new(); chunks.len()];
        for (at, c) in text.char_indices() {
            out[owner[at]].push(c);
        }
        out
    }

    /// The first leak in `text`, and the byte where it begins: each
    /// declared secret in turn (any of its forms, then the earliest
    /// fragment), then a token shape. Only runs of a secret's own
    /// characters, long enough to hold one, are searched for it.
    pub(crate) fn find(&self, text: &str) -> Option<(usize, Leak)> {
        for (i, secret) in self.declared.iter().enumerate() {
            let runs = secret.alphabet.runs(text, secret.shortest);
            for form in &secret.forms {
                for &(start, end) in &runs {
                    if let Some(at) = text[start..end].find(form.as_str()) {
                        return Some((start + at, Leak::Declared(i)));
                    }
                }
            }
            if secret.fragments.is_empty() {
                continue;
            }
            for &(start, end) in &runs {
                // Every character boundary, the end included: a window of
                // `n` characters from boundary `k` ends at boundary `k + n`.
                let run = &text[start..end];
                let bounds: Vec<usize> = run.char_indices().map(|(at, _)| at).chain([run.len()]).collect();
                for w in bounds.windows(secret.width + 1) {
                    if secret.fragments.contains(&run[w[0]..w[secret.width]]) {
                        return Some((start + w[0], Leak::Fragment(i)));
                    }
                }
            }
        }
        find_token(text)
    }

    /// Whether a declared form has a space in it: then text erased to
    /// blanks can make one.
    pub(crate) fn has_space(&self) -> bool {
        self.declared.iter().any(|s| s.forms.iter().any(|f| f.contains(' ')))
    }
}

/// The first token-shaped string in `text`.
fn find_token(text: &str) -> Option<(usize, Leak)> {
    let shortest = TOKEN_PATTERNS.iter().map(|p| p.prefix.len() + p.min_tail).min().unwrap_or(0);
    let runs = token_alphabet().runs(text, shortest);
    for pattern in TOKEN_PATTERNS {
        for &(start, end) in &runs {
            let run = &text[start..end];
            for (at, _) in run.match_indices(pattern.prefix) {
                // The run ends where token characters do.
                if run[at + pattern.prefix.len()..].len() >= pattern.min_tail {
                    return Some((start + at, Leak::Token(pattern.name)));
                }
            }
        }
    }
    None
}

/// `text` as it would sit inside a JSON string, without the quotes.
fn json_escape(text: &str) -> String {
    let quoted = serde_json::to_string(text).expect("a string serialises");
    quoted[1..quoted.len() - 1].to_string()
}

/// Text and, for each of its bytes, the index of the event it came from.
#[derive(Default)]
struct Joined {
    text: String,
    owner: Vec<usize>,
}

impl Joined {
    fn push(&mut self, event: usize, c: char) {
        self.text.push(c);
        self.owner.extend(std::iter::repeat_n(event, c.len_utf8()));
    }
}

/// The output events' data, in order: as recorded, and as a terminal
/// shows it, with escape sequences and control characters (line breaks
/// too) dropped, so text a terminal draws as one run is searched as one.
fn reassemble(cast: &Cast) -> (Joined, Joined) {
    let mut raw = Joined::default();
    let mut seen = Joined::default();
    let chars = cast
        .events
        .iter()
        .enumerate()
        .filter(|(_, e)| e.kind == Kind::Output)
        .flat_map(|(i, e)| e.data.chars().map(move |c| (i, c)));
    let mut state = Escape::None;
    for (i, c) in chars {
        raw.push(i, c);
        state = match (state, c) {
            (Escape::None, '\u{1b}') => Escape::Start,
            (Escape::None, c) => {
                if !c.is_control() {
                    seen.push(i, c);
                }
                Escape::None
            }
            (Escape::Start, '[') => Escape::Csi,
            (Escape::Start, ']' | 'P' | 'X' | '^' | '_') => Escape::Text,
            (Escape::Start, _) => Escape::None,
            (Escape::Csi, '@'..='~') => Escape::None,
            (Escape::Csi, _) => Escape::Csi,
            (Escape::Text, '\u{7}') => Escape::None,
            (Escape::Text, '\u{1b}') => Escape::TextEsc,
            (Escape::Text, _) => Escape::Text,
            (Escape::TextEsc, '\\') => Escape::None,
            (Escape::TextEsc, _) => Escape::Text,
        };
    }
    (raw, seen)
}

/// Where a terminal is within an escape sequence.
#[derive(Clone, Copy)]
enum Escape {
    None,
    /// After ESC.
    Start,
    /// A control sequence, to its final byte.
    Csi,
    /// A string (OSC, DCS, ...), to BEL or ESC \\.
    Text,
    /// ESC inside a string.
    TextEsc,
}

const STD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// `bytes` in base64 over `alphabet`, unpadded.
fn base64(bytes: &[u8], alphabet: &[u8; 64]) -> String {
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..=chunk.len() {
            out.push(char::from(alphabet[((n >> (18 - 6 * i)) & 63) as usize]));
        }
    }
    out
}

/// The first leak in the output's bytes, reassembled across events (as
/// recorded, and with escape sequences and control characters dropped),
/// and the event where it begins.
fn in_output_bytes(cast: &Cast, secrets: &Secrets) -> Option<(usize, Leak)> {
    let (raw, seen) = reassemble(cast);
    [raw, seen].into_iter().find_map(|joined| secrets.find(&joined.text).map(|(at, leak)| (joined.owner[at], leak)))
}

/// Fail-closed: `Ok` only if no declared secret, fragment of one, or
/// token-shaped string is anywhere in `cast`, nor on any screen its output
/// draws.
pub(crate) fn verify(cast: &Cast, secrets: &Secrets) -> Result<(), (Place, Leak)> {
    let mut fields = vec![
        (Place::Title, cast.title.as_str()),
        (Place::Feature, cast.scenario.feature.as_str()),
        (Place::Scenario, cast.scenario.name.as_str()),
        (Place::Description, cast.scenario.description.as_str()),
    ];
    fields.extend(cast.scenario.tags.iter().enumerate().map(|(i, t)| (Place::Tag(i), t.as_str())));
    fields.extend(
        cast.events
            .iter()
            .enumerate()
            .filter(|(_, e)| e.kind == Kind::Marker)
            .map(|(i, e)| (Place::Marker(i), e.data.as_str())),
    );
    for (place, text) in fields {
        if let Some((_, leak)) = secrets.find(text) {
            return Err((place, leak));
        }
    }
    if let Some((event, leak)) = in_output_bytes(cast, secrets) {
        return Err((Place::Output(event), leak));
    }
    // What a terminal draws from those bytes, screen by screen: text the
    // bytes never hold in one run (drawn out of order, over a typo, across
    // frames) can still be on screen at once.
    if let Some((event, leak)) = crate::screen::find(cast, secrets) {
        return Err((Place::Output(event), leak));
    }
    // The file name is the scenario name slugged: lower-cased, with
    // punctuation collapsed, which can spell a secret the name did not.
    let path = cast.scenario.cast_path().to_string_lossy().to_lowercase();
    if let Some((_, leak)) = secrets.find(&path) {
        return Err((Place::Path, leak));
    }
    for (i, secret) in secrets.declared.iter().enumerate() {
        if secret.slug.as_deref().is_some_and(|slug| path.contains(slug)) {
            return Err((Place::Path, Leak::Declared(i)));
        }
    }
    let rendered = cast.render();
    if let Some((at, leak)) = secrets.find(&rendered) {
        return Err((Place::Rendered(rendered[..at].matches('\n').count()), leak));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cast::{Event, Scenario};

    const CANARY: &str = "canary-secret-0123456789";
    const TOKEN: &str = "sk-ant-oat01-FAKEfakeFAKEfake0123456789-not-real"; // gitleaks:allow

    fn secrets(values: &[&str]) -> Secrets {
        let mut s = Secrets::default();
        for v in values {
            s.add(v).unwrap();
        }
        s
    }

    fn cast(outputs: &[&str]) -> Cast {
        let mut events = vec![Event { time: 0.0, kind: Kind::Marker, data: "Given a step".into() }];
        for (i, o) in outputs.iter().enumerate() {
            events.push(Event { time: 0.1 * (i + 1) as f64, kind: Kind::Output, data: o.to_string() });
        }
        Cast {
            width: 100,
            height: 12,
            title: "A scenario".into(),
            scenario: Scenario {
                feature: "cli/a.feature".into(),
                name: "A scenario".into(),
                tags: vec!["cast".into()],
                description: "Shows a run.".into(),
            },
            events,
            outcome: crate::capture::Outcome::Passed,
            failed_step: None,
        }
    }

    /// A small deterministic generator: no dependency for a property test.
    struct Lcg(u64);
    impl Lcg {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            ((self.0 >> 33) as usize) % n.max(1)
        }
    }

    #[test]
    fn test_base64_matches_known_encodings() {
        assert_eq!(base64(b"hello", STD), "aGVsbG8");
        assert_eq!(base64(b"user:pass", STD), "dXNlcjpwYXNz");
        assert_eq!(base64(&[0xfb, 0xff], STD), "+/8");
        assert_eq!(base64(&[0xfb, 0xff], URL), "-_8");
    }

    // --- declaring ---

    #[test]
    fn test_a_value_shorter_than_the_minimum_is_refused() {
        let mut s = Secrets::default();
        assert_eq!(s.add(""), Err(Refused::TooShort));
        assert_eq!(s.add("1234567"), Err(Refused::TooShort));
        assert_eq!(s.add("12345678"), Ok(()));
    }

    #[test]
    fn test_the_minimum_counts_characters_not_bytes() {
        assert_eq!(Secrets::default().add("ééééééé"), Err(Refused::TooShort));
    }

    #[test]
    fn test_a_value_with_a_control_character_is_refused() {
        let mut s = Secrets::default();
        assert_eq!(s.add("canary-secret\n0123"), Err(Refused::Unprintable));
        assert_eq!(s.add("canary-secret\u{1b}0123"), Err(Refused::Unprintable));
    }

    #[test]
    fn test_secrets_debug_shows_a_count_never_a_value() {
        let shown = format!("{:?}", secrets(&[CANARY]));
        assert!(!shown.contains("canary"), "{shown}");
        assert!(shown.contains('1'), "{shown}");
    }

    // --- redacting ---

    #[test]
    fn test_redact_replaces_the_raw_value_with_the_marker() {
        let s = secrets(&[CANARY]);
        assert_eq!(s.redact(&format!("token={CANARY}; again {CANARY}")), "token=«redacted»; again «redacted»");
    }

    #[test]
    fn test_redact_leaves_text_without_a_secret_unchanged() {
        assert_eq!(secrets(&[CANARY]).redact("nothing to see"), "nothing to see");
    }

    #[test]
    fn test_the_marker_is_the_same_whatever_the_secret_length() {
        let short = secrets(&["abcdefgh"]).redact("x abcdefgh y");
        let long = secrets(&[TOKEN]).redact(&format!("x {TOKEN} y"));
        assert_eq!(short, long);
        assert_eq!(short, format!("x {REDACTED} y"));
        assert!(!REDACTED.chars().any(|c| c.is_ascii_digit()));
    }

    #[test]
    fn test_redact_covers_the_json_escaped_form() {
        let secret = r#"canary"quote\back-0123"#;
        let s = secrets(&[secret]);
        let json = serde_json::to_string(&serde_json::json!({ "token": secret })).unwrap();
        let out = s.redact(&json);
        assert_eq!(out, r#"{"token":"«redacted»"}"#);
        let twice = serde_json::to_string(&json).unwrap();
        assert!(!s.redact(&twice).contains("canary"), "{}", s.redact(&twice));
    }

    #[test]
    fn test_redact_covers_base64_at_every_alignment() {
        let s = secrets(&[CANARY]);
        for prefix in ["", "u", "us", "use", "user:"] {
            for alphabet in [STD, URL] {
                let encoded = base64(format!("{prefix}{CANARY}").as_bytes(), alphabet);
                let out = s.redact(&encoded);
                assert!(out.contains(REDACTED), "{prefix}: {out}");
                // What is left encodes at most the bits beside the secret.
                assert!(out.len() < REDACTED.len() + 12, "{prefix}: {out}");
            }
        }
    }

    #[test]
    fn test_redact_prefers_the_longer_of_overlapping_secrets() {
        let s = secrets(&["canary-secret", CANARY]);
        assert_eq!(s.redact(CANARY), REDACTED);
    }

    // --- verifying ---

    #[test]
    fn test_a_clean_cast_verifies() {
        assert_eq!(verify(&cast(&["$ ", "ls\r\n", "a b\r\n"]), &secrets(&[CANARY, TOKEN])), Ok(()));
    }

    #[test]
    fn test_a_declared_secret_in_one_output_event_fails() {
        let c = cast(&["$ ", &format!("got {CANARY}\r\n")]);
        assert_eq!(verify(&c, &secrets(&[CANARY])), Err((Place::Output(2), Leak::Declared(0))));
    }

    #[test]
    fn test_a_declared_secret_typed_one_keystroke_per_event_fails() {
        let mut outputs = vec!["$ ".to_string()];
        outputs.extend(CANARY.chars().map(|c| c.to_string()));
        let refs: Vec<&str> = outputs.iter().map(String::as_str).collect();
        assert_eq!(verify(&cast(&refs), &secrets(&[CANARY])), Err((Place::Output(2), Leak::Declared(0))));
    }

    #[test]
    fn test_a_declared_secret_split_at_any_point_across_events_fails() {
        let mut rng = Lcg(7);
        let s = secrets(&[CANARY, TOKEN]);
        for round in 0..500 {
            let secret = if round % 2 == 0 { CANARY } else { TOKEN };
            let text = format!("before {secret} after");
            // Cut the text into random pieces, one event each.
            let mut pieces = Vec::new();
            let chars: Vec<char> = text.chars().collect();
            let mut at = 0;
            while at < chars.len() {
                let n = 1 + rng.below(6);
                let end = (at + n).min(chars.len());
                pieces.push(chars[at..end].iter().collect::<String>());
                at = end;
            }
            let refs: Vec<&str> = pieces.iter().map(String::as_str).collect();
            let result = verify(&cast(&refs), &s);
            assert!(result.is_err(), "round {round}: {pieces:?}");
        }
    }

    #[test]
    fn test_a_secret_split_by_terminal_control_sequences_fails() {
        let (a, b) = CANARY.split_at(10);
        let c = cast(&[&format!("{a}\u{1b}[1m{b}\u{1b}[0m\r\n")]);
        assert!(verify(&c, &secrets(&[CANARY])).is_err());
    }

    #[test]
    fn test_a_secret_wrapped_across_two_output_lines_fails() {
        let (a, b) = CANARY.split_at(10);
        let c = cast(&[&format!("{a}\r\n"), &format!("{b}\r\n")]);
        assert!(verify(&c, &secrets(&[CANARY])).is_err());
    }

    #[test]
    fn test_a_short_secret_split_by_an_escape_or_a_line_break_fails_as_the_terminal_shows_it() {
        // Too short for a fragment to catch: only the terminal's view does.
        let s = secrets(&["Zq9xK2wP"]);
        for split in ["Zq9x\u{1b}[1mK2wP", "Zq9x\u{1b}]0;title\u{7}K2wP", "Zq9x\r\nK2wP"] {
            assert_eq!(verify(&cast(&[split]), &s), Err((Place::Output(1), Leak::Declared(0))), "{split:?}");
        }
    }

    #[test]
    fn test_a_printed_prefix_of_a_declared_secret_fails() {
        let c = cast(&[&format!("token: {}…\r\n", &CANARY[..14])]);
        assert_eq!(verify(&c, &secrets(&[CANARY])), Err((Place::Output(1), Leak::Fragment(0))));
    }

    #[test]
    fn test_the_public_prefix_of_a_declared_token_alone_is_no_fragment() {
        let c = cast(&["using sk-ant-oat01-… from the environment\r\n"]); // gitleaks:allow
        assert_eq!(verify(&c, &secrets(&[TOKEN])), Ok(()));
    }

    #[test]
    fn test_a_declared_secret_in_a_marker_label_fails() {
        let mut c = cast(&["$ "]);
        c.events[0].data = format!("Given the token {CANARY}");
        assert_eq!(verify(&c, &secrets(&[CANARY])), Err((Place::Marker(0), Leak::Declared(0))));
    }

    #[test]
    fn test_a_declared_secret_in_the_title_or_header_fails() {
        let s = secrets(&[CANARY]);
        let mut c = cast(&["$ "]);
        c.title = format!("t {CANARY}");
        assert_eq!(verify(&c, &s), Err((Place::Title, Leak::Declared(0))));
        let mut c = cast(&["$ "]);
        c.scenario.feature = format!("{CANARY}.feature");
        assert_eq!(verify(&c, &s), Err((Place::Feature, Leak::Declared(0))));
        let mut c = cast(&["$ "]);
        c.scenario.tags.push(CANARY.into());
        assert_eq!(verify(&c, &s), Err((Place::Tag(1), Leak::Declared(0))));
    }

    #[test]
    fn test_a_declared_secret_or_a_token_in_the_description_fails() {
        let mut c = cast(&["$ "]);
        c.scenario.description = format!("Uses\nthe token {CANARY}.");
        assert_eq!(verify(&c, &secrets(&[CANARY])), Err((Place::Description, Leak::Declared(0))));
        let mut c = cast(&["$ "]);
        c.scenario.description = format!("Uses {TOKEN}");
        assert_eq!(verify(&c, &Secrets::default()), Err((Place::Description, Leak::Token("anthropic"))));
    }

    #[test]
    fn test_a_declared_secret_spelled_differently_in_the_scenario_name_fails_at_the_path() {
        let mut c = cast(&["$ "]);
        c.scenario.name = "CANARY SECRET 0123456789".into();
        c.title = "t".into();
        assert_eq!(verify(&c, &secrets(&[CANARY])), Err((Place::Path, Leak::Declared(0))));
    }

    #[test]
    fn test_a_json_escaped_secret_in_output_fails() {
        let secret = r#"canary"quote\back-0123"#;
        let escaped = serde_json::to_string(secret).unwrap();
        let c = cast(&[&format!("{escaped}\r\n")]);
        assert!(verify(&c, &secrets(&[secret])).is_err());
    }

    #[test]
    fn test_an_undeclared_anthropic_token_fails() {
        let c = cast(&["$ ", &format!("export KEY={TOKEN}\r\n")]);
        assert_eq!(verify(&c, &Secrets::default()), Err((Place::Output(2), Leak::Token("anthropic"))));
    }

    #[test]
    fn test_an_undeclared_token_typed_one_keystroke_per_event_fails() {
        let outputs: Vec<String> = TOKEN.chars().map(|c| c.to_string()).collect();
        let refs: Vec<&str> = outputs.iter().map(String::as_str).collect();
        assert!(verify(&cast(&refs), &Secrets::default()).is_err());
    }

    #[test]
    fn test_an_undeclared_token_in_the_title_fails() {
        let mut c = cast(&["$ "]);
        c.title = TOKEN.into();
        assert_eq!(verify(&c, &Secrets::default()), Err((Place::Title, Leak::Token("anthropic"))));
    }

    #[test]
    fn test_the_bare_token_prefix_or_a_mask_is_not_a_token() {
        let c = cast(&["set sk-ant- keys; yours is sk-ant-oat01-…\r\n"]); // gitleaks:allow
        assert_eq!(verify(&c, &Secrets::default()), Ok(()));
    }

    #[test]
    fn test_a_github_token_fails() {
        let c = cast(&["ghp_FAKEfakeFAKEfake0123456789notreal\r\n"]); // gitleaks:allow
        assert_eq!(verify(&c, &Secrets::default()), Err((Place::Output(1), Leak::Token("github-ghp"))));
    }

    #[test]
    fn test_the_redacted_marker_verifies() {
        let c = cast(&[&format!("token {REDACTED}\r\n")]);
        assert_eq!(verify(&c, &secrets(&[CANARY, TOKEN])), Ok(()));
    }

    #[test]
    fn test_place_and_leak_display_never_carry_content() {
        let text = format!("{} {}", Place::Output(3), Leak::Declared(0));
        assert_eq!(text, "the output from event 3 declared secret #0");
    }

    // --- redacting a stream of chunks ---

    fn owned(chunks: &[&str]) -> Vec<String> {
        chunks.iter().map(|c| c.to_string()).collect()
    }

    #[test]
    fn test_a_secret_split_across_two_chunks_is_redacted_in_the_chunk_where_it_starts() {
        let (a, b) = CANARY.split_at(10);
        let chunks = owned(&[&format!("token {a}"), &format!("{b} ok\r\n")]);
        assert_eq!(secrets(&[CANARY]).redact_stream(&chunks), ["token «redacted»", " ok\r\n"]);
    }

    #[test]
    fn test_a_secret_split_one_character_per_chunk_is_redacted_whole() {
        let mut chunks = vec!["[".to_string()];
        chunks.extend(CANARY.chars().map(String::from));
        chunks.push("]".into());
        let out = secrets(&[CANARY]).redact_stream(&chunks);
        assert_eq!(out.concat(), "[«redacted»]");
        assert_eq!(out.len(), chunks.len(), "chunks are kept, emptied, so each keeps its place");
        assert_eq!(out[1], "«redacted»");
        assert!(out[2..out.len() - 1].iter().all(String::is_empty), "{out:?}");
    }

    #[test]
    fn test_a_chunk_ending_inside_one_secret_and_starting_another_is_redacted_on_both() {
        let (a, b) = CANARY.split_at(5);
        let (c, d) = TOKEN.split_at(20);
        let chunks = owned(&[a, &format!("{b} {c}"), d]);
        let out = secrets(&[CANARY, TOKEN]).redact_stream(&chunks);
        assert_eq!(out, ["«redacted»", " «redacted»", ""]);
    }

    #[test]
    fn test_a_json_escaped_secret_split_across_chunks_is_redacted() {
        let secret = r#"canary"quote\back-0123"#;
        let json = serde_json::json!({ "token": secret }).to_string();
        let (a, b) = json.split_at(18);
        let out = secrets(&[secret]).redact_stream(&owned(&[a, b]));
        assert_eq!(out.concat(), r#"{"token":"«redacted»"}"#);
    }

    #[test]
    fn test_redacting_a_stream_is_redacting_its_whole_text_whatever_the_cuts() {
        let s = secrets(&[CANARY, TOKEN]);
        let mut rng = Lcg(7);
        let pieces = [CANARY, TOKEN, "ab", " ", "\r\n", "é", "\u{1b}[1m", &CANARY[..13], "canary-"];
        for _ in 0..500 {
            let text: String = (0..rng.below(8) + 1).map(|_| pieces[rng.below(pieces.len())]).collect();
            // Cut at random character boundaries.
            let bounds: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
            let mut cuts: Vec<usize> = (0..rng.below(6)).map(|_| bounds[rng.below(bounds.len())]).collect();
            cuts.sort_unstable();
            cuts.dedup();
            let mut chunks = Vec::new();
            let mut from = 0;
            for cut in cuts.into_iter().chain([text.len()]) {
                chunks.push(text[from..cut].to_string());
                from = cut;
            }
            let out = s.redact_stream(&chunks);
            assert_eq!(out.len(), chunks.len());
            assert_eq!(out.concat(), s.redact(&text), "{chunks:?}");
        }
    }

    // --- what a terminal draws ---

    /// CANARY in three pieces of 8: none is a fragment, so no piece alone,
    /// nor two apart, is a leak in the bytes.
    const PIECES: [&str; 3] = ["canary-s", "ecret-01", "23456789"];

    /// `outputs` leak `leak` at event `event` on screen, and the bytes
    /// alone, as the byte check reads them, hold no leak. A line is read
    /// before anything on it is overwritten or erased: a secret drawn whole
    /// by then is named as declared, one read in part as a fragment.
    fn on_screen_only(outputs: &[&str], s: &Secrets, event: usize, leak: Leak) {
        let c = cast(outputs);
        assert_eq!(in_output_bytes(&c, s), None, "the bytes alone: {outputs:?}");
        assert_eq!(verify(&c, s), Err((Place::Output(event), leak)), "{outputs:?}");
    }

    #[test]
    fn test_a_secret_drawn_out_of_order_by_moving_the_cursor_fails() {
        let [a, b, c] = PIECES;
        let drawn = format!("\u{1b}[1;17H{c}\u{1b}[1;9H{b}\u{1b}[1;1H{a}\r\n");
        on_screen_only(&[&drawn], &secrets(&[CANARY]), 1, Leak::Declared(0));
    }

    #[test]
    fn test_a_secret_split_by_colour_codes_fails_as_the_terminal_parses_them() {
        let [a, b, c] = PIECES;
        // Plain SGR codes between the pieces: the bytes with escapes dropped
        // already hold the secret, and the screen does too.
        let plain = format!("{a}\u{1b}[31m{b}\u{1b}[0m{c}\r\n");
        assert_eq!(in_output_bytes(&cast(&[&plain]), &secrets(&[CANARY])), Some((1, Leak::Declared(0))));
        // An SGR cut short by the next one's ESC: a terminal drops the
        // first and acts on the second, where a byte scan reads on.
        let cut = format!("{a}\u{1b}[31\u{1b}[1m{b}\u{1b}[0\u{1b}[m{c}\r\n");
        on_screen_only(&[&cut], &secrets(&[CANARY]), 1, Leak::Declared(0));
    }

    #[test]
    fn test_a_secret_drawn_across_two_frames_fails_at_the_frame_that_completes_it() {
        let [a, b, c] = PIECES;
        let first = format!("{a}\u{1b}[2;1Hloading");
        let second = format!("\u{1b}[1;17H{c}\u{1b}[1;9H{b}");
        on_screen_only(&[&first, &second], &secrets(&[CANARY]), 2, Leak::Declared(0));
        assert_eq!(verify(&cast(&[&first]), &secrets(&[CANARY])), Ok(()));
    }

    #[test]
    fn test_a_secret_redrawn_over_an_erased_typo_fails() {
        // As a line editor corrects a typo: back over it, clear to the end
        // of the line, go on.
        let [a, b, c] = PIECES;
        let typed = format!("{a}X\u{8}\u{1b}[K{b}X\u{8}\u{1b}[K{c}\r\n");
        on_screen_only(&[&typed], &secrets(&[CANARY]), 1, Leak::Fragment(0));
    }

    #[test]
    fn test_a_secret_on_screen_only_between_two_frames_fails() {
        // Drawn and erased within one event: no frame ends on it, but a
        // player can be stepped through the cast's bytes.
        let [a, b, c] = PIECES;
        let flashed = format!("\u{1b}[1;17H{c}\u{1b}[1;9H{b}\u{1b}[1;1H{a}\r\u{1b}[2K");
        on_screen_only(&[&flashed], &secrets(&[CANARY]), 1, Leak::Declared(0));
        // Or printed over, not erased.
        let overprinted = format!("\u{1b}[1;17H{c}\u{1b}[1;9H{b}\u{1b}[1;1H{a}\r{}", "x".repeat(24));
        on_screen_only(&[&overprinted], &secrets(&[CANARY]), 1, Leak::Declared(0));
    }

    #[test]
    fn test_a_secret_with_a_space_made_by_erasing_a_character_fails() {
        // A blank cell reads as a space, so erasing can make such a secret.
        let drawn = "Zq9xYK2wP\u{1b}[1;5H\u{1b}[1X\r\n";
        on_screen_only(&[drawn], &secrets(&["Zq9x K2wP"]), 1, Leak::Declared(0));
    }

    #[test]
    fn test_an_undeclared_token_drawn_out_of_order_fails() {
        let (prefix, tail) = TOKEN.split_at("sk-ant-".len());
        let drawn = format!("\u{1b}[1;8H{tail}\u{1b}[1;1H{prefix}\r\n");
        on_screen_only(&[&drawn], &Secrets::default(), 1, Leak::Token("anthropic"));
    }

    #[test]
    fn test_a_secret_reaching_the_right_edge_runs_on_into_the_next_row() {
        // 100 columns: the first piece ends at the edge, the rest is
        // placed at the next row's start, as a wrapped line reads.
        let [a, b, c] = PIECES;
        let drawn = format!("\u{1b}[2;9H{c}\u{1b}[2;1H{b}\u{1b}[1;93H{a}");
        on_screen_only(&[&drawn], &secrets(&[CANARY]), 1, Leak::Fragment(0));
    }

    #[test]
    fn test_a_full_screen_program_that_never_shows_a_secret_verifies() {
        // Cursor moves, colours, clears, a spinner, the marker and a mask;
        // the secret's pieces shown one at a time, never together.
        let [a, b, c] = PIECES;
        let frames = [
            "\u{1b}[?25l\u{1b}[2J\u{1b}[H\u{1b}[1;32m✓\u{1b}[0m token: \u{1b}[1;20H«redacted»".to_string(),
            "\u{1b}[2;1Husing sk-ant-oat01-… from the environment".to_string(), // gitleaks:allow
            "\u{1b}[3;1H⠋ loading\r⠙ loading\r\u{1b}[K".to_string(),
            format!("\u{1b}[4;1H{a}\r\u{1b}[K(1/3)\r\u{1b}[K{b}\r\u{1b}[K(2/3)\r\u{1b}[K{c}\r\u{1b}[K"),
            "\u{1b}[?1049h\u{1b}[Hfull screen\u{1b}[?1049l\u{1b}[?25h\r\n".to_string(),
        ];
        let refs: Vec<&str> = frames.iter().map(String::as_str).collect();
        assert_eq!(verify(&cast(&refs), &secrets(&[CANARY, TOKEN])), Ok(()));
    }
}
