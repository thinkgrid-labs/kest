//! Diagnostics and the source locations they point at.

use serde::{Deserialize, Serialize};

use crate::backend::LibraryFunction;
use crate::digest::{sha256, sha256_list};
use crate::rule::{Acceptance, Rule};

/// Longest source line kept in a diagnostic, in characters. Generated files can have megabyte lines.
const MAX_SNIPPET_CHARS: usize = 200;

/// Hexadecimal digits in a fingerprint: 128 bits.
pub(crate) const FINGERPRINT_LENGTH: usize = 32;

/// How serious a diagnostic is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Fails the check and blocks output.
    Error,
    /// Reported, but does not fail the check.
    Warning,
}

/// A point in a source file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Position {
    /// 1-based line.
    pub line: usize,
    /// 1-based column in UTF-16 code units, as `tsc` and editors count.
    pub column: usize,
    /// 0-based byte offset into the UTF-8 text.
    pub offset: usize,
}

/// A range in a source file, with the text of its first line.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Location {
    /// Path relative to the working directory when inside it, absolute otherwise. Always `/`-separated.
    pub file: String,
    /// First character of the range.
    pub start: Position,
    /// One past the last character of the range.
    pub end: Position,
    /// The line `start` is on, cut to a bounded length.
    pub source: String,
}

/// What happens at a further place of a finding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum Role {
    /// The function waits for something else while the promise has no handler.
    WaitsHere,
    /// The promise goes out of reach without a handler.
    DroppedHere,
    /// Another value takes the place of the promise, which has no handler.
    OverwrittenHere,
    /// This `catch` does not run when the promise is rejected.
    NotCaughtHere,
    /// This `finally` does not wait for the promise.
    NotAwaitedHere,
    /// The input from outside enters the program.
    ComesFromHere,
    /// The input goes through this call.
    PassesHere,
    /// The check of the certificate is turned off.
    TurnedOffHere,
}

impl Role {
    /// The role in words, to stand beside the place.
    #[must_use]
    pub const fn text(self) -> &'static str {
        match self {
            Self::WaitsHere => "waits here, before the promise has a handler",
            Self::DroppedHere => "leaves here, and the promise never gets a handler",
            Self::OverwrittenHere => "replaced here, and the first promise never gets a handler",
            Self::NotCaughtHere => "does not run if the promise is rejected",
            Self::NotAwaitedHere => "runs without waiting for the promise",
            Self::ComesFromHere => "the input comes from here",
            Self::PassesHere => "the input is passed on here",
            Self::TurnedOffHere => "the check is turned off here",
        }
    }
}

/// A further place that explains a finding.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Related {
    /// Where.
    pub location: Location,
    /// What happens there.
    pub role: Role,
}

/// One reported violation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Diagnostic {
    /// Stable code, such as `ANY001`.
    pub code: &'static str,
    /// Stable readable name of the rule, such as `explicit-any`.
    pub rule: &'static str,
    /// Whether it fails the check.
    pub severity: Severity,
    /// What is wrong at this location.
    pub message: String,
    /// Where it is; absent for problems with the project as a whole.
    pub location: Option<Location>,
    /// Why the rule exists.
    pub explanation: &'static str,
    /// How to fix it without weakening the check.
    pub remediation: &'static str,
    /// The TypeScript code (`TS2322`) when the compiler reported it.
    pub compiler_code: Option<String>,
    /// Identifies the violation within its file for exceptions and baselines: it depends on the rule, the compiler
    /// code and the text of the line, not on the line number. For a security rule it also depends on what makes the
    /// operation unsafe: with another input it is another violation.
    pub fingerprint: String,
    /// For a promise nobody waits for: the functions of installed packages that return the promises, as the exceptions
    /// file names them. Empty if even one promise comes from anywhere else.
    pub promises_from: Vec<LibraryFunction>,
    /// Whether this is about a type that the compiler could not resolve. If compiler errors stand as well, it probably
    /// goes away with them.
    pub unresolved: bool,
    /// Further places that explain the violation, by position. The places are not part of the fingerprint: moving one of
    /// them does not make this another violation.
    pub related: Vec<Related>,
    /// How many further places were left out.
    pub more_related: usize,
}

impl Diagnostic {
    /// A diagnostic of `rule`, with the explanation and remediation the rule documents. `context` is the digest of the
    /// source line, from [`LineIndex::context`]; empty when there is none.
    #[must_use]
    pub fn new(
        rule: Rule,
        message: String,
        location: Option<Location>,
        compiler_code: Option<u32>,
        context: &str,
    ) -> Self {
        let compiler_code = compiler_code.map(|code| format!("TS{code}"));
        let mut fingerprint = sha256_list([rule.code(), compiler_code.as_deref().unwrap_or_default(), context]);
        fingerprint.truncate(FINGERPRINT_LENGTH);
        Self {
            code: rule.code(),
            rule: rule.name(),
            severity: rule.severity(),
            message,
            location,
            explanation: rule.explanation(),
            remediation: rule.remediation(),
            compiler_code,
            fingerprint,
            promises_from: Vec::new(),
            unresolved: false,
            related: Vec::new(),
            more_related: 0,
        }
    }

    /// The same diagnostic for one particular cause, given as a digest. Nothing changes if it is empty.
    #[must_use]
    pub fn caused_by(mut self, origin: &str) -> Self {
        if !origin.is_empty() {
            self.fingerprint = sha256_list([self.fingerprint.as_str(), origin]);
            self.fingerprint.truncate(FINGERPRINT_LENGTH);
        }
        self
    }

    /// The same diagnostic as a warning, for a fact that matters but does not decide the verdict in this run.
    #[must_use]
    pub fn as_warning(mut self) -> Self {
        self.severity = Severity::Warning;
        self
    }

    /// Which mechanism may accept this violation.
    #[must_use]
    pub fn acceptance(&self) -> Acceptance {
        Rule::from_code(self.code).map_or(Acceptance::Never, Rule::acceptance)
    }

    /// Order of the report: by file and position, project-wide problems first. Two that share it are one violation, so
    /// the fingerprint belongs to it: one operation can be unsafe for two reasons.
    pub(crate) fn sort_key(&self) -> (Option<&Location>, &'static str, &str, &str) {
        (self.location.as_ref(), self.code, &self.message, &self.fingerprint)
    }
}

/// Converts byte offsets of one source text into [`Location`]s.
pub struct LineIndex<'a> {
    text: &'a str,
    /// Byte offset each line starts at.
    starts: Vec<usize>,
}

impl<'a> LineIndex<'a> {
    /// Indexes the line starts of `text`.
    #[must_use]
    pub fn new(text: &'a str) -> Self {
        let bytes = text.as_bytes();
        let after_breaks = text.char_indices().filter_map(|(at, c)| {
            let ends_line = match c {
                '\n' | '\u{2028}' | '\u{2029}' => true,
                // `\r\n` is one break, counted at the `\n`.
                '\r' => bytes.get(at.saturating_add(1)) != Some(&b'\n'),
                _ => false,
            };
            ends_line.then(|| at.saturating_add(c.len_utf8()))
        });
        Self { text, starts: std::iter::once(0).chain(after_breaks).collect() }
    }

    /// The location of bytes `start..end` in `file`. Offsets outside the text, or inside a character, are moved back
    /// to the nearest valid one.
    #[must_use]
    pub fn location(&self, file: &str, start: usize, end: usize) -> Location {
        let start = self.position(start);
        let end = self.position(end.max(start.offset));
        let source = self.line(start.line).chars().take(MAX_SNIPPET_CHARS).collect();
        Location { file: file.to_owned(), start, end, source }
    }

    /// A digest of the whole line at byte `offset`, ignoring how it is indented and spaced.
    #[must_use]
    pub fn context(&self, offset: usize) -> String {
        let words: Vec<&str> = self.line(self.position(offset).line).split_whitespace().collect();
        sha256(words.join(" ").as_bytes())
    }

    /// The first line at or after the 1-based `line` that holds code: not blank and not a `//` comment.
    #[must_use]
    pub fn next_code_line(&self, line: usize) -> usize {
        (line..=self.starts.len())
            .find(|&line| {
                let text = self.line(line).trim_start();
                !text.is_empty() && !text.starts_with("//")
            })
            .unwrap_or(line)
    }

    /// The text of a 1-based line, without its line break.
    fn line(&self, line: usize) -> &'a str {
        let rest = self.text.get(self.line_start(line)..).unwrap_or_default();
        rest.split(['\n', '\r', '\u{2028}', '\u{2029}']).next().unwrap_or_default()
    }

    fn line_start(&self, line: usize) -> usize {
        self.starts.get(line.saturating_sub(1)).copied().unwrap_or_default()
    }

    fn position(&self, offset: usize) -> Position {
        let mut offset = offset.min(self.text.len());
        while !self.text.is_char_boundary(offset) {
            offset = offset.saturating_sub(1);
        }
        // At least one, as the first line starts at 0.
        let line = self.starts.partition_point(|&start| start <= offset);
        let before = self.text.get(self.line_start(line)..offset).unwrap_or_default();
        Position { line, column: before.encode_utf16().count().saturating_add(1), offset }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str, start: usize, end: usize) -> (usize, usize, usize, String) {
        let location = LineIndex::new(text).location("a.ts", start, end);
        (location.start.line, location.start.column, location.end.column, location.source)
    }

    #[test]
    fn counts_lines_across_every_break_kind() {
        let text = "a\nb\r\nc\rd\u{2028}e";
        assert_eq!(at(text, 0, 1), (1, 1, 2, "a".into()));
        assert_eq!(at(text, 2, 3), (2, 1, 2, "b".into()));
        assert_eq!(at(text, 5, 6), (3, 1, 2, "c".into()));
        assert_eq!(at(text, 7, 8), (4, 1, 2, "d".into()));
        assert_eq!(at(text, 11, 12), (5, 1, 2, "e".into()));
    }

    #[test]
    fn columns_are_utf16_code_units() {
        // The emoji is 4 bytes and 2 code units.
        assert_eq!(at("'😀' x", 7, 8), (1, 6, 7, "'😀' x".into()));
    }

    #[test]
    fn bad_offsets_are_clamped_not_panics() {
        assert_eq!(at("é", 1, 99), (1, 1, 2, "é".into()));
        assert_eq!(at("", 5, 2), (1, 1, 1, String::new()));
    }

    #[test]
    fn context_ignores_position_and_spacing_but_not_content() {
        let context = |text: &str, at: usize| LineIndex::new(text).context(at);
        assert_eq!(context("let a: any;", 0), context("\r\n\r\n\t let  a: any;  \r\n", 8));
        assert_ne!(context("let a: any;", 0), context("let b: any;", 0));
        // The whole line counts, also where the snippet is cut.
        let long = "x".repeat(MAX_SNIPPET_CHARS);
        assert_ne!(context(&format!("{long}a"), 0), context(&format!("{long}b"), 0));
    }

    #[test]
    fn the_next_code_line_skips_blanks_and_comments() {
        assert_eq!(LineIndex::new("// a\n\n  // b\ncode\n").next_code_line(2), 4);
        assert_eq!(LineIndex::new("// a").next_code_line(2), 2);
    }

    #[test]
    fn another_cause_is_another_violation() {
        let caused = |origin: &str| {
            Diagnostic::new(Rule::ShellInjection, "m".into(), None, None, "line").caused_by(origin).fingerprint
        };
        let plain = Diagnostic::new(Rule::ShellInjection, "m".into(), None, None, "line").fingerprint;
        assert_eq!(caused(""), plain);
        assert_eq!(caused("one"), caused("one"));
        assert_eq!(caused("one").len(), plain.len());
        assert!(caused("one") != plain && caused("one") != caused("two"));
    }

    #[test]
    fn long_lines_are_cut() {
        assert_eq!(at(&"x".repeat(5000), 0, 1).3.len(), MAX_SNIPPET_CHARS);
    }
}
