//! The mandatory policy: which compiler flags are locked, which rule each finding breaks, and the verdict.

use std::collections::BTreeSet;

use crate::backend::{Analysis, BackendIdentity, Cause, Check, Finding, FindingKind, Gap, MAX_FINDINGS, keep_first};
use crate::diagnostic::{Diagnostic, Severity};
use crate::digest::sha256_list;
use crate::exceptions::{Acceptances, Ledger};
use crate::report::Incomplete;
use crate::rule::Rule;

/// Version of the rule set, in every machine-readable report. Raise it when a rule or locked flag changes. Ends in `-dev`
/// until the rules of the next release are final, and the release workflow refuses it until then.
pub const VERSION: &str = "0.13-dev";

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
    /// Every mandatory check ran and at least one error stands.
    Failed,
    /// A mandatory check did not finish, or findings were dropped. What was found stands, and more can exist.
    Incomplete,
}

/// Applies the policy to what a backend found in one project.
///
/// A missing check comes before any error: a project that was checked in part has no verdict.
#[must_use]
pub fn evaluate(analysis: &Analysis, ledger: &Ledger) -> Verdict {
    if !gaps(analysis).is_empty() {
        return Verdict::Incomplete;
    }
    let (standing, _) = ledger.apply(diagnose_all(&analysis.findings));
    if has_errors(&standing) { Verdict::Failed } else { Verdict::Passed(EmitApproval(())) }
}

/// The result of one project, as the final decision needs it.
#[derive(Clone, Debug)]
pub struct ProjectResult {
    /// Its config file, as reported.
    pub config: String,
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
    /// What is missing from the analysis. If there is anything, more violations can exist and there is no verdict.
    pub incomplete: Vec<Incomplete>,
    /// Present only when nothing is missing and no error stands.
    pub approval: Option<CommitApproval>,
}

/// Applies the policy to all projects of a run together.
///
/// Exceptions are counted over the whole run, so a file that two projects share uses its entry once. `extra` holds
/// problems found outside the compiler, and `missing` what could not be analyzed at all. Entries are only called unused
/// if nothing is missing.
#[must_use]
pub fn conclude(
    projects: &[ProjectResult],
    extra: Vec<Diagnostic>,
    ledger: &Ledger,
    missing: Vec<Incomplete>,
) -> Conclusion {
    let findings: BTreeSet<&Finding> = projects.iter().flat_map(|project| &project.analysis.findings).collect();
    let mut diagnostics = diagnose_all(findings);
    diagnostics.extend(extra);
    let (mut standing, accepted) = ledger.apply(diagnostics);
    let mut incomplete = missing;
    incomplete.extend(incomplete_projects(projects));
    // The cause before what follows from it.
    incomplete.sort_by_key(|one| one.gap.cause == Cause::Blocked);
    // One project of several can have nothing but a `package.json`. The number of files of each is in the report.
    if incomplete.is_empty() && projects.iter().all(|project| project.analysis.coverage.project_files.is_empty()) {
        let cause = if has_errors(&standing) { Cause::Errors } else { Cause::Failed };
        let gap = Gap::new(Check::ALL, cause, "there are no source files to verify");
        incomplete.push(Incomplete { project: None, gap });
    }
    if incomplete.is_empty() {
        standing.extend(accepted.unused());
    }
    in_report_order(&mut standing);
    standing.dedup();
    let failed = has_errors(&standing);
    if !failed && incomplete.is_empty() {
        let unexplained = projects.iter().filter(|project| !project.passed).map(|project| Incomplete {
            project: Some(project.config.clone()),
            gap: Gap::new([], Cause::Failed, "the project did not pass, but no error was reported for it"),
        });
        incomplete.extend(unexplained);
    }
    let approval = (!failed && incomplete.is_empty()).then_some(CommitApproval(()));
    Conclusion { diagnostics: standing, accepted, incomplete, approval }
}

fn has_errors(diagnostics: &[Diagnostic]) -> bool {
    diagnostics.iter().any(|diagnostic| diagnostic.severity == Severity::Error)
}

/// What is missing from the analysis of `projects`, in their order.
#[must_use]
pub fn incomplete_projects(projects: &[ProjectResult]) -> Vec<Incomplete> {
    let missing = |project: &ProjectResult| {
        let config = project.config.clone();
        gaps(&project.analysis).into_iter().map(move |gap| Incomplete { project: Some(config.clone()), gap })
    };
    projects.iter().flat_map(missing).collect()
}

/// What `analysis` lacks for a verdict. A check has to say that it finished: silence is not success.
fn gaps(analysis: &Analysis) -> Vec<Gap> {
    let coverage = &analysis.coverage;
    let mut gaps = coverage.unfinished.clone();
    let explained: BTreeSet<Check> = gaps.iter().flat_map(|gap| &gap.checks).copied().collect();
    let silent: BTreeSet<Check> = coverage.missing().difference(&explained).copied().collect();
    if !silent.is_empty() {
        gaps.push(Gap::new(silent, Cause::Failed, "the compiler did not say that it finished this"));
    }
    if coverage.truncated {
        // Nothing is said about security if that check did not run to the end. The gap for it says so.
        let security = if analysis.findings.len() >= MAX_FINDINGS
            && analysis.findings.iter().all(|finding| finding.kind.is_security())
        {
            ". It has findings of the security rules only, and there can be more of those too"
        } else if coverage.completed.contains(&Check::Security) && !explained.contains(&Check::Security) {
            ". Everything that the security rules found is in it"
        } else {
            ""
        };
        let reason =
            format!("there are more than {MAX_FINDINGS} findings, and the rest is not in the report{security}");
        gaps.push(Gap::new([], Cause::Limit, reason));
    }
    gaps
}

/// The diagnostics of `findings`, in report order and without repeats.
#[must_use]
pub fn diagnose_all<'a>(findings: impl IntoIterator<Item = &'a Finding>) -> Vec<Diagnostic> {
    merged(findings.into_iter().map(diagnose).collect())
}

/// Not generic, so that the program has it once.
fn in_report_order(diagnostics: &mut [Diagnostic]) {
    diagnostics.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
}

fn merged(mut diagnostics: Vec<Diagnostic>) -> Vec<Diagnostic> {
    in_report_order(&mut diagnostics);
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
        Diagnostic::new(rule, finding.message.clone(), finding.location.clone(), compiler_code, &finding.context);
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
    use crate::backend::{BackendError, Coverage, LibraryFunction, keep_most_important};
    use crate::diagnostic::{LineIndex, Related, Role};

    fn analysis(kinds: &[FindingKind]) -> Analysis {
        let findings = kinds.iter().map(|&kind| Finding::project(kind, "m")).collect();
        let completed = Check::ALL.into_iter().collect();
        let coverage = Coverage { completed, project_files: vec!["/a.ts".into()], ..Coverage::default() };
        Analysis { findings, coverage, expected_errors: vec![] }
    }

    fn result(analysis: Analysis, passed: bool) -> ProjectResult {
        ProjectResult { config: "tsconfig.json".into(), analysis, passed }
    }

    /// The exit code that belongs to the verdict.
    fn judge(analysis: &Analysis) -> u8 {
        match evaluate(analysis, &Ledger::default()) {
            Verdict::Passed(_) => 0,
            Verdict::Failed => 1,
            Verdict::Incomplete => 3,
        }
    }

    /// The same for a whole run.
    fn decide(projects: &[ProjectResult], extra: Vec<Diagnostic>, missing: Vec<Incomplete>) -> u8 {
        let conclusion = conclude(projects, extra, &Ledger::default(), missing);
        match (conclusion.incomplete.is_empty(), conclusion.approval.is_some()) {
            (true, true) => 0,
            (true, false) => 1,
            (false, approved) => {
                assert!(!approved, "approved, although something is missing");
                3
            }
        }
    }

    #[test]
    fn clean_and_complete_passes() {
        assert_eq!(judge(&analysis(&[])), 0);
        assert_eq!(judge(&analysis(&[FindingKind::WeakenedSetting])), 0);
        assert_eq!(judge(&analysis(&[FindingKind::ExplicitAny])), 1);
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
        // Even if it claims that it finished.
        unfinished.coverage.unfinished = vec![Gap::new([Check::Behavior], Cause::Limit, "`big` at a.ts:1")];
        cases.push(unfinished);
        cases
    }

    /// Whatever was found, and whichever check is missing.
    #[test]
    fn a_missing_check_comes_before_every_finding() {
        let kinds = [
            FindingKind::WeakenedSetting,
            FindingKind::ExplicitAny,
            FindingKind::Compiler(1005),
            FindingKind::Compiler(2322),
            FindingKind::UnhandledPromise,
            FindingKind::UnguardedPromise,
            FindingKind::ShellInjection,
            FindingKind::UnverifiedTls,
        ];
        for mut analysis in incomplete() {
            assert_eq!(judge(&analysis), 3);
            assert_eq!(decide(&[result(analysis.clone(), true)], vec![], vec![]), 3);
            for kind in kinds {
                analysis.findings = vec![Finding::project(kind, "m")];
                assert_eq!(judge(&analysis), 3, "{kind:?}");
                let conclusion = conclude(&[result(analysis.clone(), false)], vec![], &Ledger::default(), vec![]);
                assert!(conclusion.approval.is_none() && !conclusion.incomplete.is_empty(), "{kind:?}");
                assert_eq!(conclusion.diagnostics.len(), 1, "{kind:?}: what was found is still reported");
            }
        }
    }

    /// `count` findings of `kind`, one on each line of `file`.
    fn many(kind: FindingKind, file: &str, count: usize) -> impl Iterator<Item = Finding> {
        let text = "\n".repeat(count);
        let index = LineIndex::new(&text);
        let lines: Vec<_> = (0..count).map(|at| index.location(file, at, at)).collect();
        lines.into_iter().map(move |location| Finding::at(kind, "m", location, String::new()))
    }

    /// The reason that is given for the findings that were left out of `findings`, and what is left of them.
    fn cut(findings: Vec<Finding>, change: impl Fn(&mut Coverage)) -> (String, Vec<Finding>) {
        let mut analysis = Analysis { findings, ..analysis(&[]) };
        analysis.coverage.truncated = keep_most_important(&mut analysis.findings);
        change(&mut analysis.coverage);
        assert_eq!(judge(&analysis), 3);
        let reason = gaps(&analysis).pop().map_or_default(|gap| gap.reason);
        (reason, analysis.findings)
    }

    #[test]
    fn security_findings_are_the_last_to_be_left_out() {
        let is_sorted = |findings: &[Finding]| findings.is_sorted_by_key(|one| (one.location.clone(), one.kind));
        let count = |findings: &[Finding]| findings.iter().filter(|one| one.kind.is_security()).count();
        let ordinary = || many(FindingKind::ExplicitAny, "a.ts", MAX_FINDINGS);

        let mut exact: Vec<Finding> = ordinary().collect();
        assert!(!keep_most_important(&mut exact) && exact.len() == MAX_FINDINGS);

        // By file name they would be the first to go. The order in which they were found does not matter.
        let security =
            || many(FindingKind::ShellInjection, "z.ts", 2).chain(many(FindingKind::UnverifiedTls, "z.ts", 1));
        let (reason, kept) = cut(ordinary().chain(security()).collect(), |_| ());
        assert!(reason.ends_with("Everything that the security rules found is in it"), "{reason}");
        assert_eq!((kept.len(), count(&kept)), (MAX_FINDINGS, 3));
        assert!(is_sorted(&kept));
        // Of the others, the first ones by file and position are kept.
        assert!(kept.iter().take(MAX_FINDINGS - 3).eq(ordinary().take(MAX_FINDINGS - 3).collect::<Vec<_>>().iter()));
        assert_eq!(cut(security().chain(ordinary()).collect(), |_| ()).1, kept);

        // More of them than fit.
        let flood = many(FindingKind::UnverifiedTls, "z.ts", MAX_FINDINGS + 1).chain(ordinary()).collect();
        let (reason, kept) = cut(flood, |_| ());
        assert!(reason.ends_with("there can be more of those too"), "{reason}");
        assert_eq!((kept.len(), count(&kept)), (MAX_FINDINGS, MAX_FINDINGS));
        assert!(is_sorted(&kept));
    }

    /// Nothing may read as if the security check had finished.
    #[test]
    fn a_cut_report_does_not_vouch_for_a_security_check_that_did_not_finish() {
        let findings = || many(FindingKind::ExplicitAny, "a.ts", MAX_FINDINGS + 1).collect();
        let skipped = |coverage: &mut Coverage| {
            coverage.completed.remove(&Check::Security);
        };
        let given_up = |coverage: &mut Coverage| {
            coverage.unfinished.push(Gap::new([Check::Security], Cause::Limit, "`a.ts` is too large"));
        };
        for (reason, _) in [cut(findings(), skipped), cut(findings(), given_up)] {
            assert_eq!(reason, "there are more than 50000 findings, and the rest is not in the report");
        }
    }

    #[test]
    fn the_rules_called_security_are_the_ones_with_such_a_code() {
        let kinds = [
            FindingKind::ExplicitAny,
            FindingKind::UnsafeAny,
            FindingKind::NonNullAssertion,
            FindingKind::DefiniteAssignment,
            FindingKind::UncheckedAssertion,
            FindingKind::LineSuppression,
            FindingKind::FileSuppression,
            FindingKind::UnhandledPromise,
            FindingKind::MisusedPromise,
            FindingKind::UnguardedPromise,
            FindingKind::EscapingPromise,
            FindingKind::ShellInjection,
            FindingKind::UnverifiedTls,
            FindingKind::Compiler(2322),
            FindingKind::WeakenedSetting,
            FindingKind::IgnoredSetting,
            FindingKind::UnsupportedProject,
            FindingKind::TypeTest,
        ];
        for kind in kinds {
            let code = diagnose(&Finding::project(kind, "m")).code;
            assert_eq!(kind.is_security(), code.starts_with("SEC"), "{code}");
        }
        let covered: BTreeSet<_> = kinds.iter().map(|&kind| diagnose(&Finding::project(kind, "m")).code).collect();
        let security = Rule::ALL.iter().filter(|rule| rule.code().starts_with("SEC"));
        assert!(security.clone().count() == 2 && security.clone().all(|rule| covered.contains(rule.code())));
    }

    #[test]
    fn every_missing_part_is_named_with_its_project() {
        let mut one = analysis(&[FindingKind::ExplicitAny]);
        one.coverage.completed.remove(&Check::Types);
        one.coverage.completed.remove(&Check::Security);
        one.coverage.unfinished = vec![
            Gap::new([Check::Security], Cause::Limit, "`a.ts` is too large"),
            Gap::new([Check::Security], Cause::Limit, "`b.ts` is too large"),
        ];
        let mut two = analysis(&[]);
        two.coverage.truncated = true;
        let crash = BackendError::Failed("the compiler process ended early".into());
        let lost = Incomplete { project: Some("lost.json".into()), gap: Gap::everything(&crash) };
        let projects = [result(one, false), ProjectResult { config: "two.json".into(), ..result(two, false) }];
        let found: Vec<String> = conclude(&projects, vec![], &Ledger::default(), vec![lost])
            .incomplete
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(
            found,
            [
                "`lost.json`: compiler backend failed: the compiler process ended early",
                "`tsconfig.json`: security: `a.ts` is too large",
                "`tsconfig.json`: security: `b.ts` is too large",
                "`tsconfig.json`: types: the compiler did not say that it finished this",
                "`two.json`: there are more than 50000 findings, and the rest is not in the report. Everything that the \
                 security rules found is in it",
            ]
        );
    }

    #[test]
    fn a_run_is_approved_only_when_every_project_passed() {
        let good = result(analysis(&[]), true);
        let bad = result(analysis(&[FindingKind::ExplicitAny]), false);
        let problem = || vec![Diagnostic::new(Rule::ExpiredException, "m".into(), None, None, "")];
        let lost = || vec![Incomplete { project: None, gap: Gap::new(Check::ALL, Cause::Blocked, "r") }];
        assert_eq!(decide(&[good.clone(), good.clone()], vec![], vec![]), 0);
        assert_eq!(decide(&[good.clone(), bad.clone()], vec![], vec![]), 1);
        assert_eq!(decide(std::slice::from_ref(&good), problem(), vec![]), 1);

        // Nothing to blame, but no pass either.
        assert_eq!(decide(&[], vec![], vec![]), 3);
        let mut empty = good.clone();
        empty.analysis.coverage.project_files.clear();
        assert_eq!(decide(std::slice::from_ref(&empty), vec![], vec![]), 3);
        assert_eq!(decide(std::slice::from_ref(&empty), problem(), vec![]), 3);
        for (extra, cause) in [(vec![], Cause::Failed), (problem(), Cause::Errors)] {
            let found = conclude(std::slice::from_ref(&empty), extra, &Ledger::default(), vec![]).incomplete;
            assert!(matches!(&found[..], [only] if only.gap.cause == cause), "{found:?}");
        }
        assert_eq!(decide(&[good.clone(), empty], vec![], vec![]), 0);
        assert_eq!(decide(&[good.clone(), ProjectResult { passed: false, ..good.clone() }], vec![], vec![]), 3);
        for extra in [vec![], problem()] {
            assert_eq!(decide(&[good.clone(), bad.clone()], extra.clone(), lost()), 3);
            for analysis in incomplete() {
                let projects = [good.clone(), bad.clone(), result(analysis, true)];
                assert_eq!(decide(&projects, extra.clone(), vec![]), 3);
            }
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
        let seen = |context: &str| Finding::at(FindingKind::ShellInjection, "m", place.clone(), context.into());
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
