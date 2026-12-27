//! The process that runs the compiler.
//!
//! The compiler parses hostile input, recurses deeply and never frees a program. It therefore runs in a process of its
//! own, one per project: a crash, a hang or a growing heap ends that process and never the command that has to report
//! it. A worker reads one JSON request per line from standard input and answers each with one line. It writes generated
//! files to the staging directory and nothing to the project.

use std::io::{BufRead as _, Write as _};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError, mpsc};
use std::time::Duration;

use kest_backend_tsrs::{TsrsBackend, process_memory};
use kest_core::exceptions::Ledger;
use kest_core::policy::{self, LOCKED_FLAGS};
use kest_core::{
    Analysis, Artifact, BackendError, CompilerBackend, Description, Gap, Input, Mode, Mount, ProjectRequest,
    ProvisionalDeclaration, Session, Verdict, sha256,
};
use serde::{Deserialize, Serialize};

use crate::run::EXIT_NO_VERDICT;

/// The hidden command that starts a worker.
pub(crate) const COMMAND: &str = "__worker";
/// How a worker ends when it uses more memory than allowed.
pub(crate) const EXIT_MEMORY: u8 = 86;
/// How a worker ends when its memory cannot be measured, so that no limit could be enforced.
pub(crate) const EXIT_UNMEASURED: u8 = 87;

const MEMORY_POLL: Duration = Duration::from_millis(20);
const MIB: usize = 1 << 20;

/// A question for a worker.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Request {
    /// Read a configuration.
    Describe(ProjectRequest),
    /// Check one project. A worker answers at most one of these.
    Verify(Box<VerifyRequest>),
}

/// What to do with one project.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct VerifyRequest {
    pub(crate) project: ProjectRequest,
    pub(crate) ledger: Ledger,
    /// Whether to compile the project if it passes.
    pub(crate) build: bool,
    /// Whether other projects need its declarations.
    pub(crate) has_dependents: bool,
    /// Where generated files go. Each name starts with `prefix`.
    pub(crate) staging: PathBuf,
    pub(crate) prefix: String,
}

/// A worker's answer.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Response {
    Described(Description),
    Verified(Box<Verified>),
    Failed(BackendError),
}

/// The result for one project.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Verified {
    pub(crate) analysis: Analysis,
    pub(crate) passed: bool,
    pub(crate) inputs: Vec<Input>,
    /// Output of a project that passed, by path.
    pub(crate) artifacts: Vec<Mount>,
    /// Declarations for dependents. Absent when none could be generated.
    pub(crate) declarations: Option<Vec<Mount>>,
}

impl Verified {
    /// Takes back that the project passed, and what was generated from it. What was found stays.
    pub(crate) fn give_up(&mut self, gap: Gap) {
        self.analysis.coverage.unfinished.push(gap);
        self.passed = false;
        self.artifacts.clear();
        self.declarations = None;
    }
}

/// Answers one request. A panic in the compiler is a missing verdict, and nothing it touched is used afterwards.
pub(crate) fn handle(backend: &dyn CompilerBackend, request: &Request) -> Response {
    let answer = catch_unwind(AssertUnwindSafe(|| match request {
        Request::Describe(project) => backend.describe(project).map(Response::Described),
        Request::Verify(request) => verify(backend, request).map(|verified| Response::Verified(Box::new(verified))),
    }));
    answer
        .unwrap_or_else(|_| Err(BackendError::Failed("internal panic; details are on stderr".to_owned())))
        .unwrap_or_else(Response::Failed)
}

fn verify(backend: &dyn CompilerBackend, request: &VerifyRequest) -> Result<Verified, BackendError> {
    let mut session = backend.open(&request.project, LOCKED_FLAGS)?;
    let mut verified = Verified { analysis: session.analyze()?, ..Verified::default() };
    if request.project.mode == Mode::Enforced
        && let Err(error) = generate(&mut *session, request, &mut verified)
    {
        verified.give_up(Gap::new([], error.cause(), error.to_string()));
    }
    match session.inputs() {
        Ok(inputs) => verified.inputs = inputs,
        // There is no single version of the sources that any check could speak for.
        Err(error) => verified.give_up(Gap::everything(&error)),
    }
    Ok(verified)
}

/// Judges the project, and generates what the verdict allows.
fn generate(session: &mut dyn Session, request: &VerifyRequest, verified: &mut Verified) -> Result<(), BackendError> {
    let staging = Staging::new(&request.staging, &request.prefix);
    match policy::evaluate(&verified.analysis, &request.ledger) {
        Verdict::Passed(approval) => {
            verified.passed = true;
            if request.build {
                session.emit(&approval, &|Artifact { path, text }| staging.add(path, text))?;
                verified.artifacts = staging.finish();
                if verified.artifacts.is_empty() && !verified.analysis.coverage.project_files.is_empty() {
                    return Err(BackendError::Failed("emit: the compiler produced no output".to_owned()));
                }
                verified.declarations = Some(verified.artifacts.clone());
            } else if request.has_dependents {
                session.declare(&|ProvisionalDeclaration { path, text }| staging.add(path, text))?;
                verified.declarations = Some(staging.finish());
            }
        }
        Verdict::Failed | Verdict::Incomplete => {
            // The run cannot pass any more. Declarations only let the projects that need them be checked too.
            let mut declare = || session.declare(&|ProvisionalDeclaration { path, text }| staging.add(path, text));
            if request.has_dependents && analysis_reached_types(&verified.analysis) && declare().is_ok() {
                verified.declarations = Some(staging.finish());
            }
        }
    }
    Ok(())
}

fn analysis_reached_types(analysis: &Analysis) -> bool {
    analysis.coverage.completed.contains(&kest_core::Check::Types)
}

/// Generated files on their way to the staging directory.
struct Staging<'a> {
    directory: &'a Path,
    prefix: &'a str,
    next: AtomicUsize,
    files: Mutex<Vec<Mount>>,
}

impl<'a> Staging<'a> {
    fn new(directory: &'a Path, prefix: &'a str) -> Self {
        Self { directory, prefix, next: AtomicUsize::new(0), files: Mutex::default() }
    }

    fn add(&self, path: &str, text: &str) -> Result<(), String> {
        // Only has to give each file a name of its own.
        let number = self.next.fetch_add(1, Ordering::Relaxed);
        let staged = self.directory.join(format!("{}-{number}", self.prefix));
        let write = |mut file: std::fs::File| file.write_all(text.as_bytes());
        std::fs::File::create_new(&staged).and_then(write).map_err(|error| format!("cannot stage output: {error}"))?;
        let mount = Mount { path: path.to_owned(), staged, sha256: sha256(text.as_bytes()) };
        self.files.lock().unwrap_or_else(PoisonError::into_inner).push(mount);
        Ok(())
    }

    fn finish(&self) -> Vec<Mount> {
        let mut files = std::mem::take(&mut *self.files.lock().unwrap_or_else(PoisonError::into_inner));
        files.sort_by(|a, b| a.path.cmp(&b.path));
        files
    }
}

/// Serves requests until standard input closes. `limit` is the memory this process may use, in MiB.
pub(crate) fn main(limit: usize) -> ExitCode {
    let Some(limit) = limit.checked_mul(MIB) else { return ExitCode::from(EXIT_NO_VERDICT) };
    std::thread::spawn(move || watch_memory(limit));
    let (sender, requests) = mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
        // The command has ended, however it ended. Nobody is waiting for the rest.
        std::process::exit(EXIT_NO_VERDICT.into());
    });
    for request in requests {
        let response = match serde_json::from_str(&request) {
            Ok(request) => handle(&TsrsBackend, &request),
            Err(error) => Response::Failed(BackendError::Failed(format!("invalid request: {error}"))),
        };
        let Ok(mut line) = serde_json::to_string(&response) else { return ExitCode::from(EXIT_NO_VERDICT) };
        line.push('\n');
        let mut out = std::io::stdout().lock();
        if out.write_all(line.as_bytes()).and_then(|()| out.flush()).is_err() {
            break;
        }
    }
    ExitCode::from(EXIT_NO_VERDICT)
}

/// Ends the process once it uses more than `limit` bytes. Between two looks it can go over by what it allocates in that
/// time.
fn watch_memory(limit: usize) {
    loop {
        match process_memory() {
            None => std::process::exit(EXIT_UNMEASURED.into()),
            Some(used) if used > limit => std::process::exit(EXIT_MEMORY.into()),
            Some(_) => std::thread::sleep(MEMORY_POLL),
        }
    }
}
