//! Runs commands against a stand-in compiler that misbehaves on purpose.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::Cell;
use std::fs;
use std::rc::Rc;
use std::time::Duration;

use kest_core::policy::{EmitApproval, LockedFlag};
use kest_core::{
    Analysis, Artifact, ArtifactSink, Check, CompilerBackend, Coverage, DeclarationSink, Description, Finding,
    FindingKind, Input, ProjectRequest, Session,
};

use super::*;
use crate::supervisor::Limits;
use crate::worker::{self, Request, Response, Verified, VerifyRequest};

/// What the stand-in compiler does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Behavior {
    Unavailable,
    AnalysisFails,
    Panics,
    SkipsTypes,
    SkipsPromises,
    LeavesFunctionOut,
    FindsTooMuch,
    Violation,
    EmitFails,
    EmitsNothing,
    SourceChanges,
    Works,
}

#[derive(Clone)]
struct Fake {
    behavior: Behavior,
    emitted: Rc<Cell<bool>>,
    output: String,
}

impl CompilerBackend for Fake {
    fn identity(&self) -> BackendIdentity {
        BackendIdentity { name: "fake", version: "0", typescript_version: "0", rules: String::new() }
    }
    fn describe(&self, _: &ProjectRequest) -> Result<Description, BackendError> {
        Ok(Description { root_files: 1, ..Description::default() })
    }
    fn open(&self, _: &ProjectRequest, _: &[LockedFlag]) -> Result<Box<dyn Session>, BackendError> {
        match self.behavior {
            Behavior::Unavailable => Err(BackendError::Unavailable("missing".into())),
            _ => Ok(Box::new(self.clone())),
        }
    }
}

impl Session for Fake {
    fn analyze(&mut self) -> Result<Analysis, BackendError> {
        let completed = Check::ALL.into_iter().collect();
        let mut coverage = Coverage { completed, project_files: vec!["/a.ts".into()], ..Coverage::default() };
        let mut findings = Vec::new();
        match self.behavior {
            Behavior::AnalysisFails => return Err(BackendError::Failed("lost".into())),
            Behavior::Panics => std::panic::resume_unwind(Box::new("bug")),
            Behavior::SkipsTypes => {
                coverage.completed.remove(&Check::Types);
            }
            Behavior::SkipsPromises => {
                coverage.completed.remove(&Check::Behavior);
            }
            // Even if it claims that it finished.
            Behavior::LeavesFunctionOut => coverage.unfinished.push("`big` at a.ts:1".into()),
            Behavior::FindsTooMuch => coverage.truncated = true,
            Behavior::Violation => findings.push(Finding::project(FindingKind::ExplicitAny, "m")),
            _ => {}
        }
        Ok(Analysis { findings, coverage, expected_errors: vec![] })
    }
    fn emit(&mut self, _: &EmitApproval, sink: ArtifactSink<'_>) -> Result<(), BackendError> {
        self.emitted.set(true);
        match self.behavior {
            Behavior::EmitFails => Err(BackendError::Failed("emit".into())),
            Behavior::EmitsNothing => Ok(()),
            _ => sink(Artifact { path: &self.output, text: "output" }).map_err(BackendError::Failed),
        }
    }
    fn declare(&mut self, _: DeclarationSink<'_>) -> Result<(), BackendError> {
        Ok(())
    }
    fn inputs(&self) -> Result<Vec<Input>, BackendError> {
        match self.behavior {
            Behavior::SourceChanges => Err(BackendError::Failed("changed".into())),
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
        match worker::handle(self, &Request::Verify(Box::new(request))) {
            Response::Verified(verified) => Ok(*verified),
            Response::Failed(error) => Err(error),
            Response::Described(_) => unreachable!(),
        }
    }
}

/// Builds with the stand-in, and returns the status, the exit code, whether it emitted and whether output was written.
fn build(behavior: Behavior) -> (Status, u8, bool, bool) {
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("tsconfig.json");
    fs::write(&config, "{}").unwrap();
    let output = directory.path().join("dist/a.js");
    let emitted = Rc::new(Cell::new(false));
    let mut fake = Fake { behavior, emitted: Rc::clone(&emitted), output: output.to_string_lossy().replace('\\', "/") };
    let args = Args {
        command: Command::Build,
        format: Format::Human,
        limits: Limits { timeout: Duration::from_secs(1), memory: 1 },
        options: Options { project: Some(config), ..Options::default() },
    };
    let identity = CompilerBackend::identity(&fake);
    let (report, code) = execute(&mut fake, &identity, &args);
    (report.status, code, emitted.get(), output.exists())
}

#[test]
fn a_compiler_that_cannot_finish_never_passes_or_emits() {
    for behavior in [
        Behavior::Unavailable,
        Behavior::AnalysisFails,
        Behavior::Panics,
        Behavior::SkipsTypes,
        Behavior::SkipsPromises,
        Behavior::LeavesFunctionOut,
        Behavior::FindsTooMuch,
    ] {
        assert_eq!(build(behavior), (Status::Error, EXIT_NO_VERDICT, false, false), "{behavior:?}");
    }
}

#[test]
fn violations_block_emit() {
    assert_eq!(build(Behavior::Violation), (Status::Failed, EXIT_VIOLATIONS, false, false));
}

#[test]
fn an_emit_that_fails_or_does_not_match_the_analysis_writes_nothing() {
    for behavior in [Behavior::EmitFails, Behavior::EmitsNothing, Behavior::SourceChanges] {
        assert_eq!(build(behavior), (Status::Error, EXIT_NO_VERDICT, true, false), "{behavior:?}");
    }
    assert_eq!(build(Behavior::Works), (Status::Passed, 0, true, true));
}
