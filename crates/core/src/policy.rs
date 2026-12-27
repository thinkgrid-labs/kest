//! The mandatory policy: which compiler flags are locked, which rule each finding breaks, and the verdict.

use std::collections::BTreeSet;

use crate::backend::{Analysis, BackendError, BackendIdentity, Check, Coverage, Finding, FindingKind, keep_first};
use crate::diagnostic::{Diagnostic, Severity};
use crate::digest::sha256_list;
use crate::exceptions::{Acceptances, Ledger};
use crate::rule::Rule;

/// Version of the rule set, in every machine-readable report. Raise it when a rule or locked flag changes.
pub const VERSION: &str = "0.9";

/// A compiler flag the policy controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(missing_docs, reason = "each variant is the tsconfig option of the same name")]
pub enum CompilerFlag {
    AllowUnreachableCode,
    AlwaysStrict,
    CheckJs,
    NoCheck,
    NoFallthroughCasesInSwitch,
    NoImplicitAny,
    NoImplicitReturns,
    NoImplicitThis,
    NoUncheckedIndexedAccess,
    Strict,
    StrictBindCallApply,
    StrictBuiltinIteratorReturn,
    StrictFunctionTypes,
    StrictNullChecks,
    StrictPropertyInitialization,
    UseUnknownInCatchVariables,
}

/// A flag and the value the policy forces it to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LockedFlag {
    /// The flag.
    pub flag: CompilerFlag,
    /// Its name in `tsconfig.json`.
    pub name: &'static str,
    /// The required value.
    pub required: bool,
}

const fn lock(flag: CompilerFlag, name: &'static str, required: bool) -> LockedFlag {
    LockedFlag { flag, name, required }
}

/// Every locked flag. Flags not listed are the project's to choose.
pub const LOCKED_FLAGS: &[LockedFlag] = &[
    lock(CompilerFlag::AllowUnreachableCode, "allowUnreachableCode", false),
    lock(CompilerFlag::AlwaysStrict, "alwaysStrict", true),
    // Only matters with `allowJs`: without it, renaming a file to `.js` would skip type checking.
    lock(CompilerFlag::CheckJs, "checkJs", true),
    lock(CompilerFlag::NoCheck, "noCheck", false),
    lock(CompilerFlag::NoFallthroughCasesInSwitch, "noFallthroughCasesInSwitch", true),
    lock(CompilerFlag::NoImplicitAny, "noImplicitAny", true),
    lock(CompilerFlag::NoImplicitReturns, "noImplicitReturns", true),
    lock(CompilerFlag::NoImplicitThis, "noImplicitThis", true),
    // Without it `items[i]` has no `undefined` in its type, which is a hole in null safety.
    lock(CompilerFlag::NoUncheckedIndexedAccess, "noUncheckedIndexedAccess", true),
    lock(CompilerFlag::Strict, "strict", true),
    lock(CompilerFlag::StrictBindCallApply, "strictBindCallApply", true),
    lock(CompilerFlag::StrictBuiltinIteratorReturn, "strictBuiltinIteratorReturn", true),
    lock(CompilerFlag::StrictFunctionTypes, "strictFunctionTypes", true),
    lock(CompilerFlag::StrictNullChecks, "strictNullChecks", true),
    lock(CompilerFlag::StrictPropertyInitialization, "strictPropertyInitialization", true),
    lock(CompilerFlag::UseUnknownInCatchVariables, "useUnknownInCatchVariables", true),
];

/// Identifies the built-in policy: the rules, the locked flags, and the compiler that applies them.
///
/// It shows which policy a report claims to come from. It proves nothing by itself: whoever controls the program that
/// prints it can print anything.
#[must_use]
pub fn fingerprint(backend: &BackendIdentity) -> String {
    let mut parts = vec![VERSION.to_owned()];
    parts.extend([backend.name, backend.version, backend.typescript_version, &backend.rules].map(str::to_owned));
    for rule in Rule::ALL {
        parts.push(format!("{} {} {:?} {:?}", rule.code(), rule.name(), rule.severity(), rule.acceptance()));
    }
    for lock in LOCKED_FLAGS {
        parts.push(format!("{}={}", lock.name, lock.required));
    }
    sha256_list(parts.iter().map(String::as_str))
}

/// Proof that a project passed. Only [`evaluate`] makes one, so output cannot be requested for unverified code.
#[derive(Debug)]
pub struct EmitApproval(());

/// Proof that every project of a run passed. Only [`conclude`] makes one, so nothing is written for a run that failed
/// in part.
#[derive(Debug)]
pub struct CommitApproval(());

/// The policy's decision on a project.
#[derive(Debug)]
pub enum Verdict {
    /// Every mandatory check ran and no error stands.
    Passed(EmitApproval),
    /// At least one error stands.
    Failed,
}

/// Applies the policy to what a backend found in one project.
///
/// # Errors
/// When no error stands but a mandatory check did not finish or findings were dropped: silence is not success.
pub fn evaluate(analysis: &Analysis, ledger: &Ledger) -> Result<Verdict, BackendError> {
    let (standing, _) = ledger.apply(diagnose_all(&analysis.findings));
    if has_errors(&standing) {
        return Ok(Verdict::Failed);
    }
    require_complete(&analysis.coverage)?;
    Ok(Verdict::Passed(EmitApproval(())))
}

/// The result of one project, as the final decision needs it.
#[derive(Clone, Debug)]
pub struct ProjectResult {
    /// What was found.
    pub analysis: Analysis,
    /// Whether the project passed on its own.
    pub passed: bool,
}

/// The decision on a whole run.
#[derive(Debug)]
pub struct Conclusion {
    /// Errors and warnings that stand.
    pub diagnostics: Vec<Diagnostic>,
    /// Every exception and baseline entry, with what it accepted.
    pub accepted: Acceptances,
    /// Whether every check ran on every project and nothing found was dropped. If not, more violations can exist.
    pub complete: bool,
    /// Present only when everything passed.
    pub approval: Option<CommitApproval>,
}

/// Applies the policy to all projects of a run together.
///
/// Exceptions are counted over the whole run, so a file that two projects share uses its entry once. `extra` holds
/// problems found outside the compiler. `complete` tells whether every project was analyzed; entries are only called
/// unused if so.
///
/// # Errors
/// As [`evaluate`], when no source file was analyzed in any project, or when a project's own verdict contradicts the
/// whole.
pub fn conclude(
    projects: &[ProjectResult],
    extra: Vec<Diagnostic>,
    ledger: &Ledger,
    complete: bool,
) -> Result<Conclusion, BackendError> {
    let findings: BTreeSet<&Finding> = projects.iter().flat_map(|project| &project.analysis.findings).collect();
    let mut diagnostics = diagnose_all(findings);
    diagnostics.extend(extra);
    let (mut standing, accepted) = ledger.apply(diagnostics);
    let checked = |project: &ProjectResult| missing_checks(&project.analysis.coverage).is_empty();
    let truncated = projects.iter().any(|project| project.analysis.coverage.truncated);
    let all_checked = complete && !truncated && projects.iter().all(checked);
    if all_checked {
        standing.extend(accepted.unused());
    }
    standing.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
    standing.dedup();
    if has_errors(&standing) {
        return Ok(Conclusion { diagnostics: standing, accepted, complete: all_checked, approval: None });
    }
    for project in projects {
        require_complete(&project.analysis.coverage)?;
    }
    // One project of several can have nothing but a `package.json`. The number of files of each is in the report.
    if projects.iter().all(|project| project.analysis.coverage.project_files.is_empty()) {
        return Err(BackendError::Failed("there are no source files to verify".to_owned()));
    }
    if !complete || projects.iter().any(|project| !project.passed) {
        return Err(BackendError::Failed("a project did not pass, but no error was reported for it".to_owned()));
    }
    Ok(Conclusion { diagnostics: standing, accepted, complete: all_checked, approval: Some(CommitApproval(())) })
}

fn has_errors(diagnostics: &[Diagnostic]) -> bool {
    diagnostics.iter().any(|diagnostic| diagnostic.severity == Severity::Error)
}

fn missing_checks(coverage: &Coverage) -> Vec<Check> {
    Check::ALL.into_iter().filter(|check| !coverage.completed.contains(check)).collect()
}

fn require_complete(coverage: &Coverage) -> Result<(), BackendError> {
    let missing = missing_checks(coverage);
    if let Some(place) = coverage.unfinished.first() {
        return Err(BackendError::LimitExceeded(place.clone()));
    }
    if !missing.is_empty() {
        return Err(BackendError::Incomplete(missing));
    }
    if coverage.truncated {
        return Err(BackendError::LimitExceeded("too many findings to report them all".to_owned()));
    }
    Ok(())
}

/// The diagnostics of `findings`, in report order and without repeats.
#[must_use]
pub fn diagnose_all<'a>(findings: impl IntoIterator<Item = &'a Finding>) -> Vec<Diagnostic> {
    let mut diagnostics: Vec<Diagnostic> = findings.into_iter().map(diagnose).collect();
    diagnostics.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
    // One place can be reported by two rules, or in two projects that see different versions of a package. All of what
    // was seen counts, and a promise of unknown origin stays one.
    diagnostics.dedup_by(|next, kept| {
        // What is said about a promise in a variable depends on the first way it can be lost, which other types can
        // change. It stays one promise.
        let is_same_promise =
            next.code == Rule::UnguardedPromise.code() && (next.code, &next.location) == (kept.code, &kept.location);
        let same = is_same_promise || next.sort_key() == kept.sort_key() && next.compiler_code == kept.compiler_code;
        if same && next.related != kept.related {
            kept.related.append(&mut next.related);
            kept.more_related = keep_first(&mut kept.related).max(kept.more_related).max(next.more_related);
        }
        if same && next.promises_from != kept.promises_from {
            if next.promises_from.is_empty() || kept.promises_from.is_empty() {
                kept.promises_from.clear();
            } else {
                kept.promises_from.append(&mut next.promises_from);
                kept.promises_from.sort();
                kept.promises_from.dedup();
            }
        }
        same
    });
    diagnostics
}

fn diagnose(finding: &Finding) -> Diagnostic {
    let (rule, compiler_code) = match finding.kind {
        FindingKind::ExplicitAny => (Rule::ExplicitAny, None),
        FindingKind::UnsafeAny => (Rule::UnsafeAny, None),
        FindingKind::NonNullAssertion => (Rule::NonNullAssertion, None),
        FindingKind::DefiniteAssignment => (Rule::DefiniteAssignment, None),
        FindingKind::UncheckedAssertion => (Rule::UncheckedAssertion, None),
        FindingKind::LineSuppression => (Rule::LineSuppression, None),
        FindingKind::FileSuppression => (Rule::FileSuppression, None),
        FindingKind::UnhandledPromise => (Rule::UnhandledPromise, None),
        FindingKind::MisusedPromise => (Rule::MisusedPromise, None),
        FindingKind::UnguardedPromise => (Rule::UnguardedPromise, None),
        FindingKind::EscapingPromise => (Rule::EscapingPromise, None),
        FindingKind::ShellInjection => (Rule::ShellInjection, None),
        FindingKind::UnverifiedTls => (Rule::UnverifiedTls, None),
        FindingKind::WeakenedSetting => (Rule::WeakenedSetting, None),
        FindingKind::IgnoredSetting => (Rule::IgnoredSetting, None),
        FindingKind::UnsupportedProject => (Rule::UnsupportedProject, None),
        FindingKind::TypeTest => (Rule::TypeTest, None),
        FindingKind::Compiler(code) => (compiler_rule(code), Some(code)),
    };
    let diagnostic =
        Diagnostic::new(rule, finding.message.clone(), finding.location.clone(), compiler_code, &finding.context)
            .caused_by(&finding.origin);
    Diagnostic {
        promises_from: finding.promises_from.clone(),
        unresolved: finding.unresolved,
        related: finding.related.clone(),
        more_related: finding.more_related,
        ..diagnostic
    }
}

/// The rule a TypeScript error code belongs to. TypeScript keeps its codes stable across releases.
#[must_use]
pub fn compiler_rule(code: u32) -> Rule {
    match code {
        7027 => Rule::UnreachableCode,
        7029 => Rule::Fallthrough,
        2355 | 2366 | 2378 | 7030 => Rule::ReturnPath,
        2454 | 2531..=2533 | 2564 | 2565 | 2721..=2723 | 2817 | 18047..=18049 => Rule::NullSafety,
        2602 | 2683 | 7005..=7026 | 7031..=7034 | 7039 | 7052 | 7053 | 7055 | 7057 | 7062 => Rule::ImplicitAny,
        _ => Rule::CompilerError,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::LibraryFunction;
    use crate::diagnostic::{LineIndex, Related, Role};

    fn analysis(kinds: &[FindingKind]) -> Analysis {
        let findings = kinds.iter().map(|&kind| Finding::project(kind, "m")).collect();
        let completed = Check::ALL.into_iter().collect();
        let coverage = Coverage { completed, project_files: vec!["/a.ts".into()], ..Coverage::default() };
        Analysis { findings, coverage, expected_errors: vec![] }
    }

    fn judge(analysis: &Analysis) -> Result<bool, BackendError> {
        evaluate(analysis, &Ledger::default()).map(|verdict| matches!(verdict, Verdict::Passed(_)))
    }

    #[test]
    fn clean_and_complete_passes() {
        assert_eq!(judge(&analysis(&[])), Ok(true));
        assert_eq!(judge(&analysis(&[FindingKind::WeakenedSetting])), Ok(true));
        assert_eq!(judge(&analysis(&[FindingKind::ExplicitAny])), Ok(false));
    }

    /// Every way in which an analysis can be incomplete.
    fn incomplete() -> Vec<Analysis> {
        let mut cases: Vec<Analysis> = Check::ALL
            .into_iter()
            .map(|check| {
                let mut analysis = analysis(&[]);
                analysis.coverage.completed.remove(&check);
                analysis
            })
            .collect();
        let mut truncated = analysis(&[]);
        truncated.coverage.truncated = true;
        cases.push(truncated);
        let mut unfinished = analysis(&[]);
        unfinished.coverage.unfinished = vec!["`big` at a.ts:1".to_owned()];
        cases.push(unfinished);
        cases
    }

    #[test]
    fn incomplete_is_an_error_not_a_pass() {
        for mut analysis in incomplete() {
            assert!(judge(&analysis).is_err());
            // A warning does not excuse it, and an error is still reported.
            analysis.findings = vec![Finding::project(FindingKind::WeakenedSetting, "m")];
            assert!(judge(&analysis).is_err());
            analysis.findings = vec![Finding::project(FindingKind::Compiler(1005), "m")];
            assert_eq!(judge(&analysis), Ok(false));
        }
    }

    #[test]
    fn a_run_is_approved_only_when_every_project_passed() {
        let good = ProjectResult { analysis: analysis(&[]), passed: true };
        let bad = ProjectResult { analysis: analysis(&[FindingKind::ExplicitAny]), passed: false };
        let approved = |projects: &[ProjectResult], extra, complete| {
            conclude(projects, extra, &Ledger::default(), complete).map(|conclusion| conclusion.approval.is_some())
        };
        assert_eq!(approved(&[good.clone(), good.clone()], vec![], true), Ok(true));
        assert_eq!(approved(&[good.clone(), bad], vec![], true), Ok(false));
        let problem = Diagnostic::new(Rule::ExpiredException, "m".into(), None, None, "");
        assert_eq!(approved(std::slice::from_ref(&good), vec![problem], true), Ok(false));

        // Nothing to blame, but no pass either.
        assert!(approved(&[], vec![], true).is_err());
        let mut empty = good.clone();
        empty.analysis.coverage.project_files.clear();
        assert!(approved(std::slice::from_ref(&empty), vec![], true).is_err());
        assert_eq!(approved(&[good.clone(), empty], vec![], true), Ok(true));
        assert!(approved(std::slice::from_ref(&good), vec![], false).is_err());
        assert!(approved(&[good.clone(), ProjectResult { passed: false, ..good.clone() }], vec![], true).is_err());
        for analysis in incomplete() {
            assert!(approved(&[good.clone(), ProjectResult { analysis, passed: true }], vec![], true).is_err());
        }
    }

    #[test]
    fn a_promise_seen_twice_keeps_everything_that_was_seen() {
        let function = |name: &str, version: &str| LibraryFunction {
            package: "lib".into(),
            version: version.into(),
            function: name.into(),
            options: vec![],
        };
        let place = LineIndex::new("f()").location("a.ts", 0, 3);
        let seen = |from: &[&LibraryFunction]| {
            let finding = Finding::at(FindingKind::UnhandledPromise, "m", place.clone(), String::new());
            Finding { promises_from: from.iter().copied().cloned().collect(), ..finding }
        };
        let (one, two) = (function("f", "1.0.0"), function("f", "2.0.0"));
        for (findings, expected) in [
            ([seen(&[&one]), seen(&[&one])], vec![one.clone()]),
            // In two projects with different versions: both have to be approved.
            ([seen(&[&two]), seen(&[&one])], vec![one.clone(), two.clone()]),
            // One of them is about more than the known function.
            ([seen(&[&one]), seen(&[])], vec![]),
            ([seen(&[]), seen(&[&one])], vec![]),
        ] {
            let diagnostics = diagnose_all(&findings);
            assert!(matches!(&diagnostics[..], [only] if only.promises_from == expected), "{diagnostics:?}");
        }
    }

    #[test]
    fn one_operation_with_two_causes_is_two_reports() {
        let place = LineIndex::new("run(x)").location("/a.ts", 0, 6);
        let seen = |origin: &str| Finding {
            origin: origin.into(),
            ..Finding::at(FindingKind::ShellInjection, "m", place.clone(), "line".into())
        };
        let count = |findings: &[Finding]| diagnose_all(findings).len();
        assert_eq!(count(&[seen("one"), seen("one")]), 1);
        assert_eq!(count(&[seen("one"), seen("two"), seen("one")]), 2);
    }

    #[test]
    fn where_input_comes_from_is_kept_before_where_it_passes() {
        let index = LineIndex::new("abcdefgh");
        let at = |offset: usize, role| Related { location: index.location("/a.ts", offset, offset), role };
        let mut related: Vec<Related> = (0..6).map(|offset| at(offset, Role::PassesHere)).collect();
        related.push(at(7, Role::ComesFromHere));
        assert_eq!(keep_first(&mut related), 3);
        assert!(related.is_sorted());
        assert_eq!(related.last(), Some(&at(7, Role::ComesFromHere)));
    }

    #[test]
    fn a_promise_that_two_projects_see_is_one_report() {
        let text = "const p = load();\nawait a;\nreturn;\nawait b;\nawait c;\nawait d;\n";
        let index = LineIndex::new(text);
        let seen = |offsets: &[usize], message: &str| {
            let place =
                |&offset: &usize| Related { location: index.location("/a.ts", offset, offset), role: Role::WaitsHere };
            Finding {
                location: Some(index.location("/a.ts", 6, 7)),
                ..Finding::project(FindingKind::UnguardedPromise, message)
            }
            .with_related(offsets.iter().map(place).collect())
        };
        // Types that differ can make another place the first one, and so another message.
        let diagnostics = diagnose_all(&[seen(&[27, 35], "one"), seen(&[18, 27], "two")]);
        let [only] = &diagnostics[..] else { unreachable!("{diagnostics:?}") };
        let lines: Vec<usize> = only.related.iter().map(|related| related.location.start.line).collect();
        assert_eq!((lines, only.more_related), (vec![2, 3, 4], 0));
        // No more places than one project may name.
        let diagnostics = diagnose_all(&[seen(&[18, 27, 35], "one"), seen(&[35, 44, 53], "one")]);
        let [only] = &diagnostics[..] else { unreachable!("{diagnostics:?}") };
        assert_eq!((only.related.len(), only.more_related), (4, 1));
    }

    #[test]
    fn the_fingerprint_depends_on_the_compiler_and_its_rules() {
        let identity = BackendIdentity { name: "b", version: "1", typescript_version: "7", rules: "r".into() };
        let original = fingerprint(&identity);
        assert_eq!(original, fingerprint(&identity.clone()));
        assert_ne!(original, fingerprint(&BackendIdentity { version: "2", ..identity.clone() }));
        assert_ne!(original, fingerprint(&BackendIdentity { rules: "s".into(), ..identity }));
    }

    #[test]
    fn compiler_codes_map_to_specific_rules() {
        for (code, rule) in [
            (7006, Rule::ImplicitAny),
            (18048, Rule::NullSafety),
            (7027, Rule::UnreachableCode),
            (7029, Rule::Fallthrough),
            (7030, Rule::ReturnPath),
            (2322, Rule::CompilerError),
        ] {
            assert_eq!(compiler_rule(code), rule, "TS{code}");
        }
    }
}
