//! Runs commands against a stand-in compiler that misbehaves on purpose.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::cell::Cell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use kest_core::policy::{EmitApproval, LockedFlag};
use kest_core::{
    Analysis, Artifact, ArtifactSink, BackendError, Check, CompilerBackend, Coverage, DeclarationSink, Description,
    Finding, FindingKind, Input, ProjectRequest, ProjectStatus, Session,
};

use super::*;
use crate::supervisor::Limits;
use crate::worker::{self, Request, Response, Verified, VerifyRequest};

/// What the stand-in compiler does with a project.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Behavior {
    Unavailable,
    AnalysisFails,
    Panics,
    /// The process ends without an answer.
    Dies,
    TimesOut,
    /// Never says that this check finished.
    Skips(Check),
    /// Says that the check finished, and also where it gave up.
    GivesUp(Check),
    FindsTooMuch,
    EmitFails,
    EmitsNothing,
    SourceChanges,
    /// Reads a file that is another one for each project.
    ReadsShared,
    Works,
}

/// One project: what the compiler does with it, and what it finds.
type Case = (Behavior, &'static [FindingKind]);

const ANY: &[FindingKind] = &[FindingKind::ExplicitAny];

/// Everything after which nobody knows whether all violations were found.
fn incomplete() -> Vec<Behavior> {
    let mut all = vec![
        Behavior::Unavailable,
        Behavior::AnalysisFails,
        Behavior::Panics,
        Behavior::Dies,
        Behavior::TimesOut,
        Behavior::FindsTooMuch,
        Behavior::SourceChanges,
    ];
    all.extend(Check::ALL.into_iter().flat_map(|check| [Behavior::Skips(check), Behavior::GivesUp(check)]));
    all
}

/// Whether the compiler still says what it found.
fn answers(behavior: Behavior) -> bool {
    use Behavior::{AnalysisFails, Dies, Panics, TimesOut, Unavailable};
    !matches!(behavior, Unavailable | AnalysisFails | Panics | Dies | TimesOut)
}

#[derive(Clone)]
struct Fake {
    /// The first is the root, `tsconfig.json`, which references the others: `1.json`, `2.json` and so on.
    cases: Vec<Case>,
    current: usize,
    emitted: Rc<Cell<bool>>,
    directory: PathBuf,
}

impl Fake {
    fn index(project: &ProjectRequest) -> usize {
        project.config_file.file_stem().unwrap().to_str().unwrap().parse().unwrap_or(0)
    }
    fn behavior(&self) -> Behavior {
        self.cases[self.current].0
    }
}

impl CompilerBackend for Fake {
    fn identity(&self) -> BackendIdentity {
        BackendIdentity { name: "fake", version: "0", typescript_version: "0", rules: String::new() }
    }
    fn describe(&self, project: &ProjectRequest) -> Result<Description, BackendError> {
        let others = if Self::index(project) == 0 { 1..self.cases.len() } else { 0..0 };
        let references = others.map(|index| self.directory.join(format!("{index}.json")));
        let references = references.map(|path| path.to_string_lossy().replace('\\', "/")).collect();
        Ok(Description { root_files: 1, references, ..Description::default() })
    }
    fn open(&self, project: &ProjectRequest, _: &[LockedFlag]) -> Result<Box<dyn Session>, BackendError> {
        let session = Self { current: Self::index(project), ..self.clone() };
        match session.behavior() {
            Behavior::Unavailable => Err(BackendError::Unavailable("missing".into())),
            _ => Ok(Box::new(session)),
        }
    }
}

impl Session for Fake {
    fn analyze(&mut self) -> Result<Analysis, BackendError> {
        let completed = Check::ALL.into_iter().collect();
        let project_files = vec![format!("/{}.ts", self.current)];
        let mut coverage = Coverage { completed, project_files, ..Coverage::default() };
        match self.behavior() {
            Behavior::AnalysisFails => return Err(BackendError::Failed("lost".into())),
            Behavior::Panics => std::panic::resume_unwind(Box::new("bug")),
            Behavior::Skips(check) => {
                coverage.completed.remove(&check);
            }
            Behavior::GivesUp(check) => {
                coverage.unfinished.push(Gap::new([check], Cause::Limit, "`big` at a.ts:1"));
            }
            Behavior::FindsTooMuch => coverage.truncated = true,
            _ => {}
        }
        let kinds = self.cases[self.current].1;
        let findings = kinds.iter().map(|&kind| Finding::project(kind, format!("in {}", self.current))).collect();
        Ok(Analysis { findings, coverage, expected_errors: vec![] })
    }
    fn emit(&mut self, _: &EmitApproval, sink: ArtifactSink<'_>) -> Result<(), BackendError> {
        self.emitted.set(true);
        let output = self.directory.join(format!("dist/{}.js", self.current)).to_string_lossy().replace('\\', "/");
        match self.behavior() {
            Behavior::EmitFails => Err(BackendError::Failed("emit".into())),
            Behavior::EmitsNothing => Ok(()),
            _ => sink(Artifact { path: &output, text: "output" }).map_err(BackendError::Failed),
        }
    }
    fn declare(&mut self, _: DeclarationSink<'_>) -> Result<(), BackendError> {
        Ok(())
    }
    fn inputs(&self) -> Result<Vec<Input>, BackendError> {
        match self.behavior() {
            Behavior::SourceChanges => Err(BackendError::Failed("changed".into())),
            Behavior::ReadsShared => Ok(vec![Input { path: "/shared.ts".into(), sha256: self.current.to_string() }]),
            _ => Ok(vec![]),
        }
    }
}

impl Engine for Fake {
    fn describe(&mut self, project: &ProjectRequest) -> Result<Description, BackendError> {
        match worker::handle(self, &Request::Describe(project.clone())) {
            Response::Described(description) => Ok(description),
            Response::Failed(error) => Err(error),
            Response::Verified(_) => unreachable!(),
        }
    }
    fn verify(&mut self, request: VerifyRequest) -> Result<Verified, BackendError> {
        match self.cases[Self::index(&request.project)].0 {
            Behavior::Dies => return Err(BackendError::Failed("the compiler process ended early".into())),
            Behavior::TimesOut => return Err(BackendError::LimitExceeded("not finished after 1 s".into())),
            _ => {}
        }
        match worker::handle(self, &Request::Verify(Box::new(request))) {
            Response::Verified(verified) => Ok(*verified),
            Response::Failed(error) => Err(error),
            Response::Described(_) => unreachable!(),
        }
    }
}

struct Outcome {
    report: Report,
    code: u8,
    /// Whether the compiler was asked for output.
    emitted: bool,
    /// Whether any output was written.
    written: bool,
}

impl Outcome {
    /// The messages of the errors.
    fn errors(&self) -> Vec<&str> {
        self.report.diagnostics.iter().map(|one| one.message.as_str()).collect()
    }
    fn statuses(&self) -> Vec<ProjectStatus> {
        self.report.projects.iter().map(|project| project.status).collect()
    }
    /// What has to be true of every run that did not finish, whatever it found.
    fn assert_no_verdict(&self, what: &str) {
        let Self { report, code, written, .. } = self;
        assert_eq!((report.status, *code, *written), (Status::Error, EXIT_NO_VERDICT, false), "{what}");
        assert!(!report.incomplete.is_empty() && report.error.is_some(), "{what}: does not say what is missing");
        assert!(!report.strict && report.snapshot.is_none(), "{what}: looks verified");
        assert!(report.output.written.is_empty(), "{what}");
        let human = render_human(report);
        assert!(human.contains("incomplete: ") && human.contains("no verdict: the analysis is incomplete"), "{human}");
        assert!(!human.lines().any(|line| line.starts_with("passed") || line.starts_with("failed")), "{human}");
        let json: serde_json::Value = serde_json::from_str(&report.to_json().unwrap()).unwrap();
        assert_eq!((&json["status"], &json["strict"]), (&"error".into(), &false.into()));
        assert_eq!(json["incomplete"].as_array().unwrap().len(), report.incomplete.len());
    }
}

/// Runs a command with the stand-in. The first case is the root project, which references the others.
fn run(command: Command, cases: &[Case]) -> Outcome {
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("tsconfig.json");
    fs::write(&config, "{}").unwrap();
    for index in 1..cases.len() {
        fs::write(directory.path().join(format!("{index}.json")), "{}").unwrap();
    }
    let emitted = Rc::new(Cell::new(false));
    let mut fake = Fake {
        cases: cases.to_vec(),
        current: 0,
        emitted: Rc::clone(&emitted),
        directory: directory.path().to_owned(),
    };
    let args = Args {
        command,
        format: Format::Human,
        limits: Limits { timeout: Duration::from_secs(1), memory: 1 },
        options: Options { project: Some(config), ..Options::default() },
    };
    let identity = CompilerBackend::identity(&fake);
    let (report, code) = execute(&mut fake, &identity, &args);
    let written = directory.path().join("dist").exists() || directory.path().join(BASELINE_FILE).exists();
    Outcome { report, code, emitted: emitted.get(), written }
}

fn build(behavior: Behavior, finds: &'static [FindingKind]) -> Outcome {
    run(Command::Build, &[(behavior, finds)])
}

#[test]
fn a_compiler_that_cannot_finish_never_passes_or_emits() {
    for behavior in incomplete() {
        let outcome = build(behavior, &[]);
        outcome.assert_no_verdict(&format!("{behavior:?}"));
        assert_eq!(outcome.emitted, behavior == Behavior::SourceChanges, "{behavior:?}");
    }
}

/// Whichever check is missing and whichever check found something: compiler, promises or security.
#[test]
fn a_missing_check_comes_before_violations_and_hides_none() {
    let found: [&'static [FindingKind]; 6] = [
        ANY,
        &[FindingKind::Compiler(1005)],
        &[FindingKind::Compiler(2322)],
        &[FindingKind::UnhandledPromise],
        &[FindingKind::ShellInjection],
        &[FindingKind::UnverifiedTls, FindingKind::UnguardedPromise, FindingKind::Compiler(2322)],
    ];
    for behavior in incomplete() {
        for kinds in found {
            let outcome = build(behavior, kinds);
            outcome.assert_no_verdict(&format!("{behavior:?} {kinds:?}"));
            assert!(!outcome.emitted);
            let expected = if answers(behavior) { kinds.len() } else { 0 };
            assert_eq!(outcome.report.summary.errors, expected, "{behavior:?} {kinds:?}");
        }
    }
}

#[test]
fn what_is_missing_is_named() {
    for check in Check::ALL {
        for (behavior, cause, reason) in [
            (Behavior::Skips(check), Cause::Failed, "the compiler did not say that it finished this"),
            (Behavior::GivesUp(check), Cause::Limit, "`big` at a.ts:1"),
        ] {
            let Outcome { report, .. } = build(behavior, ANY);
            let [only] = &report.incomplete[..] else { unreachable!("{:?}", report.incomplete) };
            assert_eq!(only.gap, Gap::new([check], cause, reason));
            assert!(render_human(&report).contains(&format!("{}: {reason}\n", check.name())));
        }
    }
}

/// A project that cannot be analyzed takes nothing away from what is known about the others.
#[test]
fn one_lost_project_does_not_hide_what_others_have() {
    for behavior in incomplete().into_iter().filter(|behavior| !answers(*behavior)) {
        let outcome = run(Command::Build, &[(Behavior::Works, ANY), (behavior, ANY), (Behavior::Works, ANY)]);
        outcome.assert_no_verdict(&format!("{behavior:?}"));
        assert_eq!(outcome.errors(), ["in 2"], "{behavior:?}");
        assert_eq!(
            outcome.statuses(),
            [ProjectStatus::Incomplete, ProjectStatus::Failed, ProjectStatus::Blocked],
            "{behavior:?}"
        );
        let causes: Vec<Cause> = outcome.report.incomplete.iter().map(|one| one.gap.cause).collect();
        assert!(causes.len() == 2 && causes[1] == Cause::Blocked, "{behavior:?}: {causes:?}");
    }
    // A file that changes between two projects.
    let changing = [(Behavior::Works, ANY), (Behavior::ReadsShared, ANY), (Behavior::ReadsShared, ANY)];
    let outcome = run(Command::Build, &changing);
    outcome.assert_no_verdict("a shared file changes");
    assert_eq!(outcome.errors(), ["in 1", "in 2"]);
    assert!(outcome.report.incomplete[0].gap.reason.contains("`/shared.ts` changed"));
    // Two different reasons in two projects, and violations in all three.
    let cases =
        [(Behavior::Works, ANY), (Behavior::Skips(Check::Security), ANY), (Behavior::GivesUp(Check::Behavior), ANY)];
    let outcome = run(Command::Build, &cases);
    outcome.assert_no_verdict("two reasons");
    assert_eq!((outcome.errors(), outcome.report.incomplete.len()), (vec!["in 0", "in 1", "in 2"], 2));
}

#[test]
fn a_baseline_is_not_written_from_a_part_of_the_violations() {
    let create = || {
        let expires = Date::today().plus_days(9);
        Command::Baseline(Baseline::Create(Terms { reason: "adopting it".into(), owner: "team".into(), expires }))
    };
    for behavior in incomplete() {
        run(create(), &[(behavior, ANY)]).assert_no_verdict(&format!("{behavior:?}"));
    }
    let done = run(create(), &[(Behavior::Works, &[])]);
    assert_eq!((done.code, done.written), (0, true));
}

#[test]
fn violations_block_emit() {
    let Outcome { report, code, emitted, written } = build(Behavior::Works, ANY);
    assert_eq!((report.status, code, emitted, written), (Status::Failed, EXIT_VIOLATIONS, false, false));
    assert!(report.incomplete.is_empty() && report.error.is_none());
}

#[test]
fn an_emit_that_fails_or_does_not_match_the_analysis_writes_nothing() {
    // A warning is not lost either.
    let warning = &[FindingKind::WeakenedSetting];
    for behavior in [Behavior::EmitFails, Behavior::EmitsNothing, Behavior::SourceChanges] {
        let outcome = build(behavior, warning);
        outcome.assert_no_verdict(&format!("{behavior:?}"));
        assert!(outcome.emitted && outcome.report.summary.warnings == 1, "{behavior:?}");
    }
    let Outcome { report, code, emitted, written } = build(Behavior::Works, &[]);
    assert_eq!((report.status, code, emitted, written), (Status::Passed, 0, true, true));
}
