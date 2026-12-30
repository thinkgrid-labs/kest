//! Runs a command and turns the outcome into output and an exit code.

use std::collections::BTreeSet;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use kest_backend_tsrs::TsrsBackend;
use kest_core::exceptions::{
    self, Acceptances, Accepted, BASELINE_FILE, EXCEPTIONS_FILE, Ledger, Loaded, Source, Terms, absolute, unauthorized,
};
use kest_core::policy::{self, Conclusion, ProjectResult};
use kest_core::{
    BackendIdentity, Cause, CompilerBackend as _, Date, Diagnostic, Gap, Incomplete, LineIndex, OutputState, Report,
    Rule, Severity, Status, render_human, sha256, sha256_list,
};

use crate::args::{self, Args, Baseline, Command, Format, Options};
use crate::commit::{self, Store};
use crate::project::{Results, Target, shown};
use crate::supervisor::{Engine, Workers};
use crate::{coverage, explain, init};

/// The one place the tool's name comes from is the package name in `Cargo.toml`.
const TOOL: &str = env!("CARGO_PKG_NAME");
const VERSION: &str = env!("CARGO_PKG_VERSION");

const EXIT_VIOLATIONS: u8 = 1;
pub(crate) const EXIT_USAGE: u8 = 2;
/// A mandatory check did not finish, so there is no verdict. This comes before violations: what was found is reported, but
/// nobody knows whether it is everything.
pub(crate) const EXIT_NO_VERDICT: u8 = 3;

/// Largest exceptions or baseline file read.
const MAX_POLICY_FILE: u64 = 64 << 20;
/// Uncovered files named in a warning.
const NAMED_FILES: usize = 3;

/// Why a command ended without a report on the project.
enum Stop {
    /// The command line or environment is wrong.
    Usage(String),
    /// The toolchain could not finish.
    NoVerdict(String),
}

/// Something that belongs to no check went wrong.
fn failure(reason: String) -> Incomplete {
    Incomplete { project: None, gap: Gap::new([], Cause::Failed, reason) }
}

/// Runs the process's command line.
pub(crate) fn main() -> ExitCode {
    let (format, args) = args::parse(std::env::args_os().skip(1));
    let backend = TsrsBackend.identity();
    let (report, code) = match args {
        Err(message) => (stopped(&backend, message), EXIT_USAGE),
        Ok(Args { command: Command::Version, .. }) => return print(&version(&backend), 0),
        Ok(Args { command: Command::Help, .. }) => return print(&usage(), 0),
        Ok(Args { command: Command::Explain(code), .. }) => match explain::explain(&code) {
            Ok(text) if format == Format::Human => return print(&text.to_human(), 0),
            Ok(text) => return print_json(serde_json::to_string_pretty(&text), 0),
            Err(message) => (stopped(&backend, message), EXIT_USAGE),
        },
        Ok(Args { command: Command::Init, options, .. }) => match init::init(options.project.as_deref()) {
            Ok(path) if format == Format::Human => {
                let text = format!("wrote {}\nPut your code in `src`, then run `{TOOL} check`.\n", path.display());
                return print(&text, 0);
            }
            Ok(path) => return print_json(serde_json::to_string_pretty(&serde_json::json!({ "written": [path] })), 0),
            Err(message) => (stopped(&backend, message), EXIT_USAGE),
        },
        Ok(args) => execute(&mut Workers::new(args.limits), &backend, &args),
    };
    match format {
        Format::Human => print(&render_human(&report), code),
        Format::Json => print_json(report.to_json(), code),
    }
}

fn print_json(json: serde_json::Result<String>, code: u8) -> ExitCode {
    match json {
        Ok(json) => print(&(json + "\n"), code),
        Err(error) => print(&format!("error: cannot write the report: {error}\n"), EXIT_NO_VERDICT),
    }
}

fn print(text: &str, code: u8) -> ExitCode {
    let mut out = std::io::stdout().lock();
    // A report nobody received must not look like a pass.
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => ExitCode::from(code),
        Err(_) => ExitCode::from(code.max(EXIT_NO_VERDICT)),
    }
}

fn version(backend: &BackendIdentity) -> String {
    format!(
        "{TOOL} {VERSION} (policy {}, {} {}, TypeScript {})\npolicy fingerprint {}\n",
        policy::VERSION,
        backend.name,
        backend.version,
        backend.typescript_version,
        policy::fingerprint(backend)
    )
}

fn usage() -> String {
    format!(
        "Usage: {TOOL} <command> [options]\n\
         \n\
         check             verify the project and every project it references\n\
         build             verify, then compile; writes nothing unless everything passes\n\
         init              write a first tsconfig.json; never changes an existing one\n\
         baseline          record existing violations in {BASELINE_FILE}, to adopt the tool step by step\n\
         explain <code>    describe a rule, such as ANY001 or TS2322\n\
         \n\
         -p, --project <path>     tsconfig.json or its directory (default: the current directory)\n\
         --format <human|json>    how to print the report\n\
         --timeout <seconds>      stop after this time (default: 600)\n\
         --memory <MiB>           stop when the compiler uses more (default: 4096)\n\
         \n\
         check and build:\n\
         --migration              accept what {BASELINE_FILE} records; never a strict pass\n\
         --require-coverage       fail when a source file belongs to no checked project\n\
         --trusted <directory>    fail on exceptions that the copies in this directory do not contain\n\
         --expect-policy <hash>   fail unless the built-in policy has this fingerprint (see --version)\n\
         \n\
         baseline:\n\
         --owner <who> --reason <text> --expires <YYYY-MM-DD>    write a first baseline\n\
         --shrink                                                remove what is fixed; never adds\n\
         \n\
         Exit codes: 0 passed, 1 violations, 2 usage error, 3 no verdict (a check did not finish; it can have found\n\
         violations as well)\n\
         Guides: https://github.com/thinkgrid-labs/kest#documentation\n"
    )
}

fn stopped(backend: &BackendIdentity, message: String) -> Report {
    Report { error: Some(message), ..Report::new(TOOL, VERSION, backend.clone(), Status::Error) }
}

fn execute(engine: &mut dyn Engine, backend: &BackendIdentity, args: &Args) -> (Report, u8) {
    let name = match args.command {
        Command::Build => "build",
        Command::Baseline(_) => "baseline",
        _ => "check",
    };
    let (mut report, code) = match Run::new(backend, args).and_then(|run| run.execute(engine)) {
        Ok(done) => done,
        Err(Stop::Usage(message)) => (stopped(backend, message), EXIT_USAGE),
        Err(Stop::NoVerdict(message)) => (stopped(backend, message), EXIT_NO_VERDICT),
    };
    report.command = Some(name);
    report.policy.full_coverage_required = args.options.require_coverage;
    (report, code)
}

/// One verification.
struct Run<'a> {
    backend: &'a BackendIdentity,
    command: &'a Command,
    options: &'a Options,
    working_directory: String,
    /// Absolute path of the root config.
    config: String,
    /// The directory it is in, where the policy files are.
    base: String,
    files: PolicyFiles,
}

impl<'a> Run<'a> {
    fn new(backend: &'a BackendIdentity, args: &'a Args) -> Result<Self, Stop> {
        let options = &args.options;
        let fingerprint = policy::fingerprint(backend);
        if let Some(expected) = options.expected_policy.as_ref().filter(|expected| **expected != fingerprint) {
            return Err(Stop::NoVerdict(format!(
                "the built-in policy is not the expected one: `--expect-policy` names {expected}, and {TOOL} {VERSION} has \
                 {fingerprint}. Either another version is installed, or the expected value is out of date. Whoever \
                 maintains the check decides which"
            )));
        }
        let (working_directory, config) = locate(options.project.as_deref()).map_err(Stop::Usage)?;
        let base = config.rsplit_once('/').map_or("", |(base, _)| base).to_owned();
        let wants_baseline = options.migration || matches!(args.command, Command::Baseline(Baseline::Shrink));
        let files = PolicyFiles::load(&base, wants_baseline, options.trusted.as_deref(), &working_directory)?;
        Ok(Self { backend, command: &args.command, options, working_directory, config, base, files })
    }

    fn store(&self) -> Store {
        let name = self.config.rsplit('/').next().unwrap_or("tsconfig.json");
        Store::new(TOOL, &self.base, name)
    }

    fn execute(&self, engine: &mut dyn Engine) -> Result<(Report, u8), Stop> {
        let outcome = self.verify(engine);
        if !matches!(self.command, Command::Build) || matches!(&outcome, Ok((_, 0))) {
            return outcome;
        }
        // The sources may have changed since the last build, and nothing replaced its output.
        let state = match self.store().mark_stale() {
            Ok(state) => state,
            Err(reason) => {
                let (mut report, _) = outcome?;
                report.output.state = Some(OutputState::Stale);
                return Ok((report.without_verdict([failure(reason)]), EXIT_NO_VERDICT));
            }
        };
        match outcome {
            Ok((mut report, code)) => {
                report.output.state = state;
                Ok((report, code))
            }
            Err(Stop::NoVerdict(message)) if state.is_some() => {
                Err(Stop::NoVerdict(format!("{message}. The output on disk is not from this run")))
            }
            Err(stop) => Err(stop),
        }
    }

    fn verify(&self, engine: &mut dyn Engine) -> Result<(Report, u8), Stop> {
        let build = matches!(self.command, Command::Build);
        let mut ledger = Ledger::new(&self.working_directory, &self.files.loaded);
        let creates_baseline = matches!(self.command, Command::Baseline(Baseline::Create(_)));
        let target = Target {
            working_directory: self.working_directory.clone(),
            config: self.config.clone(),
            type_tests: self.files.loaded.type_tests.iter().map(|test| test.path.clone()).collect(),
            build,
            needs_own_errors: creates_baseline || ledger.covers_compiler_errors(),
        };
        // Private to this user, and removed on every way out.
        let staging = tempfile::Builder::new()
            .prefix(TOOL)
            .tempdir()
            .map_err(|error| Stop::NoVerdict(format!("cannot create a temporary directory: {error}")))?;
        let mut results = target.verify(engine, &mut ledger, staging.path());

        let mut problems = self.files.loaded.problems.clone();
        problems.extend(self.files.unauthorized.iter().cloned());
        problems.append(&mut results.problems);
        let mut uncovered = Vec::new();
        // A check that did not run finds nothing, which does not make the approval of a test unused.
        if results.missing.is_empty() && policy::incomplete_projects(&results.verified).is_empty() {
            problems.extend(self.unused_type_tests(&results));
        }
        // A project that could not be loaded has already failed, and which files it includes is not known.
        let loaded = |project: &ProjectResult| !project.analysis.coverage.completed.is_empty();
        if results.missing.is_empty() && results.verified.iter().all(loaded) {
            match self.uncovered(&results, &ledger, &mut problems) {
                Ok(files) => uncovered = files,
                Err(reason) => results.missing.push(failure(reason)),
            }
        }
        let missing = std::mem::take(&mut results.missing);
        let conclusion = policy::conclude(&results.verified, problems, &ledger, missing);
        let mut report = self.report(&results, uncovered);
        match (self.command, conclusion) {
            (Command::Baseline(baseline), conclusion) => self.write_baseline(baseline, report, conclusion, &ledger),
            (_, Conclusion { diagnostics, accepted, incomplete, approval: None }) => {
                report.expected_errors.clear();
                let report = report.with_results(diagnostics, accepted);
                if incomplete.is_empty() {
                    Ok((report, EXIT_VIOLATIONS))
                } else {
                    Ok((report.without_verdict(incomplete), EXIT_NO_VERDICT))
                }
            }
            (_, Conclusion { diagnostics, accepted, approval: Some(approval), .. }) => {
                let mut report = report.with_results(diagnostics, accepted);
                report.status = if report.summary.baselined > 0 { Status::Migration } else { Status::Passed };
                report.strict = report.summary.baselined == 0 && report.summary.excepted == 0;
                let snapshot = results.snapshot(&self.base);
                if build {
                    let fingerprint = &report.policy.effective_fingerprint;
                    let orphans = self
                        .store()
                        .commit(&approval, &results.artifacts, report.status, fingerprint, &snapshot)
                        .map_err(Stop::NoVerdict)?;
                    report.output.state = Some(OutputState::Current);
                    report.output.orphaned = self.show_all(orphans.iter());
                    report.output.written = self.show_all(results.artifacts.iter().map(|artifact| &artifact.path));
                    report.output.written.sort();
                }
                report.snapshot = Some(snapshot);
                Ok((report, 0))
            }
        }
    }

    fn show_all<'b>(&self, paths: impl Iterator<Item = &'b String>) -> Vec<String> {
        paths.map(|path| shown(path, &self.working_directory)).collect()
    }

    /// A report on what was found, without the verdict.
    fn report(&self, results: &Results, uncovered: Vec<String>) -> Report {
        let mut report = Report::new(TOOL, VERSION, self.backend.clone(), Status::Failed);
        let policy = &mut report.policy;
        policy.exceptions.clone_from(&self.files.exceptions);
        policy.baseline.clone_from(&self.files.baseline);
        policy.full_coverage_required = self.options.require_coverage;
        policy.trusted = self.options.trusted.is_some();
        policy.effective_fingerprint = sha256_list([
            policy.fingerprint.as_str(),
            policy.exceptions.as_deref().unwrap_or_default(),
            policy.baseline.as_deref().unwrap_or_default(),
            if policy.full_coverage_required { "full coverage" } else { "" },
        ]);
        report.projects.clone_from(&results.projects);
        report.uncovered = uncovered;
        let expected = results.verified.iter().flat_map(|project| &project.analysis.expected_errors).cloned();
        report.expected_errors = expected.collect::<BTreeSet<_>>().into_iter().collect();
        report
    }

    /// Approved type tests that test nothing. Their approval would hide it when someone uses the file for more.
    fn unused_type_tests(&self, results: &Results) -> Vec<Diagnostic> {
        let coverage = || results.verified.iter().map(|project| &project.analysis);
        let used: BTreeSet<String> = coverage()
            .flat_map(|analysis| &analysis.expected_errors)
            .map(|error| absolute(&self.working_directory, &error.file))
            .collect();
        // A test whose expectation was not met has already been reported.
        let reported: BTreeSet<String> = coverage()
            .flat_map(|analysis| &analysis.findings)
            .filter(|finding| finding.kind == kest_core::FindingKind::TypeTest)
            .filter_map(|finding| finding.location.as_ref())
            .map(|location| absolute(&self.working_directory, &location.file))
            .collect();
        let unused = self.files.loaded.type_tests.iter();
        let unused = unused.filter(|test| !used.contains(&test.path) && !reported.contains(&test.path));
        unused
            .map(|test| {
                let file = &test.file;
                let message = format!("`{EXCEPTIONS_FILE}`: type test `{file}` is not checked or expects no error");
                Diagnostic::new(Rule::UnusedException, message, None, None, "")
            })
            .collect()
    }

    /// Finds sources that no project checks. They become errors if the run requires full coverage, and one warning
    /// otherwise.
    fn uncovered(
        &self,
        results: &Results,
        ledger: &Ledger,
        problems: &mut Vec<Diagnostic>,
    ) -> Result<Vec<String>, String> {
        let coverage = || results.verified.iter().map(|project| &project.analysis.coverage);
        let covered: BTreeSet<&str> = coverage().flat_map(|one| &one.project_files).map(String::as_str).collect();
        let mut files = coverage::uncovered(&self.base, &covered)?;
        files.extend(coverage().flat_map(|one| &one.foreign_sources).cloned());
        files.sort();
        files.dedup();
        let files = self.show_all(files.iter());
        let report = |file: &String| {
            let message = format!("`{file}` is not part of any checked project");
            Diagnostic::new(Rule::UncoveredSource, message, Some(LineIndex::new("").location(file, 0, 0)), None, "")
        };
        let all: Vec<Diagnostic> = files.iter().map(report).collect();
        if self.options.require_coverage {
            problems.extend(all);
            return Ok(files);
        }
        let (standing, _) = ledger.apply(all.clone());
        // Those that an exception accepts are still passed on, so that the entry counts as used.
        problems.extend(all.into_iter().filter(|one| !standing.contains(one)));
        if !standing.is_empty() {
            let named: Vec<String> = standing
                .iter()
                .filter_map(|one| one.location.as_ref())
                .take(NAMED_FILES)
                .map(|location| format!("`{}`", location.file))
                .collect();
            let message = format!(
                "{} source file(s) are not part of any checked project: {}{}",
                standing.len(),
                named.join(", "),
                if standing.len() > NAMED_FILES { ", ... (all are listed with `--format json`)" } else { "" }
            );
            problems.push(Diagnostic::new(Rule::UncoveredSource, message, None, None, "").as_warning());
        }
        Ok(files)
    }

    fn write_baseline(
        &self,
        action: &Baseline,
        report: Report,
        conclusion: Conclusion,
        ledger: &Ledger,
    ) -> Result<(Report, u8), Stop> {
        let Conclusion { diagnostics, accepted, incomplete, .. } = conclusion;
        let path = PathBuf::from(&self.base).join(BASELINE_FILE);
        if !incomplete.is_empty() {
            // Part of the violations is unknown, and a baseline without them would be useless.
            return Ok((report.with_results(diagnostics, accepted).without_verdict(incomplete), EXIT_NO_VERDICT));
        }
        let (baseline, rest) = match action {
            Baseline::Create(terms) => {
                terms.validate(Date::today()).map_err(Stop::Usage)?;
                if path.exists() {
                    let message = format!("`{BASELINE_FILE}` already exists; use `--shrink` to remove what is fixed");
                    return Err(Stop::Usage(message));
                }
                let (errors, mut rest): (Vec<_>, Vec<_>) =
                    diagnostics.into_iter().partition(|one| one.severity == Severity::Error);
                let (baseline, refused) = ledger.baseline(errors, &self.base, terms.clone());
                rest.extend(refused);
                (baseline, rest)
            }
            Baseline::Shrink => {
                let terms: Terms = self.files.baseline_terms.clone().ok_or_else(|| {
                    Stop::Usage(format!("there is no usable `{BASELINE_FILE}` beside the project configuration"))
                })?;
                let leftover: Vec<Diagnostic> = accepted
                    .entries
                    .iter()
                    .filter(|entry| entry.source == Source::Baseline)
                    .filter_map(Accepted::unused)
                    .collect();
                let rest = diagnostics.into_iter().filter(|one| !leftover.contains(one)).collect();
                (exceptions::Baseline::shrunk(terms, &accepted.entries), rest)
            }
        };
        let text = baseline.to_json().map_err(|error| Stop::NoVerdict(format!("cannot write a baseline: {error}")))?;
        commit::replace(&path, text.as_bytes()).map_err(Stop::NoVerdict)?;
        let mut report = report.with_results(rest, Acceptances::default());
        report.summary.baselined = baseline.total();
        report.output.written = vec![shown(&path.to_string_lossy(), &self.working_directory)];
        if report.summary.errors == 0 {
            report.status = Status::Migration;
            return Ok((report, 0));
        }
        report.error = Some("the errors above cannot be part of a baseline; fix them first".to_owned());
        Ok((report, EXIT_VIOLATIONS))
    }
}

/// What the files beside the project accept.
struct PolicyFiles {
    loaded: Loaded,
    /// Terms of the baseline, if it was read and is in force.
    baseline_terms: Option<Terms>,
    /// Digest of the exceptions file.
    exceptions: Option<String>,
    /// Digest of the baseline.
    baseline: Option<String>,
    /// Entries that the trusted copies do not contain.
    unauthorized: Vec<Diagnostic>,
}

impl PolicyFiles {
    fn load(base: &str, with_baseline: bool, trusted: Option<&Path>, working_directory: &str) -> Result<Self, Stop> {
        let today = Date::today();
        let read = |directory: &str| -> Result<(Loaded, Option<String>, Option<String>), Stop> {
            let exceptions = read_policy_file(directory, EXCEPTIONS_FILE)?;
            let baseline = if with_baseline { read_policy_file(directory, BASELINE_FILE)? } else { None };
            // Both copies describe files of this project, wherever the copies are.
            let mut loaded = Loaded::default();
            if let Some(text) = &exceptions {
                loaded = exceptions::load_exceptions(text, base, today);
            }
            if let Some(text) = &baseline {
                let more = exceptions::load_baseline(text, base, today);
                loaded.allowances.extend(more.allowances);
                loaded.problems.extend(more.problems);
                loaded.baseline_terms = more.baseline_terms;
            }
            let digest = |text: Option<String>| text.map(|text| sha256(text.as_bytes()));
            Ok((loaded, digest(exceptions), digest(baseline)))
        };
        let (loaded, exceptions, baseline) = read(base)?;
        let mut files =
            Self { baseline_terms: loaded.baseline_terms.clone(), loaded, exceptions, baseline, unauthorized: vec![] };
        if let Some(trusted) = trusted {
            let trusted = absolute(working_directory, &trusted.to_string_lossy());
            let same = std::fs::canonicalize(&trusted).ok() == std::fs::canonicalize(base).ok();
            if !Path::new(&trusted).is_dir() || same {
                let message = "`--trusted` must name a directory with approved copies, not the project's own files";
                return Err(Stop::Usage(message.to_owned()));
            }
            // An approved entry that has expired is reported for the project itself, if it is still there.
            files.unauthorized = unauthorized(&files.loaded, &read(&trusted)?.0);
        }
        Ok(files)
    }
}

fn read_policy_file(directory: &str, name: &str) -> Result<Option<String>, Stop> {
    let path = Path::new(directory).join(name);
    let fail = |reason: &dyn std::fmt::Display| Stop::NoVerdict(format!("cannot read `{}`: {reason}", path.display()));
    // To open a pipe or a terminal would wait for ever, and no limit is watched here.
    let is_special = std::fs::metadata(&path).is_ok_and(|data| !data.is_file() && !data.is_dir());
    if is_special {
        return Err(fail(&"it is not a regular file"));
    }
    let file = match std::fs::File::open(&path) {
        Ok(file) => file,
        // A link that leads nowhere is a file someone meant to be there.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && path.symlink_metadata().is_err() => {
            return Ok(None);
        }
        Err(error) => return Err(fail(&error)),
    };
    let mut text = String::new();
    file.take(MAX_POLICY_FILE.saturating_add(1)).read_to_string(&mut text).map_err(|error| fail(&error))?;
    if u64::try_from(text.len()).is_ok_and(|length| length <= MAX_POLICY_FILE) {
        Ok(Some(text))
    } else {
        Err(fail(&"the file is too large"))
    }
}

/// The working directory and the project's config file, both absolute.
fn locate(project: Option<&Path>) -> Result<(String, String), String> {
    let working_directory =
        std::env::current_dir().map_err(|error| format!("cannot read the working directory: {error}"))?;
    let given = working_directory.join(project.unwrap_or(Path::new("")));
    let config_file = if given.is_dir() { given.join("tsconfig.json") } else { given };
    if !config_file.is_file() {
        let missing = format!("no project configuration at `{}`", config_file.display());
        if project.is_some() {
            return Err(missing);
        }
        // Only named, not used: which project is checked must not depend on what lies above it.
        let above = working_directory.ancestors().skip(1).find(|above| above.join("tsconfig.json").is_file());
        return Err(match above {
            Some(above) => {
                format!("{missing}; there is one in `{}`: run {TOOL} there or name it with `-p`", above.display())
            }
            None => format!("{missing}; name one with `-p <path>`, or write a first one with `{TOOL} init`"),
        });
    }
    let text = |path: &Path| {
        path.to_str().map(|path| absolute("", path)).ok_or_else(|| format!("`{}` is not valid UTF-8", path.display()))
    };
    Ok((text(&working_directory)?, text(&config_file)?))
}

#[cfg(test)]
mod tests;
