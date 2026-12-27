//! The result of one command, as people and programs read it. `schema/report.schema.json` describes the JSON form.

use std::collections::BTreeSet;
use std::fmt;

use serde::Serialize;

use crate::backend::{BackendIdentity, Check, ExpectedError, Gap};
use crate::diagnostic::{Diagnostic, Severity};
use crate::exceptions::{Acceptances, Accepted, Source};
use crate::handled::AcceptedFunction;
use crate::policy;

/// Version of the JSON form. Raise it when a field is removed or changes meaning, and when a field can have a value that
/// the schema did not allow: a reader that checks against the schema would refuse the report.
pub const SCHEMA_VERSION: u32 = 3;

/// How a command ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Every mandatory check ran and passed.
    Passed,
    /// Every mandatory check ran, and what stands in the way of a pass is recorded in a migration baseline.
    Migration,
    /// Every mandatory check ran, and the project breaks the policy.
    Failed,
    /// There is no verdict, because a mandatory check did not finish or the command could not run. Violations that were
    /// found are in the report, and more can exist. Never treat this as a pass.
    Error,
}

/// Totals of a report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Summary {
    /// Diagnostics that fail the check.
    pub errors: usize,
    /// Diagnostics that do not.
    pub warnings: usize,
    /// Violations accepted by the exceptions file.
    pub excepted: usize,
    /// Violations accepted by the migration baseline.
    pub baselined: usize,
}

/// Which policy was applied.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Policy {
    /// Version of the rule set.
    pub version: &'static str,
    /// Identifies the built-in rules, locked flags and compiler.
    pub fingerprint: String,
    /// Identifies everything that decided this result: the built-in policy, the exceptions, the baseline if applied,
    /// and whether full coverage was required.
    pub effective_fingerprint: String,
    /// Digest of the exceptions file, if there is one.
    pub exceptions: Option<String>,
    /// Digest of the migration baseline, if one was applied.
    pub baseline: Option<String>,
    /// Whether source that no project includes fails the check.
    pub full_coverage_required: bool,
    /// Whether the exceptions and the baseline were compared with approved copies. If not, anyone who can change the
    /// project can have added them.
    pub trusted: bool,
}

/// How far one project got.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ProjectStatus {
    /// Every check ran and nothing stands.
    Passed,
    /// Every check ran, and it has errors.
    Failed,
    /// A check did not finish. It can have errors as well.
    Incomplete,
    /// It could not be analyzed, because a project it references could not.
    Blocked,
    /// It has no sources of its own and only references others.
    Solution,
}

/// One project of the run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Project {
    /// Its config file.
    pub config: String,
    /// How far it got.
    pub status: ProjectStatus,
    /// Source files checked.
    pub files: usize,
    /// Config files of the projects it references.
    pub references: Vec<String>,
}

/// A part of the analysis that is missing, and where.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Incomplete {
    /// The config file of the project; absent for the run as a whole.
    pub project: Option<String>,
    /// What is missing.
    #[serde(flatten)]
    pub gap: Gap,
}

impl fmt::Display for Incomplete {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(project) = &self.project {
            write!(f, "`{project}`: ")?;
        }
        // All of them say no more than none.
        if (1..Check::ALL.len()).contains(&self.gap.checks.len()) {
            let checks: Vec<&str> = self.gap.checks.iter().map(|check| check.name()).collect();
            write!(f, "{}: ", checks.join(", "))?;
        }
        f.write_str(&self.gap.reason)
    }
}

/// What is known about the files on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputState {
    /// The files are exactly what this run verified.
    Current,
    /// The files are from an earlier build. This run did not replace them.
    Stale,
    /// Writing was interrupted, so old and new files may be mixed.
    Incomplete,
}

/// The output of `build`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Output {
    /// Absent when no build has written anything.
    pub state: Option<OutputState>,
    /// Files written by this run.
    pub written: Vec<String>,
    /// Files an earlier build wrote that this one no longer produces. They are still on disk.
    pub orphaned: Vec<String>,
}

/// The machine-readable report.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    /// Version of this format.
    pub schema_version: u32,
    /// Name of the tool.
    pub tool: String,
    /// Version of the tool.
    pub tool_version: String,
    /// The compiler used.
    pub backend: BackendIdentity,
    /// The policy applied.
    pub policy: Policy,
    /// The command; absent when the command line was not understood.
    pub command: Option<&'static str>,
    /// How it ended.
    pub status: Status,
    /// Whether the project passed with nothing accepted: no exception and no baseline.
    pub strict: bool,
    /// Why no verdict was reached, when `status` is `error`. If parts of the analysis are missing, the first of them.
    pub error: Option<String>,
    /// Every part of the analysis that is missing. There is never a verdict if there is one.
    pub incomplete: Vec<Incomplete>,
    /// Totals.
    pub summary: Summary,
    /// Identifies the sources and configuration that were verified; absent when not all were.
    pub snapshot: Option<String>,
    /// Every project, in the order it was verified.
    pub projects: Vec<Project>,
    /// Sources near the project that no checked project includes.
    pub uncovered: Vec<String>,
    /// Every diagnostic, by file and position.
    pub diagnostics: Vec<Diagnostic>,
    /// Every exception and baseline entry that was used.
    pub accepted: Vec<Accepted>,
    /// Every function whose promises were left alone because it is approved to handle their failure.
    pub handled_promises: Vec<AcceptedFunction>,
    /// Errors that approved type tests expected and got.
    pub expected_errors: Vec<ExpectedError>,
    /// The output of `build`.
    pub output: Output,
}

impl Report {
    /// An empty report with the given status.
    #[must_use]
    pub fn new(tool: &str, tool_version: &str, backend: BackendIdentity, status: Status) -> Self {
        let fingerprint = policy::fingerprint(&backend);
        Self {
            schema_version: SCHEMA_VERSION,
            tool: tool.to_owned(),
            tool_version: tool_version.to_owned(),
            backend,
            policy: Policy {
                version: policy::VERSION,
                effective_fingerprint: fingerprint.clone(),
                fingerprint,
                ..Policy::default()
            },
            command: None,
            status,
            strict: false,
            error: None,
            incomplete: Vec::new(),
            summary: Summary::default(),
            snapshot: None,
            projects: Vec::new(),
            uncovered: Vec::new(),
            diagnostics: Vec::new(),
            accepted: Vec::new(),
            handled_promises: Vec::new(),
            expected_errors: Vec::new(),
            output: Output::default(),
        }
    }

    /// Adds diagnostics and used entries, and counts them.
    #[must_use]
    pub fn with_results(mut self, diagnostics: Vec<Diagnostic>, accepted: Acceptances) -> Self {
        let Acceptances { entries: mut accepted, mut functions } = accepted;
        accepted.retain(|entry| !entry.locations.is_empty());
        functions.retain(|entry| !entry.locations.is_empty());
        // One violation can involve several functions.
        let left_alone = functions.iter().flat_map(|entry| &entry.locations).collect::<BTreeSet<_>>().len();
        let errors = diagnostics.iter().filter(|diagnostic| diagnostic.severity == Severity::Error).count();
        let used = |source| {
            accepted
                .iter()
                .filter(|entry| entry.source == source)
                .fold(0_usize, |total, entry| total.saturating_add(entry.locations.len()))
        };
        self.summary = Summary {
            errors,
            warnings: diagnostics.len().saturating_sub(errors),
            excepted: used(Source::Exception).saturating_add(left_alone),
            baselined: used(Source::Baseline),
        };
        self.diagnostics = diagnostics;
        self.accepted = accepted;
        self.handled_promises = functions;
        self
    }

    /// Takes the verdict back, because of what is missing. What was found stays in the report.
    #[must_use]
    pub fn without_verdict(mut self, missing: impl IntoIterator<Item = Incomplete>) -> Self {
        self.incomplete.extend(missing);
        self.status = Status::Error;
        self.strict = false;
        self.snapshot = None;
        // Some of the errors that type tests expect may not have been looked for.
        self.expected_errors.clear();
        self.error = self.incomplete.first().map(|first| match self.incomplete.len().saturating_sub(1) {
            0 => first.to_string(),
            more => format!("{first} (and {more} more in `incomplete`)"),
        });
        self
    }

    /// The report as indented JSON.
    ///
    /// # Errors
    /// When serialization fails.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }
}
