//! One project loaded into tsrs.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use kest_core::policy::{EmitApproval, LockedFlag};
use kest_core::{
    Analysis, Artifact, ArtifactSink, BackendError, Cause, Check, Compiled, DeclarationSink, Description, Finding,
    FindingKind, Gap, Input, Mode, ProjectRequest, ProvisionalDeclaration, Session, keep_most_important,
};
use tsrs_ast::{Kind, Node, SourceFile};
use tsrs_compiler::projectreferencefilemapper::resolution_host_for;
use tsrs_compiler::{Checker, Context, EmitOnly, EmitOptions, Program, ProgramOptions, WriteFileData};
use tsrs_core::{CompilerOptions, P, RESOLUTION_MODE_COMMON_JS, Tristate, tspath};
use tsrs_lint::engine::ConfigHost;
use tsrs_module::{DefaultResolver, ResolverOptions};
use tsrs_tsoptions::ParsedCommandLine;
use tsrs_tsoptions::outputpaths::get_output_js_file_name_worker;
use tsrs_vfs::{FS, bundled, osvfs};

use crate::facts::{self, Examined, Expectation, FileFacts};
use crate::files::{self, Overlay, Snapshot};
use crate::options;
use crate::security::{Load, Project};

/// A loaded project. tsrs allocates programs for the life of the process, so a process loads one and exits: nothing is
/// freed early and no `unsafe` is needed to free it.
pub(crate) struct TsrsSession {
    working_directory: String,
    mode: Mode,
    snapshot: Arc<Snapshot>,
    overlay: Arc<Overlay>,
    /// Absolute paths of the approved type tests.
    type_tests: BTreeSet<String>,
    /// Known before analysis: overridden settings, configuration errors, unsupported features.
    findings: Vec<Finding>,
    /// Absent when the project cannot be loaded, which `findings` then explains.
    program: Option<&'static Program>,
}

/// A parsed `tsconfig.json`.
struct Config {
    /// Absent when it is too broken to use, which `errors` then explains.
    parsed: Option<ParsedCommandLine>,
    errors: Vec<Finding>,
    /// Absolute path.
    file: String,
    directory: String,
}

fn read_config(request: &ProjectRequest, working_directory: &str, fs: &Arc<dyn FS>) -> Result<Config, BackendError> {
    let file = tspath::normalize_path(&utf8(&request.config_file)?);
    let directory = tspath::get_directory_path(&file);
    let host = ConfigHost::new(Arc::clone(fs), directory.clone());
    let (parsed, errors) = tsrs_tsoptions::get_parsed_command_line_of_config_file(&file, None, None, &host, None);
    let errors = facts::compiler_findings(&errors, working_directory).map_err(BackendError::Failed)?;
    if parsed.is_none() && errors.is_empty() {
        return Err(BackendError::Failed(format!("cannot read `{file}`")));
    }
    Ok(Config { parsed, errors, file, directory })
}

/// Reads what the order of verification depends on.
pub(crate) fn describe(request: &ProjectRequest) -> Result<Description, BackendError> {
    let snapshot = Arc::default();
    let fs = files::open(&snapshot, &Arc::default());
    let config = read_config(request, &utf8(&request.working_directory)?, &fs)?;
    let mut description = Description { findings: config.errors, inputs: snapshot.inputs()?, ..Default::default() };
    if let Some(parsed) = config.parsed
        && let Some(options) = parsed.compiler_options()
    {
        let output = if options.declaration_dir.is_empty() { &options.out_dir } else { &options.declaration_dir };
        // A directory that also holds sources is not only this project's output.
        let holds_sources = parsed.file_names().iter().any(|file| is_inside(file, output));
        if !output.is_empty() && !holds_sources && !is_inside(&config.file, output) {
            description.output_directories.push(output.clone());
        }
        let is_compiled = !options.out_dir.is_empty() && !options.emit_declaration_only.is_true();
        description.compiled = (is_compiled && !options.no_emit.is_true())
            .then(|| Compiled { directory: options.out_dir.clone(), sources: parsed.common_source_directory() });
        description.references = parsed.resolved_project_reference_paths().to_vec();
        description.root_files = parsed.file_names().len();
        description.no_emit = options.no_emit.is_true();
    }
    Ok(description)
}

fn is_inside(file: &str, directory: &str) -> bool {
    file.strip_prefix(directory.trim_end_matches('/')).is_some_and(|rest| rest.starts_with('/'))
}

impl TsrsSession {
    pub(crate) fn open(request: &ProjectRequest, locked: &[LockedFlag]) -> Result<Self, BackendError> {
        let working_directory = utf8(&request.working_directory)?;
        let snapshot = Arc::default();
        let overlay = Arc::new(Overlay::new(&request.mounts, &request.masked));
        let fs = files::open(&snapshot, &overlay);
        let Config { parsed, errors, file, directory } = read_config(request, &working_directory, &fs)?;
        let mut session = Self {
            working_directory,
            mode: request.mode,
            snapshot,
            overlay,
            type_tests: request.type_tests.iter().cloned().collect(),
            findings: errors,
            program: None,
        };
        let Some(mut config) = parsed else { return Ok(session) };

        let shown = facts::display_path(&file, &session.working_directory);
        if !config.content_mappers().is_empty() {
            let message =
                format!("`contentMappers` run external code during compilation, which is not allowed (in `{shown}`)");
            session.findings.push(Finding::project(FindingKind::UnsupportedProject, message));
            return Ok(session);
        }
        let Some(current) = config.compiler_options() else {
            return Err(BackendError::Failed("the project configuration has no compiler options".to_owned()));
        };
        let mut compiler_options = (*current).clone();
        session.apply_mode(&mut compiler_options, locked, &shown);
        config.parsed_config.compiler_options = Some(P::new(compiler_options));

        // `lib_path`, not `default_lib_path`: the latter lets an environment variable replace the standard library.
        let compiler_host = tsrs_compiler::new_compiler_host(&directory, fs, &bundled::lib_path(), None, None, None);
        let program =
            tsrs_compiler::new_program(&Context::background(), ProgramOptions::new(P::new(config), compiler_host))
                .map_err(|_| BackendError::Failed("program creation was cancelled".to_owned()))?;
        session.program = Some(program);
        Ok(session)
    }

    /// Sets the compiler options for the requested mode, and notes the settings that this makes ineffective.
    fn apply_mode(&mut self, options: &mut CompilerOptions, locked: &[LockedFlag], config: &str) {
        if self.mode == Mode::AsConfigured {
            options::as_configured(options);
            return;
        }
        for lock in options::enforce(options, locked) {
            let (name, value) = (lock.name, !lock.required);
            let message = format!("`\"{name}\": {value}` (in `{config}` or a config it extends) was overridden");
            self.findings.push(Finding::project(FindingKind::WeakenedSetting, message));
        }
        let incremental = options.incremental.is_true() || !options.ts_build_info_file.is_empty();
        if incremental && !options.no_emit.is_true() {
            let message = format!(
                "`incremental` (in `{config}` or a config it extends) has no effect: every build is complete, and no \
                 `.tsbuildinfo` file is written"
            );
            self.findings.push(Finding::project(FindingKind::IgnoredSetting, message));
        }
    }

    /// Records the errors among `diagnostics`, and returns whether there were any.
    fn report(&mut self, diagnostics: &[P<tsrs_ast::Diagnostic>]) -> Result<bool, BackendError> {
        let found = facts::compiler_findings(diagnostics, &self.working_directory).map_err(BackendError::Failed)?;
        let any = !found.is_empty();
        self.findings.extend(found);
        Ok(any)
    }

    /// Runs `examine` once for every file, on the checker that owns it.
    fn on_checkers(
        program: &'static Program,
        files: &[P<SourceFile>],
        examine: impl Fn(&mut Checker, P<SourceFile>) -> Result<Examined, String> + Sync,
    ) -> Result<Examined, BackendError> {
        let examined: Mutex<BTreeMap<usize, Result<Examined, String>>> = Mutex::default();
        let pooled = program.for_each_checker_group(&Context::background(), files, |checker, index, file| {
            let findings = examine(checker, file);
            // The map stays valid if another thread panicked, and that panic still ends the command.
            examined.lock().unwrap_or_else(PoisonError::into_inner).insert(index, findings);
        });
        let examined = examined.into_inner().unwrap_or_else(PoisonError::into_inner);
        if !pooled || examined.len() != files.len() {
            let (done, all) = (examined.len(), files.len());
            return Err(BackendError::Failed(format!("only {done} of {all} files were analyzed")));
        }
        let mut all = Examined::default();
        for one in examined.into_values() {
            let Examined { findings, unfinished, unsure, loads } = one.map_err(BackendError::Failed)?;
            all.findings.extend(findings);
            all.unfinished.extend(unfinished);
            all.unsure.extend(unsure);
            all.loads.extend(loads);
        }
        Ok(all)
    }

    /// The sources the project is responsible for: everything except the standard library, dependencies, JSON and the
    /// declarations of referenced projects, which are verified as projects of their own.
    fn project_files(&self, program: &'static Program) -> Vec<P<SourceFile>> {
        let sources = program.get_source_files().iter().copied();
        sources.filter(|&file| self.is_own(file, program)).collect()
    }

    fn is_own(&self, file: P<SourceFile>, program: &'static Program) -> bool {
        !(tsrs_ast::is_json_source_file(file)
            || program.is_source_file_default_library(file.path())
            || self.overlay.contains(file.file_name())
            || is_installed(program, file)
            // The built declarations of another package in the same repository.
            || (file.is_declaration_file() && program.is_source_file_from_external_library(file)))
    }

    /// Compiler errors of the project as it is configured, with its suppressions honored.
    fn analyze_as_configured(&mut self, program: &'static Program) -> Result<(), BackendError> {
        let context = Context::background();
        self.report(&program.get_config_file_parsing_diagnostics())?;
        self.report(&program.get_syntactic_diagnostics(&context, None))?;
        self.report(&program.get_program_diagnostics())?;
        program.bind_source_files();
        self.report(&program.get_semantic_diagnostics(&context, None))?;
        if program.options().get_emit_declarations() {
            self.report(&program.get_declaration_diagnostics(&context, None))?;
        }
        self.report(&program.get_global_diagnostics(&context))?;
        Ok(())
    }

    /// Returns what was too large to look at, and the files that are loaded by a path. The findings are recorded.
    fn check_types(
        &mut self,
        program: &'static Program,
        context: &Context,
        files: &[P<SourceFile>],
    ) -> Result<Examined, BackendError> {
        let working_directory = self.working_directory.clone();
        // Every file is checked before any rule runs: a rule's type query could otherwise meet an error first and
        // leave it without a location.
        let declarations = program.options().get_emit_declarations();
        // Dependencies too: their sources are only checked here, where `skipLibCheck` decides about declarations.
        self.report(&program.get_semantic_diagnostics(context, None))?;
        if declarations {
            self.report(&program.get_declaration_diagnostics(context, None))?;
        }

        let rules = facts::type_aware_rules().map_err(BackendError::Failed)?;
        let project = Project::new(files);
        let mut found = Self::on_checkers(program, files, |checker, file| {
            FileFacts::new(file, &working_directory).type_aware(program, checker, &rules, &project)
        })?;
        self.findings.append(&mut found.findings);
        // Errors found while the rules ran, such as missing global types.
        self.report(&program.get_global_diagnostics(context))?;
        Ok(found)
    }

    /// Sources that a project file imports and nothing checks.
    ///
    /// Without `allowJs` the compiler leaves JavaScript out, and says nothing about `import "./setup.js"`, not even that it
    /// has no types. And where it finds a declaration it looks no further, so what runs is asked for separately.
    fn unchecked_imports(
        &self,
        program: &'static Program,
        files: &[P<SourceFile>],
    ) -> Result<BTreeSet<String>, BackendError> {
        let imports = files.iter().filter_map(|file| program.get_resolved_modules().get(file.path())).flatten();
        let mut found: BTreeSet<&str> =
            imports.map(|(_, module)| module.resolved_file_name).filter(|name| is_javascript(name)).collect();

        let (mut resolver, mut outputs) = (None, None);
        for &file in files.iter().filter(|file| !file.is_declaration_file()) {
            for &name in file.imports() {
                if is_type_only(name) || !self.is_described(name, file, program) {
                    continue;
                }
                let resolver = resolver.get_or_insert_with(|| runtime_resolver(program));
                let mode = program.get_mode_for_usage_location(file, name);
                let (module, _) = resolver
                    .resolve_module_name(name.text(), file.file_name(), mode, None)
                    .map_err(BackendError::Failed)?;
                let what_runs = module.resolved_file_name;
                if !what_runs.is_empty() && !outputs.get_or_insert_with(|| outputs_of(program)).contains(what_runs) {
                    found.insert(what_runs);
                }
            }
        }
        let is_unchecked = |name: &&str| !is_installed_name(program, name) && self.is_unchecked(name, program);
        Ok(found.into_iter().filter(is_unchecked).map(str::to_owned).collect())
    }

    /// Whether `name` is a source that is not part of `program`.
    fn is_unchecked(&self, name: &str, program: &'static Program) -> bool {
        (is_javascript(name) || is_typescript(name))
            && !self.overlay.contains(name)
            && program.get_source_file(name).is_none()
    }

    /// Sources that a project file loads by a path, such as with `require`, and nothing checks.
    ///
    /// The compiler does not follow these. A path that leads nowhere is not reported, as the file may be made later.
    fn unchecked_loads(
        &self,
        program: &'static Program,
        loads: &BTreeSet<Load>,
    ) -> Result<BTreeSet<String>, BackendError> {
        let mut found = BTreeSet::new();
        if loads.is_empty() {
            return Ok(found);
        }
        let (resolver, outputs, options) = (runtime_resolver(program), outputs_of(program), program.options());
        let is_compiled =
            !options.out_dir.is_empty() && !options.no_emit.is_true() && !options.emit_declaration_only.is_true();
        for Load { from, name } in loads {
            let output = is_compiled.then(|| get_output_js_file_name_worker(from, &options, program));
            // The path is meant to be right for the source, as in an `import`. But nothing says so if it is right only for
            // the compiled file, and that is what runs.
            for (from, is_output) in [(Some(*from), false), (output.as_deref(), true)] {
                let Some(from) = from else { continue };
                let (module, _) = resolver
                    .resolve_module_name(name, from, RESOLUTION_MODE_COMMON_JS, None)
                    .map_err(BackendError::Failed)?;
                let file = module.resolved_file_name;
                // What else is beside the output was made from something, by this build or by another tool.
                if file.is_empty() || outputs.contains(file) || is_output && is_inside(file, &options.out_dir) {
                    continue;
                }
                if is_other_file(name, from, file, &resolver) || !self.is_unchecked(file, program) {
                    continue;
                }
                // Node.js follows links before it looks where a file is, so this is what it is called there.
                let real = self.real_path(file);
                if !real.contains("/node_modules/") && self.is_unchecked(&real, program) {
                    found.insert(real);
                    break;
                }
            }
        }
        Ok(found)
    }

    /// `file` without links on the way to it. Links above the working directory stay, as they are in all other paths.
    fn real_path(&self, file: &str) -> String {
        let real = osvfs::fs().realpath(file);
        let root = osvfs::fs().realpath(&self.working_directory);
        match real.strip_prefix(root.trim_end_matches('/')) {
            Some(rest) if rest.starts_with('/') => format!("{}{rest}", self.working_directory.trim_end_matches('/')),
            _ => real,
        }
    }

    /// Whether the compiler knows the module that `file` imports as `name` only by a declaration of this project.
    fn is_described(&self, name: P<Node>, file: P<SourceFile>, program: &'static Program) -> bool {
        program
            .get_resolved_module_from_module_specifier(file, name)
            .and_then(|module| program.get_source_file(module.resolved_file_name))
            .is_some_and(|found| found.is_declaration_file() && self.is_own(found, program))
    }

    /// Reports each project file that imports an approved type test: such a file is allowed errors because nothing
    /// uses it.
    fn check_type_test_imports(&mut self, program: &'static Program, files: &[P<SourceFile>]) {
        if self.type_tests.is_empty() {
            return;
        }
        for &file in files.iter().filter(|file| !self.type_tests.contains(file.file_name())) {
            let Some(imports) = program.get_resolved_modules().get(file.path()) else { continue };
            let used: BTreeSet<&str> = imports
                .iter()
                .map(|(_, module)| module.resolved_file_name)
                .filter(|&name| self.type_tests.contains(name))
                .collect();
            for name in used {
                let name = facts::display_path(name, &self.working_directory);
                let message = format!("`{name}` is a type test, so nothing may import it");
                let finding =
                    FileFacts::new(file, &self.working_directory).finding(FindingKind::TypeTest, message, None);
                self.findings.push(finding);
            }
        }
    }

    /// Runs the compiler's emitter and hands each file to `write`.
    fn generate(
        &self,
        emit_only: EmitOnly,
        write: &(dyn Fn(&str, &str) -> Result<(), String> + Sync),
    ) -> Result<(), BackendError> {
        let failed = |reason: String| BackendError::Failed(format!("emit: {reason}"));
        let program = self.program.ok_or_else(|| failed("no program was loaded".to_owned()))?;
        let verified: BTreeSet<&str> =
            self.project_files(program).into_iter().map(|file| file.get().file_name()).collect();
        // Errors do not matter to declarations made for analysis: their project is reported as failed anyway.
        let force_emit = emit_only == EmitOnly::EmitOnlyDts;
        let refused: Mutex<Option<String>> = Mutex::default();
        let write_file = |path: &str, text: &str, data: &mut WriteFileData| -> Result<(), String> {
            let result = match data.source_file {
                Some(source) if !tsrs_ast::is_json_source_file(source) && !verified.contains(source.file_name()) => {
                    Err(format!("`{}` would be compiled without having been checked", source.file_name()))
                }
                _ => write(&tspath::get_normalized_absolute_path(path, program.get_current_directory()), text),
            };
            if let Err(reason) = &result {
                refused.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_with(|| reason.clone());
            }
            result
        };
        let options = EmitOptions { write_file: Some(&write_file), emit_only, force_emit, ..Default::default() };
        let result = program.emit(&Context::background(), &options).ok_or_else(|| failed("cancelled".to_owned()))?;
        if let Some(reason) = refused.into_inner().unwrap_or_else(PoisonError::into_inner) {
            return Err(failed(reason));
        }
        // The same errors were looked for before approval, so any found here means that analysis missed something.
        let errors =
            facts::compiler_findings(&result.diagnostics, &self.working_directory).map_err(BackendError::Failed)?;
        if !force_emit && let Some(error) = errors.into_iter().next() {
            return Err(failed(error.message));
        }
        if result.emit_skipped {
            return Err(failed("the compiler produced no output".to_owned()));
        }
        Ok(())
    }
}

impl Session for TsrsSession {
    fn analyze(&mut self) -> Result<Analysis, BackendError> {
        let mut analysis = Analysis::default();
        match self.program {
            Some(program) if self.mode == Mode::AsConfigured => self.analyze_as_configured(program)?,
            Some(program) => {
                // What was found before it failed is still true.
                if let Err(error) = self.analyze_enforced(program, &mut analysis) {
                    let gap = Gap::new(analysis.coverage.missing(), error.cause(), error.to_string());
                    analysis.coverage.unfinished.push(gap);
                }
            }
            None => {
                let reason = "the project was not loaded, because its configuration has to be fixed first";
                analysis.coverage.unfinished.push(Gap::new(Check::ALL, Cause::Errors, reason));
            }
        }
        self.snapshot.seal();
        // Here and not earlier, because files are also read during the analysis.
        for path in self.snapshot.unreadable() {
            let path = facts::display_path(&path, &self.working_directory);
            let message = format!("`{path}` exists but cannot be read");
            self.findings.push(Finding::project(FindingKind::UnsupportedProject, message));
            let reason = format!("`{path}` cannot be read, so what is in it was not checked");
            analysis.coverage.unfinished.push(Gap::new(Check::ALL, Cause::Errors, reason));
        }
        if self.overlay.is_broken() {
            return Err(BackendError::Failed("a generated declaration changed after it was written".to_owned()));
        }
        analysis.findings = std::mem::take(&mut self.findings);
        analysis.coverage.truncated = keep_most_important(&mut analysis.findings);
        Ok(analysis)
    }

    fn emit(&mut self, _approval: &EmitApproval, sink: ArtifactSink<'_>) -> Result<(), BackendError> {
        self.generate(EmitOnly::EmitAll, &|path, text| sink(Artifact { path, text }))
    }

    fn declare(&mut self, sink: DeclarationSink<'_>) -> Result<(), BackendError> {
        self.generate(EmitOnly::EmitOnlyDts, &|path, text| sink(ProvisionalDeclaration { path, text }))
    }

    fn inputs(&self) -> Result<Vec<Input>, BackendError> {
        self.snapshot.inputs()
    }
}

impl TsrsSession {
    fn analyze_enforced(&mut self, program: &'static Program, analysis: &mut Analysis) -> Result<(), BackendError> {
        let context = Context::background();
        let files = self.project_files(program);
        let coverage = &mut analysis.coverage;
        coverage.project_files = files.iter().map(|file| file.file_name().to_owned()).collect();
        coverage.foreign_sources = program
            .get_source_files()
            .iter()
            .filter(|&&file| is_installed(program, file) && is_typescript_source(file))
            .map(|file| file.file_name().to_owned())
            .chain(self.unchecked_imports(program, &files)?)
            .collect();

        // Before anything asks for diagnostics: this also removes the directives the compiler would honor.
        let mut expectations: Vec<Expectation> = Vec::new();
        for &file in &files {
            let type_test = self.type_tests.contains(file.file_name());
            let (found, expected) = FileFacts::new(file, &self.working_directory).take_suppressions(type_test);
            self.findings.extend(found);
            expectations.extend(expected);
        }
        self.report(&program.get_config_file_parsing_diagnostics())?;

        // As in `tsc`, later stages run only on a program the earlier ones accept: their errors would be noise.
        let mut broken = self.report(&program.get_syntactic_diagnostics(&context, None))?;
        coverage.completed.insert(Check::Syntax);
        if !broken {
            for &file in &files {
                self.findings.extend(FileFacts::new(file, &self.working_directory).structure());
            }
            coverage.completed.insert(Check::Structure);
            broken = self.report(&program.get_program_diagnostics())?;
            program.bind_source_files();
            broken |= self.report(&program.get_global_diagnostics(&context))?;
        }
        if broken {
            let reason = "not run, because the errors that were found before have to be fixed first";
            coverage.unfinished.push(Gap::new(coverage.missing(), Cause::Errors, reason));
        } else {
            let checked = self.check_types(program, &context, &files);
            self.check_type_test_imports(program, &files);
            analysis.expected_errors = facts::settle_expectations(&mut self.findings, expectations, checked.is_ok());
            let Examined { unfinished, unsure, loads, .. } = checked?;
            coverage.foreign_sources.extend(self.unchecked_loads(program, &loads)?);
            coverage.completed.insert(Check::Types);
            coverage.completed.insert(Check::TypeAware);
            if unfinished.is_empty() {
                coverage.completed.insert(Check::Behavior);
            }
            if unsure.is_empty() {
                coverage.completed.insert(Check::Security);
            }
            let given_up = |check| move |reason| Gap::new([check], Cause::Limit, reason);
            coverage.unfinished.extend(unfinished.into_iter().map(given_up(Check::Behavior)));
            coverage.unfinished.extend(unsure.into_iter().map(given_up(Check::Security)));
        }
        Ok(())
    }
}

/// Whether a file belongs to an installed package. A package of the same repository that is only linked into
/// `node_modules` does not: its sources are the project's own, whatever path they were found under.
pub(crate) fn is_installed(program: &'static Program, file: P<SourceFile>) -> bool {
    is_installed_name(program, file.file_name())
}

fn is_installed_name(program: &'static Program, name: &str) -> bool {
    if program.options().preserve_symlinks.is_true() {
        osvfs::fs().realpath(name).contains("/node_modules/")
    } else {
        name.contains("/node_modules/")
    }
}

fn is_javascript(name: &str) -> bool {
    [".js", ".jsx", ".mjs", ".cjs"].iter().any(|extension| name.ends_with(extension))
}

fn is_typescript(name: &str) -> bool {
    [".ts", ".tsx", ".mts", ".cts"].iter().any(|extension| name.ends_with(extension))
}

fn is_typescript_source(file: P<SourceFile>) -> bool {
    !file.is_declaration_file() && is_typescript(file.file_name())
}

/// Whether only types are taken from the module that is named here, so that it is not loaded.
fn is_type_only(name: P<Node>) -> bool {
    let Some(import) = tsrs_ast::try_get_import_from_module_specifier(name) else { return false };
    match import.kind() {
        Kind::ImportDeclaration | Kind::JSImportDeclaration => {
            import.import_clause().is_some_and(|clause| clause.is_type_only())
        }
        Kind::ExportDeclaration | Kind::ImportEqualsDeclaration => import.is_type_only(),
        Kind::ImportType => true,
        _ => false,
    }
}

/// What a build writes from the sources of this project and of those that it references. All of them are verified in the
/// same run, so a file that is found there has been checked in the form of its source.
fn outputs_of(program: &'static Program) -> HashSet<String> {
    let mut outputs = HashSet::new();
    let mut add = |config: P<ParsedCommandLine>| {
        if config.compiler_options().is_some_and(|options| !options.no_emit.is_true()) {
            outputs.extend(config.get_output_file_names());
        }
    };
    add(program.command_line());
    program.range_resolved_project_reference(|_, config, _, _| {
        config.into_iter().for_each(&mut add);
        true
    });
    outputs
}

/// Whether `require(name)` in `from` loads another file than `found`, because Node.js also takes files that the compiler
/// passes over: one that has exactly this name, and the `main` of a directory if that is JSON or an addon.
fn is_other_file(name: &str, from: &str, found: &str, resolver: &DefaultResolver<'_>) -> bool {
    if name.starts_with('#') {
        return false;
    }
    let is_other = |path: &str| osvfs::fs().file_exists(path) && !is_javascript(path) && !is_typescript(path);
    let path = tspath::get_normalized_absolute_path(name, &tspath::get_directory_path(from));
    if is_other(&path) {
        return true;
    }
    if !is_inside(found, &path) {
        return false;
    }
    let package = resolver.get_package_scope_for_path(&path).filter(|package| package.package_directory == path);
    let main = package.and_then(|package| package.contents).and_then(|package| package.main.get_value().cloned());
    main.is_some_and(|main| {
        let main = tspath::get_normalized_absolute_path(&main, &path);
        let is_here = found.strip_prefix(main.as_str()).is_some_and(|rest| rest.starts_with('.'));
        is_other(&main) || !is_here && [".json", ".node"].iter().any(|end| is_other(&format!("{main}{end}")))
    })
}

/// Finds modules as the compiler does, but looks for what runs and not for what describes it.
fn runtime_resolver(program: &'static Program) -> DefaultResolver<'static> {
    let mut options = (*program.options()).clone();
    options.no_dts_resolution = Tristate::True;
    tsrs_module::new_resolver(ResolverOptions::new(resolution_host_for(Arc::clone(program.host())), P::new(options)))
}

fn utf8(path: &Path) -> Result<String, BackendError> {
    path.to_str()
        .map(|path| path.replace('\\', "/"))
        .ok_or_else(|| BackendError::Unavailable(format!("path is not valid UTF-8: {}", path.display())))
}
