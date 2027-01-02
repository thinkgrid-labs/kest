//! Backend-independent half of the toolchain: the mandatory policy, the diagnostics it produces, and the contract a
//! compiler backend must honor.
//!
//! Nothing here knows how TypeScript is parsed or checked. A backend reports neutral [`Finding`]s and the
//! [`Coverage`] it achieved for each project. [`policy::evaluate`] judges one project and [`policy::conclude`] a whole
//! run. Only a pass yields an [`EmitApproval`], without which a backend cannot be asked to emit, and only a pass of
//! every project yields a [`CommitApproval`], without which nothing is written.

mod backend;
mod date;
mod diagnostic;
mod digest;
pub mod exceptions;
pub mod graph;
mod handled;
pub mod policy;
mod render;
mod report;
mod rule;

pub use backend::{
    Analysis, Artifact, ArtifactSink, BackendError, BackendIdentity, Cause, Check, Compiled, CompilerBackend, Coverage,
    DeclarationSink, Description, ExpectedError, Finding, FindingKind, Gap, Input, LibraryFunction, MAX_FINDINGS,
    MAX_RELATED, Mode, Mount, ProjectRequest, ProvisionalDeclaration, Session, keep_most_important,
};
pub use date::Date;
pub use diagnostic::{Diagnostic, LineIndex, Location, Position, Related, Role, Severity};
pub use digest::{sha256, sha256_list};
pub use handled::{AcceptedFunction, HandledPromise};
pub use policy::{CommitApproval, EmitApproval, Verdict};
pub use render::render_human;
pub use report::{Incomplete, Output, OutputState, Policy, Project, ProjectStatus, Report, Status, Summary};
pub use rule::{Acceptance, Rule};
