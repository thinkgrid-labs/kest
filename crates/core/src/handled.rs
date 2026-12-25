//! Functions of installed packages that handle the failure of the promise they return.
//!
//! Some libraries catch the failure themselves and return a promise only to tell when they are done. The type system
//! cannot tell such a promise from one whose failure is lost. An owner who has read the library can, and says so in the
//! exceptions file: one function of one package, in the versions that were read.
//!
//! Options can make a function fail after all, as `throwOnError` does, so an entry also names the options that were read
//! and found harmless. A call that sets another one stands.
//!
//! An entry accepts a finding only when every promise in it comes from an approved function. It never accepts anything
//! but a promise nobody waits for: a promise used as a condition is a mistake whoever returned it.

use serde::{Deserialize, Serialize};

use crate::backend::LibraryFunction;
use crate::diagnostic::{Diagnostic, Location};
use crate::exceptions::{EXCEPTIONS_FILE, Terms};
use crate::rule::Rule;

/// A function approved to be called without handling the promise it returns.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandledPromise {
    /// Name of the package.
    pub package: String,
    /// The approved version, or the leading numbers that all approved versions share.
    pub version: String,
    /// The function, behind the class or interface that declares it, as in `QueryClient.refetchQueries`.
    pub function: String,
    /// The options that calls may set. Whatever value they have, the function must handle its failure.
    pub options: Vec<String>,
    /// Why, by whom and until when.
    pub terms: Terms,
}

impl HandledPromise {
    /// What makes the entry anything but one function of one package, if anything.
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        if !is_package(&self.package) {
            return Err("`package` must be the exact name of one installed package");
        }
        if !is_version(&self.version) {
            return Err("`version` must be a version such as `5`, `5.90` or `5.90.1`; below 1.0 it must name the \
                        minor version, as in `0.45`");
        }
        let is_name =
            |part: &str| !part.is_empty() && part.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '$'));
        if !self.function.split('.').all(is_name) {
            return Err("`function` must be copied from `promisesFrom` in the violation's JSON report");
        }
        // `{ __proto__: options }` sets every option there is.
        if !self.options.iter().all(|option| is_name(option) && option != "__proto__") {
            return Err("`options` must hold names of options, as in `promisesFrom` in the violation's JSON report");
        }
        Ok(())
    }

    /// Whether the entry is about `function`, in whatever version.
    fn names(&self, function: &LibraryFunction) -> bool {
        self.package == function.package && self.function == function.function
    }

    fn allows(&self, options: &[String]) -> bool {
        options.iter().all(|option| self.options.contains(option))
    }

    /// Whether everything `other` approves is approved by this entry.
    pub(crate) fn contains(&self, other: &Self) -> bool {
        self.package == other.package
            && self.function == other.function
            && covers(&self.version, &other.version)
            && self.allows(&other.options)
            && self.terms.expires >= other.terms.expires
    }

    /// Whether both entries could apply to the same call.
    pub(crate) fn overlaps(&self, other: &Self) -> bool {
        self.package == other.package
            && self.function == other.function
            && (covers(&self.version, &other.version) || covers(&other.version, &self.version))
    }
}

/// An exact npm package name: `name` or `@scope/name`.
fn is_package(name: &str) -> bool {
    let is_part = |part: &str| {
        !part.is_empty()
            && !part.starts_with('.')
            && part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~'))
    };
    match name.strip_prefix('@') {
        Some(scoped) => scoped.split_once('/').is_some_and(|(scope, name)| is_part(scope) && is_part(name)),
        None => is_part(name),
    }
}

/// One to three numbers, and after three of them a pre-release or build tag. `0` alone would span releases that npm
/// treats as incompatible with each other.
fn is_version(version: &str) -> bool {
    let (numbers, tag) = match version.find(['-', '+']) {
        Some(at) => version.split_at(at),
        None => (version, ""),
    };
    let is_number = |part: &str| {
        !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()) && (part == "0" || !part.starts_with('0'))
    };
    let parts = numbers.split('.').count();
    let tagged = !tag.is_empty();
    numbers.split('.').all(is_number)
        && numbers != "0"
        && (if tagged { parts == 3 } else { parts <= 3 })
        && (!tagged || tag.len() > 1)
        && tag.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '+' | '.'))
}

/// Whether `approved` includes `version`. A version with a tag, such as a pre-release, has to be named exactly.
fn covers(approved: &str, version: &str) -> bool {
    approved == version
        || (!version.contains(['-', '+']) && version.strip_prefix(approved).is_some_and(|rest| rest.starts_with('.')))
}

/// An approved function and the violations it accepted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AcceptedFunction {
    /// Name of the package.
    pub package: String,
    /// The approved version, as written in the entry.
    pub version: String,
    /// The function.
    pub function: String,
    /// The options that calls may set.
    pub options: Vec<String>,
    /// Where its promises were left alone.
    pub locations: Vec<Location>,
    /// Why, by whom and until when.
    #[serde(flatten)]
    pub terms: Terms,
    /// Why the entry did not accept a call of its function.
    #[serde(skip)]
    refused: Option<String>,
}

impl AcceptedFunction {
    pub(crate) fn none(entry: &HandledPromise) -> Self {
        let HandledPromise { package, version, function, options, terms } = entry.clone();
        Self { package, version, function, options, locations: Vec::new(), terms, refused: None }
    }

    /// The problem with an entry that nothing needs.
    #[must_use]
    pub fn unused(&self) -> Option<Diagnostic> {
        if !self.locations.is_empty() {
            return None;
        }
        let (package, version, function) = (&self.package, &self.version, &self.function);
        let entry = format!("`{EXCEPTIONS_FILE}`: `{function}` of {package} {version}");
        let why = self.refused.as_deref().unwrap_or("no violation needs it");
        let message = format!("{entry} is approved, but {why}");
        Some(Diagnostic::new(Rule::UnusedException, message, None, None, ""))
    }
}

/// Accepts `diagnostic` if every promise in it comes from a function in `entries`, and notes that in `accepted`, which
/// has one element for each entry.
pub(crate) fn accept(entries: &[HandledPromise], accepted: &mut [AcceptedFunction], diagnostic: &Diagnostic) -> bool {
    let is_promise_rule = [Rule::UnhandledPromise, Rule::MisusedPromise, Rule::UnguardedPromise]
        .iter()
        .any(|rule| rule.code() == diagnostic.code);
    let Some(location) = diagnostic.location.as_ref().filter(|_| is_promise_rule) else { return false };
    let mut used = Vec::new();
    let mut all = !diagnostic.promises_from.is_empty();
    for function in &diagnostic.promises_from {
        let mut is_accepted = false;
        for (index, entry) in entries.iter().enumerate().filter(|(_, entry)| entry.names(function)) {
            let refused = if !covers(&entry.version, &function.version) {
                format!("version {} is installed", function.version)
            } else if let Some(option) = function.options.iter().find(|option| !entry.options.contains(option)) {
                format!("a call sets `{option}`, which is not in its `options`")
            } else {
                is_accepted = true;
                used.push(index);
                continue;
            };
            if let Some(entry) = accepted.get_mut(index) {
                entry.refused.get_or_insert(refused);
            }
        }
        all &= is_accepted;
    }
    if all {
        for index in used {
            if let Some(entry) = accepted.get_mut(index)
                && entry.locations.last() != Some(location)
            {
                entry.locations.push(location.clone());
            }
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_names_one_function_of_one_package() {
        let with = |package: &str, version: &str, function: &str, options: &[&str]| {
            let terms = Terms { reason: String::new(), owner: String::new(), expires: crate::Date::today() };
            let (package, version, function) = (package.to_owned(), version.to_owned(), function.to_owned());
            let options = options.iter().copied().map(str::to_owned).collect();
            HandledPromise { package, version, function, options, terms }.validate().is_ok()
        };
        let entry = |package: &str, version: &str, function: &str| with(package, version, function, &[]);
        for package in ["a", "@tanstack/query-core", "lodash.debounce", "JSONStream"] {
            assert!(entry(package, "5", "f"), "{package}");
        }
        for package in
            ["", "*", "@tanstack/*", "@tanstack", "@/a", "@a/", "a/b", "@a/b/c", "../a", "./a", "a b", "C:\\a"]
        {
            assert!(!entry(package, "5", "f"), "{package}");
        }
        for version in ["5", "5.90", "5.90.1", "0.45", "0.0.3", "6.0.0-rc.1", "1.2.3+build.5"] {
            assert!(entry("a", version, "f"), "{version}");
        }
        for version in
            ["", "*", "0", "5.x", "^5", ">=5", "5.", ".5", "5 ", "05", "1.2.3.4", "5-rc", "5.0.0-", "5.0.0-*", "latest"]
        {
            assert!(!entry("a", version, "f"), "{version}");
        }
        for function in ["f", "Client.refetch", "$f._g", "größe"] {
            assert!(entry("a", "5", function), "{function}");
        }
        for function in ["", "*", "Client.*", "Client.", ".f", "f()", "a b", "#f", "Client[f]"] {
            assert!(!entry("a", "5", function), "{function}");
        }
        assert!(with("a", "5", "f", &["queryKey", "$replace"]));
        for option in ["", "*", "a.b", "a b", "__proto__"] {
            assert!(!with("a", "5", "f", &["queryKey", option]), "{option}");
        }
    }

    #[test]
    fn an_approved_version_includes_its_releases_only() {
        for (approved, version) in [("5", "5.90.1"), ("5.9", "5.9.1"), ("5.9.1", "5.9.1"), ("6.0.0-rc.1", "6.0.0-rc.1")]
        {
            assert!(covers(approved, version), "{approved} {version}");
        }
        for (approved, version) in
            [("5", "50.0.0"), ("5.9", "5.90.1"), ("5", "6.0.0"), ("5.9.1", "5.9"), ("6", "6.0.0-rc.1"), ("5", "")]
        {
            assert!(!covers(approved, version), "{approved} {version}");
        }
    }

    #[test]
    fn only_promise_rules_can_be_accepted() {
        let function =
            LibraryFunction { package: "a".into(), version: "5.1.0".into(), function: "f".into(), options: vec![] };
        let terms = Terms { reason: String::new(), owner: String::new(), expires: crate::Date::today() };
        let entry =
            HandledPromise { package: "a".into(), version: "5".into(), function: "f".into(), options: vec![], terms };
        let location = crate::LineIndex::new("f()").location("a.ts", 0, 3);
        for rule in Rule::ALL {
            let diagnostic = Diagnostic::new(rule, String::new(), Some(location.clone()), None, "");
            let diagnostic = Diagnostic { promises_from: vec![function.clone()], ..diagnostic };
            let mut accepted = [AcceptedFunction::none(&entry)];
            let expected = matches!(rule, Rule::UnhandledPromise | Rule::MisusedPromise | Rule::UnguardedPromise);
            assert_eq!(accept(std::slice::from_ref(&entry), &mut accepted, &diagnostic), expected, "{}", rule.code());
            assert_eq!(accepted.iter().all(|entry| entry.unused().is_none()), expected, "{}", rule.code());
        }
    }
}
