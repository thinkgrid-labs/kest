//! Controlled exceptions, approved type tests and migration baselines.
//!
//! Two files, both beside the project's `tsconfig.json`, can accept a violation. Source comments never can.
//!
//! - [`EXCEPTIONS_FILE`] is for the few violations a team decides to keep. It covers policy rules only, never an error
//!   of the compiler.
//! - [`BASELINE_FILE`] is for adopting the tool on existing code. It is applied only on request, and a result that used
//!   it is never a strict pass. It covers a compiler error only when the policy introduced it: an error the project has
//!   under its own configuration cannot be accepted.
//!
//! Every entry names one rule, one file, one fingerprint and a number of occurrences. An entry that matches less than
//! it says is an error, so both files can only shrink.
//!
//! The exceptions file can also name functions of installed packages that handle the failure of their own promises:
//! see [`HandledPromise`].

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::date::Date;
use crate::diagnostic::{Diagnostic, FINGERPRINT_LENGTH, Location, Position};
use crate::handled::{self, AcceptedFunction, HandledPromise};
use crate::rule::{Acceptance, Rule};

/// Name of the exceptions file.
pub const EXCEPTIONS_FILE: &str = "strict-exceptions.json";
/// Name of the migration baseline.
pub const BASELINE_FILE: &str = "strict-baseline.json";

/// Version of both formats.
const FORMAT_VERSION: u32 = 1;
/// Longest life of an entry. Exceptions are for a time, so somebody has to look at each at least once a year.
const MAX_DAYS: i64 = 366;
/// Shortest reason that can say anything.
const MIN_REASON_CHARS: usize = 10;

/// Which file an allowance comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// The exceptions file.
    Exception,
    /// The migration baseline.
    Baseline,
}

/// What a violation is matched on.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct Key {
    /// Absolute, `/`-separated path.
    file: String,
    /// Stable code of the rule.
    rule: String,
    compiler_code: Option<String>,
    fingerprint: String,
}

/// Accepted occurrences of one violation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Allowance {
    source: Source,
    key: Key,
    /// The path as written in the file.
    file: String,
    count: usize,
    terms: Terms,
}

/// Why, by whom and until when something is accepted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Terms {
    /// Why it is accepted.
    pub reason: String,
    /// Who answers for it.
    pub owner: String,
    /// Last day it is accepted.
    pub expires: Date,
}

impl Terms {
    /// What is wrong with the terms, if anything.
    ///
    /// # Errors
    /// When the reason or owner says too little, or the date is too far away. A past date is not an error here.
    pub fn validate(&self, today: Date) -> Result<(), String> {
        if self.reason.trim().chars().count() < MIN_REASON_CHARS {
            return Err(format!("`reason` must explain the exception in at least {MIN_REASON_CHARS} characters"));
        }
        if self.owner.trim().is_empty() {
            return Err("`owner` must name who answers for the exception".to_owned());
        }
        let latest = today.plus_days(MAX_DAYS);
        if self.expires > latest {
            return Err(format!("`expires` must be within a year, at the latest {latest}"));
        }
        Ok(())
    }
}

/// A file approved to contain negative type tests.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeTestApproval {
    /// Absolute, `/`-separated path.
    pub path: String,
    /// The path as written in the file.
    pub file: String,
    /// Why, by whom and until when.
    pub terms: Terms,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ExceptionsFormat {
    version: u32,
    #[serde(default)]
    exceptions: Vec<ExceptionEntry>,
    #[serde(default)]
    type_tests: Vec<TypeTestEntry>,
    #[serde(default)]
    handled_promises: Vec<HandledPromiseEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ExceptionEntry {
    rule: String,
    file: String,
    fingerprint: String,
    count: usize,
    reason: String,
    owner: String,
    expires: Date,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct TypeTestEntry {
    file: String,
    reason: String,
    owner: String,
    expires: Date,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct HandledPromiseEntry {
    package: String,
    version: String,
    function: String,
    #[serde(default)]
    options: Vec<String>,
    reason: String,
    owner: String,
    expires: Date,
}

/// The migration baseline as written to disk.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Baseline {
    version: u32,
    reason: String,
    owner: String,
    expires: Date,
    entries: Vec<BaselineEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct BaselineEntry {
    file: String,
    rule: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    compiler_code: Option<String>,
    fingerprint: String,
    count: usize,
}

/// What a file accepts, and what is wrong with it. Entries that are wrong are left out of what it accepts.
#[derive(Clone, Debug, Default)]
pub struct Loaded {
    /// Accepted violations.
    pub allowances: Vec<Allowance>,
    /// Approved type tests.
    pub type_tests: Vec<TypeTestApproval>,
    /// Functions approved to handle the failure of their own promises.
    pub handled_promises: Vec<HandledPromise>,
    /// Malformed and expired entries.
    pub problems: Vec<Diagnostic>,
    /// The terms of a baseline, which hold for all of its entries.
    pub baseline_terms: Option<Terms>,
}

impl Loaded {
    fn problem(&mut self, rule: Rule, name: &str, message: impl std::fmt::Display) {
        self.problems.push(Diagnostic::new(rule, format!("`{name}`: {message}"), None, None, ""));
    }

    /// Whether the terms allow the entry to be used today.
    fn in_force(&mut self, terms: &Terms, today: Date, name: &str, entry: &str) -> bool {
        if let Err(problem) = terms.validate(today) {
            self.problem(Rule::MalformedException, name, format_args!("{entry}: {problem}"));
            return false;
        }
        if terms.expires < today {
            let (owner, expires) = (&terms.owner, terms.expires);
            self.problem(Rule::ExpiredException, name, format_args!("{entry} expired on {expires} (owner: {owner})"));
            return false;
        }
        true
    }

    fn allow(&mut self, allowance: Allowance, name: &str) {
        let Allowance { source, key, file, count, .. } = &allowance;
        let entry = format!("{} in `{file}`", key.rule);
        let acceptance = Rule::from_code(&key.rule).map(Rule::acceptance);
        let problem = match (acceptance, source) {
            (None, _) => Some(format!("unknown rule `{}`", key.rule)),
            (Some(Acceptance::Never), _) => Some(format!("{entry}: this rule has no exceptions")),
            (Some(Acceptance::BaselineOnly), Source::Exception) => {
                Some(format!("{entry}: this rule can only be accepted by a migration baseline"))
            }
            _ if key.fingerprint.len() != FINGERPRINT_LENGTH
                || !key.fingerprint.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')) =>
            {
                Some(format!("{entry}: `fingerprint` must be copied from the violation's JSON report"))
            }
            _ if *count == 0 => Some(format!("{entry}: `count` must be at least 1")),
            _ if self.allowances.iter().any(|other| other.key == *key) => {
                Some(format!("{entry}: the entry appears twice; use `count`"))
            }
            _ => None,
        };
        match problem.or_else(|| check_path(file).err().map(|problem| format!("{entry}: {problem}"))) {
            Some(problem) => self.problem(Rule::MalformedException, name, problem),
            None => self.allowances.push(allowance),
        }
    }
}

/// An exact relative path: no patterns, and only one way to write it.
fn check_path(file: &str) -> Result<(), String> {
    let mut inside = false;
    let exact = file.split('/').all(|part| match part {
        ".." => !inside,
        "" | "." => false,
        _ => {
            inside = true;
            true
        }
    });
    if exact && inside && !file.contains(['*', '?', '\\', ':']) {
        Ok(())
    } else {
        Err("`file` must be the exact path of one file, relative to this file, with `/` separators".to_owned())
    }
}

/// Reads an exceptions file. `base` is the absolute directory it is in.
#[must_use]
pub fn load_exceptions(text: &str, base: &str, today: Date) -> Loaded {
    let mut loaded = Loaded::default();
    let format: ExceptionsFormat = match serde_json::from_str(text) {
        Ok(format) => format,
        Err(error) => {
            loaded.problem(Rule::MalformedException, EXCEPTIONS_FILE, error);
            return loaded;
        }
    };
    if !supported(format.version, &mut loaded, EXCEPTIONS_FILE) {
        return loaded;
    }
    for ExceptionEntry { rule, file, fingerprint, count, reason, owner, expires } in format.exceptions {
        let terms = Terms { reason, owner, expires };
        if loaded.in_force(&terms, today, EXCEPTIONS_FILE, &format!("{rule} in `{file}`")) {
            let key = Key { file: absolute(base, &file), rule, compiler_code: None, fingerprint };
            loaded.allow(Allowance { source: Source::Exception, key, file, count, terms }, EXCEPTIONS_FILE);
        }
    }
    for TypeTestEntry { file, reason, owner, expires } in format.type_tests {
        let terms = Terms { reason, owner, expires };
        if loaded.in_force(&terms, today, EXCEPTIONS_FILE, &format!("type test `{file}`")) {
            match check_path(&file) {
                Err(problem) => {
                    let message = format!("type test `{file}`: {problem}");
                    loaded.problem(Rule::MalformedException, EXCEPTIONS_FILE, message);
                }
                Ok(()) => {
                    loaded.type_tests.push(TypeTestApproval { path: absolute(base, &file), file, terms });
                }
            }
        }
    }
    for entry in format.handled_promises {
        let HandledPromiseEntry { package, version, function, options, reason, owner, expires } = entry;
        let name = format!("`{function}` of {package} {version}");
        let entry = HandledPromise { package, version, function, options, terms: Terms { reason, owner, expires } };
        if loaded.in_force(&entry.terms, today, EXCEPTIONS_FILE, &name) {
            if let Err(problem) = entry.validate() {
                loaded.problem(Rule::MalformedException, EXCEPTIONS_FILE, format_args!("{name}: {problem}"));
            } else if loaded.handled_promises.iter().any(|other| other.overlaps(&entry)) {
                let message = format_args!("{name}: another entry already approves this function");
                loaded.problem(Rule::MalformedException, EXCEPTIONS_FILE, message);
            } else {
                loaded.handled_promises.push(entry);
            }
        }
    }
    loaded
}

/// Reads a migration baseline. `base` is the absolute directory it is in.
#[must_use]
pub fn load_baseline(text: &str, base: &str, today: Date) -> Loaded {
    let mut loaded = Loaded::default();
    let baseline: Baseline = match serde_json::from_str(text) {
        Ok(baseline) => baseline,
        Err(error) => {
            loaded.problem(Rule::MalformedException, BASELINE_FILE, error);
            return loaded;
        }
    };
    let Baseline { version, reason, owner, expires, entries } = baseline;
    let terms = Terms { reason, owner, expires };
    if !supported(version, &mut loaded, BASELINE_FILE) || !loaded.in_force(&terms, today, BASELINE_FILE, "the baseline")
    {
        return loaded;
    }
    loaded.baseline_terms = Some(terms.clone());
    for BaselineEntry { file, rule, compiler_code, fingerprint, count } in entries {
        let key = Key { file: absolute(base, &file), rule, compiler_code, fingerprint };
        let allowance = Allowance { source: Source::Baseline, key, file, count, terms: terms.clone() };
        loaded.allow(allowance, BASELINE_FILE);
    }
    loaded
}

fn supported(version: u32, loaded: &mut Loaded, name: &str) -> bool {
    if version != FORMAT_VERSION {
        let message = format!("unsupported `version` {version}; this tool reads version {FORMAT_VERSION}");
        loaded.problem(Rule::MalformedException, name, message);
    }
    version == FORMAT_VERSION
}

/// Reports every entry of `current` that `trusted` does not contain, or contains with a lower count or an earlier end.
#[must_use]
pub fn unauthorized(current: &Loaded, trusted: &Loaded) -> Vec<Diagnostic> {
    let report = |message: String| Diagnostic::new(Rule::UnauthorizedException, message, None, None, "");
    let mut problems = Vec::new();
    for entry in &current.allowances {
        let approved = trusted.allowances.iter().any(|other| {
            (other.source, &other.key) == (entry.source, &entry.key)
                && other.count >= entry.count
                && other.terms.expires >= entry.terms.expires
        });
        if !approved {
            let (rule, file) = (&entry.key.rule, &entry.file);
            let place = match entry.source {
                Source::Exception => EXCEPTIONS_FILE,
                Source::Baseline => BASELINE_FILE,
            };
            problems.push(report(format!("`{place}`: {rule} in `{file}` is new or wider than what was approved")));
        }
    }
    for test in &current.type_tests {
        let approved =
            trusted.type_tests.iter().any(|other| other.path == test.path && other.terms.expires >= test.terms.expires);
        if !approved {
            let file = &test.file;
            problems
                .push(report(format!("`{EXCEPTIONS_FILE}`: type test `{file}` is new or lasts longer than approved")));
        }
    }
    for entry in &current.handled_promises {
        if !trusted.handled_promises.iter().any(|other| other.contains(entry)) {
            let HandledPromise { package, version, function, .. } = entry;
            problems.push(report(format!(
                "`{EXCEPTIONS_FILE}`: `{function}` of {package} {version} is new or wider than what was approved"
            )));
        }
    }
    problems
}

/// `path` under the absolute directory `base`, with `/` separators and without `.` and `..`.
#[must_use]
pub fn absolute(base: &str, path: &str) -> String {
    let path = path.replace('\\', "/");
    let rooted = path.starts_with('/') || path.as_bytes().get(1) == Some(&b':');
    let whole = if rooted { path } else { format!("{}/{path}", base.replace('\\', "/")) };
    let mut parts: Vec<&str> = Vec::new();
    for part in whole.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    let joined = parts.join("/");
    if whole.starts_with('/') { format!("/{joined}") } else { joined }
}

/// The start of an error that `tsc` reports for the project as configured: file as reported, line and column.
type OwnError = (String, Position);

/// Everything that may be accepted in one run.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Ledger {
    /// Absolute directory that reported paths are relative to.
    working_directory: String,
    allowances: Vec<Allowance>,
    handled_promises: Vec<HandledPromise>,
    /// Errors the project has without the policy. No baseline covers them.
    own_errors: BTreeSet<OwnError>,
}

/// An allowance and the violations it accepted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Accepted {
    /// Where it was accepted.
    pub source: Source,
    /// Code of the rule.
    pub rule: String,
    /// The TypeScript code, for an error of the compiler.
    pub compiler_code: Option<String>,
    /// The file, as written in the entry.
    pub file: String,
    /// Identifies the violation within the file.
    pub fingerprint: String,
    /// How many occurrences are accepted.
    pub allowed: usize,
    /// Where they were found.
    pub locations: Vec<Location>,
    /// Why, by whom and until when.
    #[serde(flatten)]
    pub terms: Terms,
}

impl Ledger {
    /// A ledger that accepts what `loaded` does. `working_directory` is the one that reported paths are relative to.
    #[must_use]
    pub fn new(working_directory: &str, loaded: &Loaded) -> Self {
        Self {
            working_directory: working_directory.to_owned(),
            allowances: loaded.allowances.clone(),
            handled_promises: loaded.handled_promises.clone(),
            own_errors: BTreeSet::new(),
        }
    }

    /// Whether any entry accepts an error of the compiler, which needs [`Ledger::exclude`] to be judged.
    #[must_use]
    pub fn covers_compiler_errors(&self) -> bool {
        self.allowances.iter().any(|allowance| allowance.key.compiler_code.is_some())
    }

    /// Marks places where the project has an error of its own. Whatever the policy reports there cannot be accepted.
    pub fn exclude(&mut self, errors: impl IntoIterator<Item = Location>) {
        self.own_errors.extend(errors.into_iter().map(|location| (location.file, location.start)));
    }

    /// Whether a baseline may accept `diagnostic`.
    fn is_acceptable(&self, diagnostic: &Diagnostic) -> bool {
        let Some(location) = &diagnostic.location else { return false };
        diagnostic.acceptance() != Acceptance::Never
            && (diagnostic.compiler_code.is_none()
                || !self.own_errors.contains(&(location.file.clone(), location.start)))
    }

    fn key(&self, diagnostic: &Diagnostic) -> Option<Key> {
        let file = absolute(&self.working_directory, &diagnostic.location.as_ref()?.file);
        let (rule, compiler_code) = (diagnostic.code.to_owned(), diagnostic.compiler_code.clone());
        self.is_acceptable(diagnostic).then(|| Key {
            file,
            rule,
            compiler_code,
            fingerprint: diagnostic.fingerprint.clone(),
        })
    }

    /// Splits `diagnostics` into those that stand and the entries that accepted the rest. Entries that accepted
    /// nothing are included. Within one entry, the first occurrences in the file are the accepted ones. A finding that
    /// approved functions explain needs no entry of its own, so one that it has counts as unused.
    #[must_use]
    pub fn apply(&self, diagnostics: Vec<Diagnostic>) -> (Vec<Diagnostic>, Acceptances) {
        let mut accepted: Vec<Accepted> = self.allowances.iter().map(Accepted::none).collect();
        let mut functions: Vec<AcceptedFunction> = self.handled_promises.iter().map(AcceptedFunction::none).collect();
        let entries: BTreeMap<&Key, usize> =
            self.allowances.iter().enumerate().map(|(index, allowance)| (&allowance.key, index)).collect();
        let standing = diagnostics
            .into_iter()
            .filter(|diagnostic| {
                if handled::accept(&self.handled_promises, &mut functions, diagnostic) {
                    return false;
                }
                let entry = self.key(diagnostic).and_then(|key| entries.get(&key)).and_then(|&at| accepted.get_mut(at));
                match (entry, &diagnostic.location) {
                    (Some(entry), Some(location)) if entry.locations.len() < entry.allowed => {
                        entry.locations.push(location.clone());
                        false
                    }
                    _ => true,
                }
            })
            .collect();
        (standing, Acceptances { entries: accepted, functions })
    }

    /// A baseline that accepts everything in `diagnostics` that a baseline may accept, and the diagnostics it may not.
    /// `base` is the absolute directory the baseline will be in.
    #[must_use]
    pub fn baseline(&self, diagnostics: Vec<Diagnostic>, base: &str, terms: Terms) -> (Baseline, Vec<Diagnostic>) {
        let mut counts: BTreeMap<Key, usize> = BTreeMap::new();
        let mut refused = Vec::new();
        for diagnostic in diagnostics {
            match self.key(&diagnostic) {
                Some(key) => {
                    let count = counts.entry(key).or_default();
                    *count = count.saturating_add(1);
                }
                None => refused.push(diagnostic),
            }
        }
        let entries = counts.into_iter().map(|(key, count)| BaselineEntry {
            file: relative(base, &key.file),
            rule: key.rule,
            compiler_code: key.compiler_code,
            fingerprint: key.fingerprint,
            count,
        });
        (Baseline::new(terms, entries.collect()), refused)
    }
}

/// Everything that was accepted in one run, by entry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Acceptances {
    /// Exceptions and baseline entries for single violations.
    pub entries: Vec<Accepted>,
    /// Functions approved to handle the failure of their own promises.
    pub functions: Vec<AcceptedFunction>,
}

impl Acceptances {
    /// The problems with entries that accept more than exists.
    pub fn unused(&self) -> impl Iterator<Item = Diagnostic> {
        let entries = self.entries.iter().filter_map(Accepted::unused);
        entries.chain(self.functions.iter().filter_map(AcceptedFunction::unused))
    }
}

impl Accepted {
    fn none(allowance: &Allowance) -> Self {
        let Allowance { source, key, file, count, terms } = allowance.clone();
        let Key { rule, compiler_code, fingerprint, .. } = key;
        Self { source, rule, compiler_code, file, fingerprint, allowed: count, locations: Vec::new(), terms }
    }

    /// The problem with an entry that accepts more than exists.
    #[must_use]
    pub fn unused(&self) -> Option<Diagnostic> {
        let (rule, file, allowed, found) = (&self.rule, &self.file, self.allowed, self.locations.len());
        let place = match self.source {
            Source::Exception => EXCEPTIONS_FILE,
            Source::Baseline => BASELINE_FILE,
        };
        let message = format!("`{place}`: {rule} in `{file}` accepts {allowed}, but {found} found");
        (found < allowed).then(|| Diagnostic::new(Rule::UnusedException, message, None, None, ""))
    }
}

impl Baseline {
    fn new(terms: Terms, mut entries: Vec<BaselineEntry>) -> Self {
        entries.sort();
        let Terms { reason, owner, expires } = terms;
        Self { version: FORMAT_VERSION, reason, owner, expires, entries }
    }

    /// The baseline without what `accepted` no longer needs. It never accepts anything new.
    #[must_use]
    pub fn shrunk(terms: Terms, accepted: &[Accepted]) -> Self {
        let entries = accepted
            .iter()
            .filter(|entry| entry.source == Source::Baseline && !entry.locations.is_empty())
            .map(|entry| BaselineEntry {
                file: entry.file.clone(),
                rule: entry.rule.clone(),
                compiler_code: entry.compiler_code.clone(),
                fingerprint: entry.fingerprint.clone(),
                count: entry.locations.len(),
            })
            .collect();
        Self::new(terms, entries)
    }

    /// Violations accepted.
    #[must_use]
    pub fn total(&self) -> usize {
        self.entries.iter().fold(0, |total, entry| total.saturating_add(entry.count))
    }

    /// The file's contents.
    ///
    /// # Errors
    /// When serialization fails.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self).map(|json| json + "\n")
    }
}

/// The absolute `file` as seen from the absolute directory `base`.
#[must_use]
pub fn relative(base: &str, file: &str) -> String {
    let base = absolute(base, "");
    let (mut from, mut to) = (base.split('/').peekable(), file.split('/').peekable());
    while from.peek().is_some() && from.peek() == to.peek() {
        from.next();
        to.next();
    }
    from.filter(|part| !part.is_empty()).map(|_| "..").chain(to).collect::<Vec<_>>().join("/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostic::LineIndex;

    fn today() -> Date {
        Date::try_from("2026-12-25".to_owned()).unwrap_or_else(|_| Date::today())
    }

    fn terms(expires: Date) -> Terms {
        Terms { reason: "tracked in PROJ-1".into(), owner: "@team".into(), expires }
    }

    fn violation(rule: Rule, code: Option<u32>, line: &str, at: usize) -> Diagnostic {
        let text = "\n".repeat(at) + line;
        let index = LineIndex::new(&text);
        Diagnostic::new(rule, "m".into(), Some(index.location("src/a.ts", at, at)), code, &index.context(at))
    }

    fn baseline_of(diagnostics: &[Diagnostic]) -> Loaded {
        let ledger = Ledger::new("/p", &Loaded::default());
        let (baseline, refused) = ledger.baseline(diagnostics.to_vec(), "/p", terms(today()));
        assert_eq!(refused, []);
        load_baseline(&baseline.to_json().unwrap_or_default(), "/p", today())
    }

    fn exception(changes: &[(&str, &str)]) -> Loaded {
        let mut entry = BTreeMap::from([
            ("rule", "\"ANY001\""),
            ("file", "\"src/a.ts\""),
            ("fingerprint", "\"0123456789abcdef0123456789abcdef\""),
            ("count", "1"),
            ("reason", "\"tracked in PROJ-1\""),
            ("owner", "\"@team\""),
            ("expires", "\"2027-01-31\""),
        ]);
        entry.extend(changes.iter().copied());
        let fields: Vec<String> = entry
            .iter()
            .filter(|(_, value)| !value.is_empty())
            .map(|(key, value)| format!("\"{key}\":{value}"))
            .collect();
        load_exceptions(&format!("{{\"version\":1,\"exceptions\":[{{{}}}]}}", fields.join(",")), "/p", today())
    }

    #[test]
    fn a_baseline_accepts_what_it_recorded_and_nothing_more() {
        let old = [violation(Rule::ExplicitAny, None, "a: any", 0), violation(Rule::ExplicitAny, None, "a: any", 5)];
        let loaded = baseline_of(&old);
        assert_eq!((loaded.allowances.len(), loaded.problems.len()), (1, 0));
        let ledger = Ledger::new("/p", &loaded);

        // Moved to other lines: still the same violations.
        let moved =
            vec![violation(Rule::ExplicitAny, None, "  a:  any", 9), violation(Rule::ExplicitAny, None, "a: any", 7)];
        let (standing, accepted) = ledger.apply(moved.clone());
        assert_eq!(standing, []);
        assert_eq!(accepted.unused().count(), 0);

        // One more of the same, another line, and another rule on the same line all stand.
        for new in [
            violation(Rule::ExplicitAny, None, "a: any", 20),
            violation(Rule::ExplicitAny, None, "b: any", 0),
            violation(Rule::UnsafeAny, None, "a: any", 0),
        ] {
            let all = moved.iter().cloned().chain([new.clone()]).collect();
            assert_eq!(ledger.apply(all).0, [new]);
        }
    }

    #[test]
    fn a_fixed_violation_makes_its_entry_an_error() {
        let one = violation(Rule::ExplicitAny, None, "a: any", 0);
        let loaded = baseline_of(&[one.clone(), violation(Rule::ExplicitAny, None, "a: any", 1)]);
        let (_, accepted) = Ledger::new("/p", &loaded).apply(vec![one]);
        let unused: Vec<_> = accepted.unused().collect();
        assert!(matches!(&unused[..], [one] if one.code == "EXC003" && one.message.contains("accepts 2, but 1 found")));
        assert_eq!(Baseline::shrunk(terms(today()), &accepted.entries).total(), 1);
    }

    #[test]
    fn the_projects_own_compiler_errors_are_never_accepted() {
        let error = violation(Rule::CompilerError, Some(2322), "x", 3);
        let mut ledger = Ledger::new("/p", &baseline_of(std::slice::from_ref(&error)));
        assert!(ledger.covers_compiler_errors());
        assert_eq!(ledger.apply(vec![error.clone()]).0, []);
        ledger.exclude(error.location.clone());
        assert_eq!(ledger.apply(vec![error.clone()]).0, std::slice::from_ref(&error));
        assert_eq!(ledger.baseline(vec![error.clone()], "/p", terms(today())).1, [error]);
    }

    #[test]
    fn rules_without_exceptions_are_refused_everywhere() {
        for rule in Rule::ALL {
            let code = format!("\"{}\"", rule.code());
            let loaded = exception(&[("rule", &code)]);
            assert_eq!(loaded.allowances.len(), usize::from(rule.acceptance() == Acceptance::Exception), "{code}");
            let (_, refused) = Ledger::new("/p", &Loaded::default()).baseline(
                vec![violation(rule, None, "x", 0)],
                "/p",
                terms(today()),
            );
            assert_eq!(refused.len(), usize::from(rule.acceptance() == Acceptance::Never), "{code}");
        }
    }

    #[test]
    fn vague_entries_are_malformed_and_not_applied() {
        assert_eq!(exception(&[]).problems, []);
        for change in [
            ("rule", "\"*\""),
            ("rule", "\"any001\""),
            ("rule", ""),
            ("file", "\"src/*.ts\""),
            ("file", "\"src\\\\a.ts\""),
            ("file", "\"./src/a.ts\""),
            ("file", "\"/p/src/a.ts\""),
            ("file", "\"src/../src/a.ts\""),
            ("file", "\"src/\""),
            ("file", "\"..\""),
            ("fingerprint", "\"\""),
            ("fingerprint", "\"0123456789ABCDEF0123456789ABCDEF\""),
            ("fingerprint", ""),
            ("count", "0"),
            ("count", "-1"),
            ("count", ""),
            ("reason", "\"later\""),
            ("reason", ""),
            ("owner", "\" \""),
            ("owner", ""),
            ("expires", "\"2027-12-27\""),
            ("expires", "\"never\""),
            ("expires", ""),
            ("disableAll", "true"),
        ] {
            let loaded = exception(&[change]);
            assert_eq!(loaded.allowances, [], "{change:?}");
            assert!(matches!(&loaded.problems[..], [one] if one.code == "EXC001"), "{change:?}");
        }
        for text in ["", "[]", "{}", "{\"version\":2}", "{\"version\":1,\"disabled\":true}"] {
            assert_eq!(load_exceptions(text, "/p", today()).problems.len(), 1, "{text}");
            assert_eq!(load_baseline(text, "/p", today()).problems.len(), 1, "{text}");
        }
    }

    #[test]
    fn an_entry_ends_the_day_after_it_expires() {
        assert_eq!(exception(&[("expires", "\"2026-12-25\"")]).allowances.len(), 1);
        let expired = exception(&[("expires", "\"2026-12-24\"")]);
        assert_eq!(expired.allowances, []);
        assert!(matches!(&expired.problems[..], [one] if one.code == "EXC002"));
    }

    #[test]
    fn only_what_the_trusted_copy_contains_is_authorized() {
        let trusted = exception(&[("count", "2")]);
        assert_eq!(unauthorized(&exception(&[]), &trusted), []);
        for change in [("count", "3"), ("expires", "\"2027-02-01\""), ("file", "\"src/b.ts\""), ("rule", "\"NUL002\"")]
        {
            assert_eq!(unauthorized(&exception(&[change]), &trusted).len(), 1, "{change:?}");
        }
        assert_eq!(unauthorized(&exception(&[]), &Loaded::default()).len(), 1);
        let test = |expires| {
            let entry =
                format!("\"file\":\"t.ts\",\"reason\":\"tests the API\",\"owner\":\"o\",\"expires\":\"{expires}\"");
            load_exceptions(&format!("{{\"version\":1,\"typeTests\":[{{{entry}}}]}}"), "/p", today())
        };
        assert_eq!(unauthorized(&test("2027-01-01"), &test("2027-01-01")), []);
        assert_eq!(unauthorized(&test("2027-01-02"), &test("2027-01-01")).len(), 1);
    }

    #[test]
    fn paths_have_one_absolute_form() {
        assert_eq!(absolute("/p/x", "../src/./a.ts"), "/p/src/a.ts");
        assert_eq!(absolute("/p", "/q/a.ts"), "/q/a.ts");
        assert_eq!(absolute("C:\\p", "src\\a.ts"), "C:/p/src/a.ts");
        assert_eq!(relative("/p/x", "/p/src/a.ts"), "../src/a.ts");
        assert_eq!(relative("/p", "/p/src/a.ts"), "src/a.ts");
        assert_eq!(relative("/p/", "/q/a.ts"), "../q/a.ts");
    }
}
