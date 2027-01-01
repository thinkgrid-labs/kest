//! What the policy needs from a compiler.

use std::collections::BTreeSet;
use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::diagnostic::{Location, Related, Role};
use crate::policy::{EmitApproval, LockedFlag};

/// Most findings kept for one project. Beyond it the result is marked as cut short and can never pass. Which ones are kept
/// is up to [`keep_most_important`].
pub const MAX_FINDINGS: usize = 50_000;

/// Most further places kept for one finding. The rest is counted.
pub const MAX_RELATED: usize = 4;

/// Longest message kept, in characters. The compiler prints whole types, which hostile code can make very large.
const MAX_MESSAGE_CHARS: usize = 4_000;

/// The compiler behind a report.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackendIdentity {
    /// Name of the backend.
    pub name: &'static str,
    /// Version of the backend.
    pub version: &'static str,
    /// The TypeScript release whose behavior it implements.
    pub typescript_version: &'static str,
    /// Digest of the settings the backend's own rules run with.
    pub rules: String,
}

/// Which options a project is analyzed under.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    /// The mandatory policy. The only mode a verdict can come from.
    Enforced,
    /// The project's own options and suppressions, as `tsc` would run. Used while migrating, to tell the errors a
    /// project already had from those the policy adds. Reports compiler errors only.
    AsConfigured,
}

/// A generated declaration that stands in for a referenced project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mount {
    /// Where the compiler will look for it.
    pub path: String,
    /// The file that holds its text.
    pub staged: PathBuf,
    /// Digest of the text.
    pub sha256: String,
}

/// The project to analyze.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProjectRequest {
    /// Absolute working directory; reported paths are relative to it.
    pub working_directory: PathBuf,
    /// Absolute path of the `tsconfig.json`.
    pub config_file: PathBuf,
    /// Which options apply.
    pub mode: Mode,
    /// Declarations of the projects this one references.
    pub mounts: Vec<Mount>,
    /// Output directories of referenced projects. Declarations found there on disk are left over from an earlier
    /// build, so only mounted ones are visible.
    pub masked: Vec<String>,
    /// Absolute paths of the files approved as type tests.
    pub type_tests: Vec<String>,
}

/// A project's configuration, read without loading its sources.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Description {
    /// Absolute paths of the referenced configs, in the order written.
    pub references: Vec<String>,
    /// How many source files the config names itself.
    pub root_files: usize,
    /// Whether the project turns output off.
    pub no_emit: bool,
    /// Directories that only this project writes to.
    pub output_directories: Vec<String>,
    /// Where it writes JavaScript, if that is not beside the sources.
    pub compiled: Option<Compiled>,
    /// Problems in the configuration.
    pub findings: Vec<Finding>,
    /// Every file read.
    pub inputs: Vec<Input>,
}

/// The place of compiled files. Below it they have the same names as their sources, but for the extension.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Compiled {
    /// Absolute path of the directory of the output.
    pub directory: String,
    /// Absolute path of the directory of the sources.
    pub sources: String,
}

/// A file that influenced the result.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Input {
    /// Absolute path.
    pub path: String,
    /// Digest of the text the compiler saw.
    pub sha256: String,
}

/// A kind of analysis the policy requires.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Check {
    /// Parsing.
    Syntax,
    /// The compiler's own type checking, with every locked flag in force and no suppression honored.
    Types,
    /// Rules that need the syntax tree only.
    Structure,
    /// Rules that need type information.
    TypeAware,
    /// Rules that need the order in which a function runs.
    Behavior,
    /// Rules that follow values to the operations that they can harm.
    Security,
}

impl Check {
    /// Every check; all are mandatory.
    pub const ALL: [Self; 6] =
        [Self::Syntax, Self::Types, Self::Structure, Self::TypeAware, Self::Behavior, Self::Security];

    /// Its name, as in the JSON report.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Syntax => "syntax",
            Self::Types => "types",
            Self::Structure => "structure",
            Self::TypeAware => "typeAware",
            Self::Behavior => "behavior",
            Self::Security => "security",
        }
    }
}

/// Why a part of the analysis is missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Cause {
    /// Errors that are in the report have to be fixed first.
    Errors,
    /// A project that this one references could not be analyzed.
    Blocked,
    /// A limit was reached.
    Limit,
    /// The toolchain failed.
    Failed,
}

/// A part of the analysis that is missing. With one, there is no verdict, whatever else was found.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gap {
    /// The checks that did not finish. Empty when all did and something else failed, such as writing the output.
    pub checks: BTreeSet<Check>,
    /// The kind of reason.
    pub cause: Cause,
    /// The reason, in words.
    pub reason: String,
}

impl Gap {
    /// `checks` did not finish.
    pub fn new(checks: impl IntoIterator<Item = Check>, cause: Cause, reason: impl Into<String>) -> Self {
        Self { checks: checks.into_iter().collect(), cause, reason: reason.into() }
    }

    /// No check can be relied on, because of `error`.
    #[must_use]
    pub fn everything(error: &BackendError) -> Self {
        Self::new(Check::ALL, error.cause(), error.to_string())
    }
}

/// What a backend actually analyzed. A passing verdict requires all of it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Coverage {
    /// Checks that ran to the end over every project file.
    pub completed: BTreeSet<Check>,
    /// Absolute paths of the sources that belong to the project, not to a dependency or the standard library.
    pub project_files: Vec<String>,
    /// Absolute paths of sources that the project uses and nothing in it checks: JavaScript that it loads although the
    /// compiler leaves JavaScript out or knows only its declaration, and TypeScript in installed packages. Packages normally ship compiled code, so
    /// source there may be the project's own, moved out of sight.
    pub foreign_sources: Vec<String>,
    /// Whether findings were dropped because there were more than [`MAX_FINDINGS`].
    pub truncated: bool,
    /// What is missing and why, such as each place where a check gave up. A check that is named here did not finish, even
    /// if `completed` has it.
    pub unfinished: Vec<Gap>,
}

impl Coverage {
    /// The checks that are not in `completed`.
    #[must_use]
    pub fn missing(&self) -> BTreeSet<Check> {
        Check::ALL.into_iter().filter(|check| !self.completed.contains(check)).collect()
    }
}

/// A fact about the source, before policy.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Finding {
    /// Where; absent for the project as a whole.
    pub location: Option<Location>,
    /// What was found.
    pub kind: FindingKind,
    /// What is wrong here, in one sentence.
    pub message: String,
    /// Digest of the source line, from [`crate::LineIndex::context`]; empty when there is none. For a security rule also of
    /// everything that makes this operation unsafe, such as the inputs that reach it, so that accepting one input does not
    /// accept another.
    pub context: String,
    /// For a promise nobody waits for: the functions of installed packages that return the promises. Empty if even one
    /// promise comes from anywhere else, or if it is not certain what made it or what the function was called with.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub promises_from: Vec<LibraryFunction>,
    /// Whether this is about a type that the compiler could not resolve. Such a type behaves as `any`, and is usually
    /// the consequence of a compiler error elsewhere.
    #[serde(default)]
    pub unresolved: bool,
    /// Further places that explain the finding, at most [`MAX_RELATED`], by position.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related: Vec<Related>,
    /// How many further places were left out.
    #[serde(default)]
    pub more_related: usize,
}

/// A function that an installed package declares, and how it was called.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct LibraryFunction {
    /// Name of the package.
    pub package: String,
    /// The installed version.
    pub version: String,
    /// Name of the function, behind the names of what declares it, as in `QueryClient.refetchQueries`.
    pub function: String,
    /// The options that the call sets, such as `replace` in `navigate("/", { replace: true })`, in alphabetical order.
    pub options: Vec<String>,
}

impl Finding {
    /// A finding about the project as a whole.
    #[must_use]
    pub fn project(kind: FindingKind, message: impl Into<String>) -> Self {
        Self {
            location: None,
            kind,
            message: bounded(message.into()),
            context: String::new(),
            promises_from: Vec::new(),
            unresolved: false,
            related: Vec::new(),
            more_related: 0,
        }
    }

    /// A finding at a place in the source.
    #[must_use]
    pub fn at(kind: FindingKind, message: impl Into<String>, location: Location, context: String) -> Self {
        Self { location: Some(location), context, ..Self::project(kind, message) }
    }

    /// The same finding with the places that explain it.
    #[must_use]
    pub fn with_related(mut self, mut related: Vec<Related>) -> Self {
        self.more_related = keep_first(&mut related);
        self.related = related;
        self
    }
}

/// Sorts `related`, removes repeats and keeps the first [`MAX_RELATED`]. Returns how many were left out. Where an input
/// comes from is kept before the places that it passes.
pub(crate) fn keep_first(related: &mut Vec<Related>) -> usize {
    related.sort();
    related.dedup();
    let more = related.len().saturating_sub(MAX_RELATED);
    if more > 0 {
        related.sort_by_key(|one| one.role == Role::PassesHere);
        related.truncate(MAX_RELATED);
        related.sort();
    }
    more
}

/// Sorts `findings` and keeps at most [`MAX_FINDINGS`]: first those of the security rules, then all others, each by file and
/// position. Returns whether any were left out.
///
/// The order of what is kept does not change, and nothing is copied.
#[must_use]
pub fn keep_most_important(findings: &mut Vec<Finding>) -> bool {
    findings.sort();
    if findings.len() <= MAX_FINDINGS {
        return false;
    }
    let mut security = findings.iter().filter(|finding| finding.kind.is_security()).count().min(MAX_FINDINGS);
    let mut others = MAX_FINDINGS.saturating_sub(security);
    findings.retain(|finding| {
        let room = if finding.kind.is_security() { &mut security } else { &mut others };
        let fits = *room > 0;
        *room = room.saturating_sub(1);
        fits
    });
    true
}

fn bounded(message: String) -> String {
    match message.char_indices().nth(MAX_MESSAGE_CHARS) {
        Some((end, _)) => message.get(..end).unwrap_or_default().to_owned() + "...",
        None => message,
    }
}

/// The facts a backend reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum FindingKind {
    /// The `any` keyword.
    ExplicitAny,
    /// An `any` value used as if it were typed.
    UnsafeAny,
    /// A postfix `!`.
    NonNullAssertion,
    /// A `!` on a declaration.
    DefiniteAssignment,
    /// An assertion the types do not support.
    UncheckedAssertion,
    /// `@ts-ignore` or `@ts-expect-error`.
    LineSuppression,
    /// `@ts-nocheck`.
    FileSuppression,
    /// A promise with no handler.
    UnhandledPromise,
    /// A promise in a place that ignores it.
    MisusedPromise,
    /// A promise in a variable that gets no handler in time.
    UnguardedPromise,
    /// A promise returned past the `catch` or `finally` around it.
    EscapingPromise,
    /// Input from outside the program in a command line that a shell reads.
    ShellInjection,
    /// A connection that accepts any certificate.
    UnverifiedTls,
    /// An error from the compiler, by its TypeScript code.
    Compiler(u32),
    /// A setting that contradicts a locked flag and was overridden.
    WeakenedSetting,
    /// A setting that has no effect here.
    IgnoredSetting,
    /// A project the backend cannot verify.
    UnsupportedProject,
    /// An approved type test that does not hold, or is used as something else.
    TypeTest,
}

impl FindingKind {
    /// Whether a security rule reports it. Written out for every kind, so that a new one cannot be forgotten.
    #[must_use]
    pub const fn is_security(self) -> bool {
        match self {
            Self::ShellInjection | Self::UnverifiedTls => true,
            Self::ExplicitAny
            | Self::UnsafeAny
            | Self::NonNullAssertion
            | Self::DefiniteAssignment
            | Self::UncheckedAssertion
            | Self::LineSuppression
            | Self::FileSuppression
            | Self::UnhandledPromise
            | Self::MisusedPromise
            | Self::UnguardedPromise
            | Self::EscapingPromise
            | Self::Compiler(_)
            | Self::WeakenedSetting
            | Self::IgnoredSetting
            | Self::UnsupportedProject
            | Self::TypeTest => false,
        }
    }
}

/// Everything a backend found, and how much it looked at.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Analysis {
    /// The facts, in any order.
    pub findings: Vec<Finding>,
    /// What was analyzed.
    pub coverage: Coverage,
    /// Errors that approved type tests expected and got.
    pub expected_errors: Vec<ExpectedError>,
}

/// An error that an approved type test expected and got.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExpectedError {
    /// The file, as reported in locations.
    pub file: String,
    /// Line of the directive.
    pub line: usize,
    /// The TypeScript code.
    pub compiler_code: String,
}

/// One output file of a verified project.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Artifact<'a> {
    /// Absolute path of the destination.
    pub path: &'a str,
    /// Contents.
    pub text: &'a str,
}

/// A declaration generated so that dependent projects can be analyzed. The project may have failed, so this must never
/// be written as output; it is a type of its own to keep the two apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProvisionalDeclaration<'a> {
    /// Absolute path at which dependents look for it.
    pub path: &'a str,
    /// Contents.
    pub text: &'a str,
}

/// Receives output files, from several threads and in any order.
pub type ArtifactSink<'a> = &'a (dyn Fn(Artifact<'_>) -> Result<(), String> + Sync);

/// Receives declarations for analysis, from several threads and in any order.
pub type DeclarationSink<'a> = &'a (dyn Fn(ProvisionalDeclaration<'_>) -> Result<(), String> + Sync);

/// Why a backend could not do its work. Never a property of the user's code: that is a [`Finding`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum BackendError {
    /// The backend refuses to run in this environment.
    Unavailable(String),
    /// The backend failed part-way.
    Failed(String),
    /// A resource limit was reached.
    LimitExceeded(String),
}

impl BackendError {
    /// What it means for the analysis.
    #[must_use]
    pub const fn cause(&self) -> Cause {
        match self {
            Self::Unavailable(_) | Self::Failed(_) => Cause::Failed,
            Self::LimitExceeded(_) => Cause::Limit,
        }
    }
}

impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(reason) => write!(f, "compiler backend unavailable: {reason}"),
            Self::Failed(reason) => write!(f, "compiler backend failed: {reason}"),
            Self::LimitExceeded(reason) => write!(f, "limit exceeded: {reason}"),
        }
    }
}

impl std::error::Error for BackendError {}

/// A compiler that can analyze a project under a locked policy.
pub trait CompilerBackend {
    /// Which compiler this is.
    fn identity(&self) -> BackendIdentity;

    /// Reads a project's configuration without loading its sources.
    ///
    /// # Errors
    /// When the backend cannot run at all. Problems in the configuration are findings of the description.
    fn describe(&self, request: &ProjectRequest) -> Result<Description, BackendError>;

    /// Loads the project with every flag in `locked` forced to its required value, unless the request asks for the
    /// project's own options.
    ///
    /// # Errors
    /// When the backend cannot run at all. Problems in the project are findings of the session.
    fn open(&self, request: &ProjectRequest, locked: &[LockedFlag]) -> Result<Box<dyn Session>, BackendError>;
}

/// One loaded project.
pub trait Session {
    /// Runs every [`Check`].
    ///
    /// # Errors
    /// When analysis could not finish.
    fn analyze(&mut self) -> Result<Analysis, BackendError>;

    /// Compiles the sources that were analyzed. The approval proves that the policy passed; writing the files is the
    /// caller's job.
    ///
    /// # Errors
    /// When compilation fails.
    fn emit(&mut self, approval: &EmitApproval, sink: ArtifactSink<'_>) -> Result<(), BackendError>;

    /// Generates declarations for the analysis of dependent projects.
    ///
    /// # Errors
    /// When they cannot be generated, for example because of a syntax error.
    fn declare(&mut self, sink: DeclarationSink<'_>) -> Result<(), BackendError>;

    /// Every file read so far.
    ///
    /// # Errors
    /// When a file changed while the project was being processed, so that no single version was verified.
    fn inputs(&self) -> Result<Vec<Input>, BackendError>;
}
