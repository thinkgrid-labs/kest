//! Verifies a project and everything it references.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use kest_core::exceptions::{Ledger, absolute};
use kest_core::graph::{MAX_PROJECTS, build_order};
use kest_core::policy::{self, ProjectResult};
use kest_core::{
    BackendError, Description, Diagnostic, Input, Mode, Mount, Project, ProjectRequest, ProjectStatus, Rule,
    sha256_list,
};

use crate::supervisor::Engine;
use crate::worker::VerifyRequest;

/// What to verify.
pub(crate) struct Target {
    /// Absolute, `/`-separated.
    pub(crate) working_directory: String,
    /// Absolute, `/`-separated path of the root config.
    pub(crate) config: String,
    /// Absolute paths of the approved type tests.
    pub(crate) type_tests: Vec<String>,
    /// Whether to compile.
    pub(crate) build: bool,
    /// Whether to find out which errors each project has without the policy.
    pub(crate) needs_own_errors: bool,
}

/// What was found in all projects.
#[derive(Default)]
pub(crate) struct Results {
    pub(crate) projects: Vec<Project>,
    pub(crate) verified: Vec<ProjectResult>,
    /// Problems with the projects as a whole.
    pub(crate) problems: Vec<Diagnostic>,
    /// Compiled files of every project that passed.
    pub(crate) artifacts: Vec<Mount>,
    /// Whether every project was analyzed.
    pub(crate) complete: bool,
    inputs: Inputs,
}

/// Every file read, by any worker.
#[derive(Default)]
struct Inputs(BTreeMap<String, String>);

impl Inputs {
    /// Adds what one worker read. Two workers must have seen the same file.
    fn add(&mut self, inputs: Vec<Input>) -> Result<(), BackendError> {
        for Input { path, sha256 } in inputs {
            if self.0.get(&path).is_some_and(|known| *known != sha256) {
                let reason = format!("`{path}` changed while the projects were being checked; run the command again");
                return Err(BackendError::Failed(reason));
            }
            self.0.insert(path, sha256);
        }
        Ok(())
    }
}

impl Results {
    /// Identifies everything that was read. Paths are relative to `base`, so a copy of the project elsewhere has the same
    /// identity, unless it uses files outside of it.
    pub(crate) fn snapshot(&self, base: &str) -> String {
        let named = self.inputs.0.iter().map(|(path, digest)| {
            let path = absolute("", path);
            (kest_core::exceptions::relative(base, &path), digest)
        });
        let sorted: BTreeSet<(String, &String)> = named.collect();
        sha256_list(sorted.iter().flat_map(|(path, digest)| [path.as_str(), digest.as_str()]))
    }

    fn problem(&mut self, message: String) {
        self.problems.push(Diagnostic::new(Rule::UnsupportedProject, message, None, None, ""));
    }
}

/// `path` as reported: relative to the working directory when inside it.
pub(crate) fn shown(path: &str, working_directory: &str) -> String {
    let path = absolute(working_directory, path);
    let inside = path.strip_prefix(working_directory).and_then(|rest| rest.strip_prefix('/')).map(str::to_owned);
    inside.unwrap_or(path)
}

impl Target {
    fn show(&self, path: &str) -> String {
        shown(path, &self.working_directory)
    }

    fn request(&self, config: &str) -> ProjectRequest {
        ProjectRequest {
            working_directory: PathBuf::from(&self.working_directory),
            config_file: PathBuf::from(config),
            mode: Mode::Enforced,
            mounts: Vec::new(),
            masked: Vec::new(),
            type_tests: self.type_tests.clone(),
        }
    }

    /// Reads the root config and every config it leads to. A reference that leads nowhere is a problem.
    fn describe_all(
        &self,
        engine: &mut dyn Engine,
        results: &mut Results,
    ) -> Result<BTreeMap<String, Description>, BackendError> {
        let mut described = BTreeMap::new();
        let mut waiting = vec![self.config.clone()];
        while let Some(config) = waiting.pop() {
            if described.contains_key(&config) {
                continue;
            }
            if described.len() >= MAX_PROJECTS {
                return Err(BackendError::LimitExceeded(format!("more than {MAX_PROJECTS} referenced projects")));
            }
            let description = engine.describe(&self.request(&config));
            let mut description = description.map_err(|error| error.in_project(&self.show(&config)))?;
            results.inputs.add(std::mem::take(&mut description.inputs))?;
            for reference in &mut description.references {
                *reference = absolute("", reference);
                if Path::new(reference).is_file() {
                    waiting.push(reference.clone());
                } else {
                    let (from, to) = (self.show(&config), self.show(reference));
                    results.problem(format!("`{from}` references `{to}`, which does not exist"));
                }
            }
            described.insert(config, description);
        }
        Ok(described)
    }

    /// Verifies every project, each after the ones it references. `ledger` learns which errors projects have of their
    /// own.
    pub(crate) fn verify(
        &self,
        engine: &mut dyn Engine,
        ledger: &mut Ledger,
        staging: &Path,
    ) -> Result<Results, BackendError> {
        let mut results = Results::default();
        let described = self.describe_all(engine, &mut results)?;
        let references = described.iter().map(|(config, one)| (config.clone(), one.references.clone())).collect();
        let order = match build_order(&references, &self.config) {
            Ok(order) => order,
            Err(cycle) => {
                let cycle: Vec<String> = cycle.iter().map(|config| format!("`{}`", self.show(config))).collect();
                results.problem(format!("project references form a cycle: {}", cycle.join(" -> ")));
                return Ok(results);
            }
        };
        if !results.problems.is_empty() {
            return Ok(results);
        }
        if self.build && described.values().all(|one| one.no_emit || is_solution(one)) {
            results.problem(format!(
                "`noEmit` is set, so `build` has nothing to write; use `check`, or a config that emits (in `{}`)",
                self.show(&self.config)
            ));
        }
        results.complete = true;
        let needed: BTreeSet<&String> = described.values().flat_map(|one| &one.references).collect();
        let mut available: BTreeMap<&String, Available> = BTreeMap::new();
        for (index, config) in order.iter().enumerate() {
            let Some(one) = described.get(config) else { continue };
            let before = Available::union(one.references.iter().map(|reference| available.get(reference)));
            let (status, files, after) = if is_solution(one) {
                results.problems.extend(policy::diagnose_all(&one.findings));
                (ProjectStatus::Solution, 0, before)
            } else if let Some(before) = before {
                let mut project = self.request(config);
                project.mounts = before.mounts.values().cloned().collect();
                project.masked = before.masked.iter().cloned().collect();
                self.learn_own_errors(engine, &project, ledger, &mut results)?;
                let request = VerifyRequest {
                    project,
                    ledger: ledger.clone(),
                    build: self.build && !one.no_emit,
                    has_dependents: needed.contains(config),
                    staging: staging.to_owned(),
                    prefix: index.to_string(),
                };
                let verified = engine.verify(request).map_err(|error| error.in_project(&self.show(config)))?;
                results.inputs.add(verified.inputs)?;
                let after = verified.declarations.map(|mounts| before.with(mounts, &one.output_directories));
                let files = verified.analysis.coverage.project_files.len();
                self.refuse_type_tests(config, one, &verified.analysis.coverage.project_files, &mut results);
                results.artifacts.extend(verified.artifacts);
                results.verified.push(ProjectResult { analysis: verified.analysis, passed: verified.passed });
                (if verified.passed { ProjectStatus::Passed } else { ProjectStatus::Failed }, files, after)
            } else {
                results.complete = false;
                (ProjectStatus::Blocked, 0, None)
            };
            if let Some(after) = after {
                available.insert(config, after);
            }
            let references = one.references.iter().map(|reference| self.show(reference)).collect();
            results.projects.push(Project { config: self.show(config), status, files, references });
        }
        self.check_destinations(&mut results);
        Ok(results)
    }

    fn learn_own_errors(
        &self,
        engine: &mut dyn Engine,
        project: &ProjectRequest,
        ledger: &mut Ledger,
        results: &mut Results,
    ) -> Result<(), BackendError> {
        if !self.needs_own_errors {
            return Ok(());
        }
        let request = VerifyRequest {
            project: ProjectRequest { mode: Mode::AsConfigured, ..project.clone() },
            ledger: Ledger::default(),
            build: false,
            has_dependents: false,
            staging: PathBuf::new(),
            prefix: String::new(),
        };
        let config = self.show(&project.config_file.to_string_lossy());
        let verified = engine.verify(request).map_err(|error| error.in_project(&config))?;
        if verified.analysis.coverage.truncated {
            return Err(BackendError::LimitExceeded("too many compiler errors to compare".to_owned()));
        }
        results.inputs.add(verified.inputs)?;
        ledger.exclude(verified.analysis.findings.into_iter().filter_map(|finding| finding.location));
        Ok(())
    }

    /// Type tests contain wrong code on purpose, so a project that writes output must not include them.
    fn refuse_type_tests(&self, config: &str, one: &Description, files: &[String], results: &mut Results) {
        if !self.build || one.no_emit {
            return;
        }
        for file in files.iter().filter(|file| self.type_tests.contains(&absolute("", file))) {
            let (file, config) = (self.show(file), self.show(config));
            results.problem(format!("`{file}` is a type test and can only be checked; exclude it from `{config}`"));
        }
    }

    /// Two projects must not write one file, and no output may replace something that was read.
    fn check_destinations(&self, results: &mut Results) {
        let mut taken = BTreeSet::new();
        let mut clashes = Vec::new();
        for artifact in &results.artifacts {
            let path = self.show(&artifact.path);
            if !taken.insert(&artifact.path) {
                clashes.push(format!("two projects write `{path}`; give each its own `outDir`"));
            } else if results.inputs.0.contains_key(&artifact.path) {
                clashes.push(format!("`{path}` would be overwritten, but it is also an input; change `outDir`"));
            }
        }
        for clash in clashes {
            results.problem(clash);
        }
    }
}

/// Whether a config only gathers other projects.
fn is_solution(one: &Description) -> bool {
    one.root_files == 0 && !one.references.is_empty()
}

/// What a project makes visible to the projects that reference it: its own declarations and those it was checked with.
#[derive(Clone, Default)]
struct Available {
    mounts: BTreeMap<String, Mount>,
    masked: BTreeSet<String>,
}

impl Available {
    /// Everything of `projects`. Absent when one of them has no declarations to offer.
    fn union<'a>(projects: impl Iterator<Item = Option<&'a Self>>) -> Option<Self> {
        let mut all = Self::default();
        for project in projects {
            let project = project?;
            all.mounts.extend(project.mounts.clone());
            all.masked.extend(project.masked.iter().cloned());
        }
        Some(all)
    }

    fn with(mut self, mounts: Vec<Mount>, directories: &[String]) -> Self {
        let declarations = mounts
            .into_iter()
            .filter(|mount| [".d.ts", ".d.mts", ".d.cts"].iter().any(|extension| mount.path.ends_with(extension)));
        self.mounts.extend(declarations.map(|mount| (mount.path.clone(), mount)));
        self.masked.extend(directories.iter().cloned());
        self
    }
}
