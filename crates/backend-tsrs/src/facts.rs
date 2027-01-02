//! Turns what tsrs knows about one source file into neutral findings.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use kest_core::{
    ExpectedError, Finding, FindingKind, LibraryFunction, LineIndex, Location, Related, Role, sha256_list,
};
use tsrs_ast::{CommentDirectiveKind, Kind, Node, SourceFile};
use tsrs_checker::Checker;
use tsrs_compiler::Program;
use tsrs_core::P;
use tsrs_diagnostics::Category;
use tsrs_lint::engine::Options as LintOptions;
use tsrs_lint::payload::{ConfiguredRule, deserialize_payload};
use tsrs_lint::protocol::Diagnostic;
use tsrs_lint::rule::{RuleContext, trim_node_range, visit_lint_nodes};
use tsrs_lint::utils::get_function_head_loc;

use crate::behavior::{self, Span, Walked};
use crate::gaps;
use crate::promises::Packages;
use crate::security::{self, Danger, Load, Project};

/// The type-aware rules reused from tsrs, with options no project configuration can reach. `void promise` still
/// leaves a rejection unhandled, so it does not count as handling one.
pub(crate) const TYPE_AWARE_RULES: &str = r#"{"version":2,"configs":[{"file_paths":[],"rules":[
    {"name":"no-floating-promises","options":{"ignoreVoid":false}},
    {"name":"no-misused-promises"},
    {"name":"no-unsafe-argument"},
    {"name":"no-unsafe-assignment"},
    {"name":"no-unsafe-call"},
    {"name":"no-unsafe-member-access"},
    {"name":"no-unsafe-return"},
    {"name":"no-unsafe-type-assertion"},
    {"name":"return-await","options":"error-handling-correctness-only"}
]}]}"#;

/// Reads the rule table above.
pub(crate) fn type_aware_rules() -> Result<Vec<ConfiguredRule>, String> {
    let payload = deserialize_payload(TYPE_AWARE_RULES)?;
    Ok(payload.configs.into_iter().flat_map(|config| config.rules).collect())
}

fn rule_kind(name: &str) -> Option<FindingKind> {
    match name {
        "no-floating-promises" => Some(FindingKind::UnhandledPromise),
        "no-misused-promises" => Some(FindingKind::MisusedPromise),
        "return-await" => Some(FindingKind::EscapingPromise),
        "no-unsafe-type-assertion" => Some(FindingKind::UncheckedAssertion),
        "no-unsafe-argument"
        | "no-unsafe-assignment"
        | "no-unsafe-call"
        | "no-unsafe-member-access"
        | "no-unsafe-return" => Some(FindingKind::UnsafeAny),
        _ => None,
    }
}

/// `file` relative to `working_directory` when inside it.
pub(crate) fn display_path(file: &str, working_directory: &str) -> String {
    Path::new(file)
        .strip_prefix(working_directory)
        .ok()
        .and_then(Path::to_str)
        .filter(|relative| !relative.is_empty())
        .unwrap_or(file)
        .replace('\\', "/")
}

/// An error that a type test says the compiler must report.
#[derive(Debug)]
pub(crate) struct Expectation {
    code: u32,
    /// The line it must be on.
    target: usize,
    /// The directive.
    location: Location,
}

/// The code in `@ts-expect-error TS2345` or `@ts-expect-error TS2345: why`.
fn expected_code(directive: &str) -> Option<u32> {
    let (_, rest) = directive.split_once("@ts-expect-error")?;
    let digits = rest.strip_prefix(char::is_whitespace)?.trim_start().strip_prefix("TS")?;
    let end = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len());
    let (code, after) = digits.split_at_checked(end)?;
    // Not `TS2345,TS2322` or `TS2345x`: only this one error is expected.
    let ends = after.is_empty() || after.starts_with(':') || after.starts_with(char::is_whitespace);
    code.parse().ok().filter(|_| ends)
}

/// Removes the errors that type tests expected from `findings`, and reports each expectation that was not met. If the
/// types were not checked to the end (`checked`), an error that is not there may only not have been found.
pub(crate) fn settle_expectations(
    findings: &mut Vec<Finding>,
    expectations: Vec<Expectation>,
    checked: bool,
) -> Vec<ExpectedError> {
    let mut met = Vec::new();
    for Expectation { code, target, location } in expectations {
        let before = findings.len();
        findings.retain(|finding| {
            let same_place =
                finding.location.as_ref().is_some_and(|at| at.file == location.file && at.start.line == target);
            !(same_place && finding.kind == FindingKind::Compiler(code))
        });
        if findings.len() == before {
            if !checked {
                continue;
            }
            let message = format!("expected error TS{code} on line {target}, but the compiler did not report it");
            findings.push(Finding::at(FindingKind::TypeTest, message, location, String::new()));
        } else {
            let line = location.start.line;
            met.push(ExpectedError { file: location.file, line, compiler_code: format!("TS{code}") });
        }
    }
    met
}

/// What the type-aware rules say about some files.
#[derive(Default)]
pub(crate) struct Examined {
    pub(crate) findings: Vec<Finding>,
    /// The functions whose analysis ran out of its budget, each with its place.
    pub(crate) unfinished: Vec<String>,
    /// The files for which the security rules ran out of theirs.
    pub(crate) unsure: Vec<String>,
    /// The files that are loaded by a path that is written out, other than with `import`.
    pub(crate) loads: BTreeSet<Load>,
}

/// One file being examined.
pub(crate) struct FileFacts<'a> {
    file: P<SourceFile>,
    name: String,
    lines: LineIndex<'a>,
    working_directory: String,
}

/// The part of `node` to mark. A call or an object with everything in it is too much, so its first words stand for it.
fn head(node: P<Node>, file: P<SourceFile>) -> Span {
    let whole = trim_node_range(file, node);
    let is_call = matches!(node.kind(), Kind::CallExpression | Kind::NewExpression);
    let callee = if is_call { node.expression() } else { None };
    let end = callee.map_or(whole, |callee| trim_node_range(file, callee)).end;
    Span { start: whole.pos, end }
}

impl FileFacts<'_> {
    pub(crate) fn new(file: P<SourceFile>, working_directory: &str) -> Self {
        Self {
            file,
            name: display_path(file.file_name(), working_directory),
            lines: LineIndex::new(file.text()),
            working_directory: working_directory.to_owned(),
        }
    }

    fn at(&self, start: Option<u32>, end: Option<u32>) -> Option<Location> {
        let start = usize::try_from(start?).ok()?;
        let end = usize::try_from(end?).ok()?;
        Some(self.lines.location(&self.name, start, end))
    }

    pub(crate) fn finding(&self, kind: FindingKind, message: impl Into<String>, location: Option<Location>) -> Finding {
        // A file-level fact always names its file, even if the backend gives no range.
        let location = location.unwrap_or_else(|| self.lines.location(&self.name, 0, 0));
        let context = self.lines.context(location.start.offset);
        Finding::at(kind, message, location, context)
    }

    /// Reports every suppression directive and removes it from the parsed file, so that the compiler then reports
    /// the errors it was hiding.
    ///
    /// In an approved type test, a directive that names the error it expects becomes an [`Expectation`] instead.
    ///
    /// Must run before the file is checked.
    pub(crate) fn take_suppressions(&self, type_test: bool) -> (Vec<Finding>, Vec<Expectation>) {
        let mut findings = Vec::new();
        let mut expectations = Vec::new();
        for directive in self.file.comment_directives.get() {
            let location = self.at(directive.loc.source_pos(), directive.loc.source_end());
            if type_test && directive.kind == CommentDirectiveKind::ExpectError {
                let text = location.as_ref().and_then(|at| self.file.text().get(at.start.offset..at.end.offset));
                if let (Some(code), Some(location)) = (text.and_then(expected_code), &location) {
                    let target = self.lines.next_code_line(location.end.line.saturating_add(1));
                    expectations.push(Expectation { code, target, location: location.clone() });
                } else {
                    let message = "name the error this type test expects, as in `@ts-expect-error TS2345`";
                    findings.push(self.finding(FindingKind::TypeTest, message, location));
                }
                continue;
            }
            let name = match directive.kind {
                CommentDirectiveKind::Ignore => "@ts-ignore",
                CommentDirectiveKind::ExpectError => "@ts-expect-error",
                CommentDirectiveKind::Unknown => "a suppression directive",
            };
            findings.push(self.finding(FindingKind::LineSuppression, format!("`{name}` is not allowed"), location));
        }
        self.file.comment_directives.set(&[]);
        if let Some(directive) = self.file.check_js_directive.get()
            && !directive.enabled
        {
            let range = directive.range.text_range;
            findings.push(self.finding(
                FindingKind::FileSuppression,
                "`@ts-nocheck` is not allowed",
                self.at(range.source_pos(), range.source_end()),
            ));
            self.file.check_js_directive.set(None);
        }
        (findings, expectations)
    }

    /// Findings that need only the syntax tree.
    pub(crate) fn structure(&self) -> Vec<Finding> {
        let mut findings = Vec::new();
        visit(self.file.as_node(), &mut |node| {
            let (kind, message) = match node.kind() {
                // `@callback` without `@returns`: the parser adds the `any` itself, so it has no place in the source and
                // nobody wrote it. What is done with such a result is reported like any other use of `any`.
                Kind::AnyKeyword if node.pos().is_synthetic() => return,
                Kind::AnyKeyword => (FindingKind::ExplicitAny, "explicit `any` is not allowed"),
                Kind::NonNullExpression => (FindingKind::NonNullAssertion, "non-null assertion `!` is not allowed"),
                // Prefix `!x` is an operator, not a node; `!` is a node of its own only on a declaration.
                Kind::ExclamationToken => {
                    (FindingKind::DefiniteAssignment, "definite assignment assertion `!` is not allowed")
                }
                _ => return,
            };
            let range = trim_node_range(self.file, node);
            findings.push(self.finding(kind, message, self.at(Some(range.pos), Some(range.end))));
        });
        findings
    }

    /// Findings of the type-aware rules.
    pub(crate) fn type_aware(
        &self,
        program: &'static Program,
        checker: &mut Checker,
        configured: &[ConfiguredRule],
        project: &Project,
    ) -> Result<Examined, String> {
        let mut reported = Vec::new();
        let mut packages = project.packages.clone();
        // By position in `reported`, in this order.
        let mut origins: Vec<(usize, Vec<LibraryFunction>)> = Vec::new();
        let mut escapes = Vec::new();
        for config in configured {
            let mut rule = tsrs_lint::registry::create_rule(config)?;
            let kind = rule_kind(&config.name);
            // Each rule goes through the whole file. This one has nothing to find in most of them.
            if kind == Some(FindingKind::EscapingPromise) && !behavior::may_escape(self.file.text()) {
                continue;
            }
            let mut context = RuleContext {
                source_file: self.file,
                program,
                checker: &mut *checker,
                rule_name: &config.name,
                options: LintOptions::default(),
                diagnostics: &mut reported,
            };
            rule.initialize(&mut context);
            visit_lint_nodes(self.file, &mut |listener, node| {
                let before = context.diagnostics.len();
                gaps::visit(&config.name, &mut *rule, listener, node, &mut context);
                if !matches!(
                    kind,
                    Some(FindingKind::UnhandledPromise | FindingKind::MisusedPromise | FindingKind::EscapingPromise)
                ) {
                    return;
                }
                for index in before..context.diagnostics.len() {
                    let Some(diagnostic) = context.diagnostics.get(index).cloned() else { continue };
                    if kind == Some(FindingKind::EscapingPromise) {
                        escapes.extend(self.escape(&diagnostic, node, &mut context));
                        continue;
                    }
                    let origin = packages.origin(&diagnostic, node, &mut context);
                    if !origin.is_empty() {
                        origins.push((index, origin));
                    }
                }
            });
        }
        let mut findings = self.converted(reported, origins)?;
        findings.extend(escapes);
        let mut stored = Vec::new();
        let (mut callbacks, mut chains, mut calls) = (Vec::new(), Vec::new(), Vec::new());
        let names = project.names(self.file);
        let (mut operations, mut loading) = (Vec::new(), Vec::new());
        visit(self.file.as_node(), &mut |node| {
            if security::may_load(node) {
                loading.push(node);
            }
            if names.may_be_operation(node) {
                operations.push(node);
            }
            if behavior::is_candidate(node) {
                stored.push(node);
            }
            chains.extend(behavior::discarded_chain(node));
            if behavior::passes_result(node) {
                calls.push(node);
            }
            callbacks.extend(gaps::returned_callback(node, checker).map(|one| (one, gaps::RETURNED_CALLBACK)));
            callbacks.extend(gaps::chosen_callbacks(node, checker).into_iter().map(|one| (one, gaps::CHOSEN_CALLBACK)));
            for (place, kind, message) in gaps::examine(node, checker) {
                // A whole function is too much to mark, so its head stands for it, as in the reused rules.
                let range = if place.kind() == Kind::MethodDeclaration {
                    get_function_head_loc(self.file, place)
                } else {
                    trim_node_range(self.file, place)
                };
                findings.push(self.finding(kind, message, self.at(Some(range.pos), Some(range.end))));
            }
        });
        let mut context = RuleContext {
            source_file: self.file,
            program,
            checker,
            rule_name: "",
            options: LintOptions::default(),
            diagnostics: &mut Vec::new(),
        };
        self.callbacks(&callbacks, &mut packages, &mut context, &mut findings);
        let walked = behavior::examine(&stored, &mut packages, &mut context);
        let mut unfinished = self.losses(FindingKind::UnguardedPromise, walked, &mut findings);
        let walked = behavior::examine_discarded(&chains, &calls, &mut packages, &mut context);
        unfinished.extend(self.losses(FindingKind::UnhandledPromise, walked, &mut findings));
        let secured = security::examine(&operations, &loading, project, &mut packages, &mut context);
        findings.extend(secured.dangers.into_iter().map(|danger| self.danger(danger)));
        let unsure = (!secured.is_done)
            .then(|| format!("`{}` is too large or too deeply nested to follow the values in it", self.name));
        for finding in &mut findings {
            finding.unresolved = is_about_unresolved(&finding.message);
        }
        let loads = secured.loads.into_iter().collect();
        Ok(Examined { findings, unfinished, unsure: unsure.into_iter().collect(), loads })
    }

    /// The reports of the reused rules as findings. `origins` has the library functions by the position of a report.
    fn converted(
        &self,
        reported: Vec<Diagnostic>,
        origins: Vec<(usize, Vec<LibraryFunction>)>,
    ) -> Result<Vec<Finding>, String> {
        let mut origins = origins.into_iter().peekable();
        let mut findings = Vec::new();
        for (index, diagnostic) in reported.into_iter().enumerate() {
            // `x as any` is reported where `any` is written, and the result is followed as an `any` value.
            if diagnostic.message.id == "unsafeToAnyTypeAssertion" {
                continue;
            }
            let name = diagnostic.rule.as_deref().unwrap_or_default();
            let kind = rule_kind(name).ok_or_else(|| format!("finding from an unknown rule `{name}`"))?;
            if kind == FindingKind::EscapingPromise {
                continue;
            }
            let location = diagnostic.range.as_ref().and_then(|range| self.at(Some(range.pos), Some(range.end)));
            let finding = self.finding(kind, first_sentence(&diagnostic.message.description), location);
            let promises_from = origins.next_if(|&(at, _)| at == index).map_or_else(Vec::new, |(_, from)| from);
            findings.push(Finding { promises_from, ..finding });
        }
        Ok(findings)
    }

    /// Findings for callbacks that the reused rule passes over.
    fn callbacks(
        &self,
        callbacks: &[(P<Node>, &str)],
        packages: &mut Packages,
        context: &mut RuleContext<'_>,
        findings: &mut Vec<Finding>,
    ) {
        for &(callback, message) in callbacks {
            let range = gaps::callback_range(self.file, callback);
            let location = self.at(Some(range.pos), Some(range.end));
            let finding = self.finding(FindingKind::MisusedPromise, message, location);
            let promises_from = packages.origin_of_callback(callback, context);
            findings.push(Finding { promises_from, ..finding });
        }
    }

    /// Findings for lost promises. Returns the functions whose analysis ran out of its budget.
    fn losses(&self, kind: FindingKind, walked: Walked, findings: &mut Vec<Finding>) -> Vec<String> {
        findings.extend(walked.losses.into_iter().map(|loss| {
            let range = trim_node_range(self.file, loss.place);
            let location = self.at(Some(range.pos), Some(range.end));
            let related = loss.related.into_iter().filter_map(|(role, place)| self.related(role, place)).collect();
            let finding = self.finding(kind, loss.message, location).with_related(related);
            Finding { promises_from: loss.promises_from, ..finding }
        }));
        walked.unfinished.into_iter().map(|function| self.too_large(function)).collect()
    }

    /// The finding for a promise returned past the error handling around it. The rule also has advice on style, which
    /// is not a finding.
    fn escape(&self, diagnostic: &Diagnostic, node: P<Node>, context: &mut RuleContext<'_>) -> Option<Finding> {
        if diagnostic.message.id != "requiredPromiseAwait" {
            return None;
        }
        let range = diagnostic.range.as_ref()?;
        // `return ok ? load() : save()` is looked at one side at a time.
        let mut value = if node.kind() == Kind::ReturnStatement { node.expression()? } else { node.body()? };
        loop {
            value = tsrs_ast::skip_parentheses(value);
            if value.kind() != Kind::ConditionalExpression {
                break;
            }
            let choice = value.as_conditional_expression();
            let is_first = trim_node_range(self.file, choice.when_true).end >= range.end;
            value = if is_first { choice.when_true } else { choice.when_false };
        }
        let (message, related) = behavior::escape(value, context)?;
        let related = related.into_iter().filter_map(|(role, place)| self.related(role, place)).collect();
        let location = self.at(Some(range.pos), Some(range.end));
        Some(self.finding(FindingKind::EscapingPromise, message, location).with_related(related))
    }

    /// The finding for an unsafe operation.
    fn danger(&self, danger: Danger) -> Finding {
        let mut others: BTreeMap<String, FileFacts<'static>> = BTreeMap::new();
        // Where something is, the digest of its line, and its file if that is another one.
        let mut place = |node: P<Node>| {
            let file = tsrs_ast::get_source_file_of_node(node).filter(|&file| file != self.file);
            let range = head(node, file.unwrap_or(self.file));
            let find = |facts: &FileFacts<'_>| {
                let location = facts.at(Some(range.start), Some(range.end))?;
                let line = facts.lines.context(location.start.offset);
                Some((location, line))
            };
            let Some(file) = file else { return (find(self), String::new()) };
            let facts = others
                .entry(file.file_name().to_owned())
                .or_insert_with(|| FileFacts::new(file, &self.working_directory));
            (find(facts), facts.name.clone())
        };
        // The same cause in the same words, wherever it moves within its file.
        let mut causes: Vec<String> = Vec::new();
        for cause in &danger.causes {
            let (found, file) = place(cause.place);
            let line = found.map_or_else(String::new, |(_, line)| line);
            causes.push(sha256_list([cause.what.as_str(), &file, &line]));
        }
        causes.sort();
        let related =
            danger.related.iter().filter_map(|&(role, node)| Some(Related { location: place(node).0?.0, role }));
        let related = related.collect();
        let location = place(danger.place).0.map(|(location, _)| location);
        let finding = self.finding(danger.kind, danger.message, location).with_related(related);
        // The digest of the line covers them too. With another input it is another violation, which nobody has accepted.
        let context = sha256_list(std::iter::once(&finding.context).chain(&causes).map(String::as_str));
        Finding { context, ..finding }
    }

    /// A further place of a finding, without the space before it.
    fn related(&self, role: Role, place: Span) -> Option<Related> {
        let start = tsrs_scanner::skip_trivia(self.file.text(), place.start).min(place.end);
        Some(Related { location: self.at(Some(start), Some(place.end))?, role })
    }

    fn too_large(&self, function: P<Node>) -> String {
        let range = trim_node_range(self.file, function);
        let line = self.at(Some(range.pos), Some(range.pos)).map_or(1, |at| at.start.line);
        let what = behavior::name_of_unit(function).map_or_else(|| "code".to_owned(), |name| format!("`{name}`"));
        format!("{what} at {}:{line} is too large to follow its promises", self.name)
    }
}

/// Whether a type-aware finding is about a type that could not be resolved. The rules say so only in their text, each in
/// its own words.
fn is_about_unresolved(message: &str) -> bool {
    ["error typed", "`error` typed", "`error` type typed"].iter().any(|words| message.contains(words))
        || message.ends_with("value of type error")
}

/// Upstream rule messages append advice after the first sentence, some of which our policy forbids (`void`). The
/// remediation of our own rule replaces it.
fn first_sentence(text: &str) -> String {
    let end = text.find(". ").or_else(|| text.find(".\n")).unwrap_or(text.len());
    text.get(..end).unwrap_or(text).trim_end_matches('.').to_owned()
}

fn visit(node: P<Node>, visitor: &mut dyn FnMut(P<Node>)) {
    visitor(node);
    node.for_each_child(&mut |child| {
        visit(child, visitor);
        false
    });
}

/// Converts compiler diagnostics to findings; hints that are not errors are left out.
pub(crate) fn compiler_findings(
    diagnostics: &[P<tsrs_ast::Diagnostic>],
    working_directory: &str,
) -> Result<Vec<Finding>, String> {
    // One line index per file: a large file can have thousands of diagnostics.
    let mut files: BTreeMap<String, FileFacts<'static>> = BTreeMap::new();
    let mut findings = Vec::new();
    for &diagnostic in diagnostics {
        if diagnostic.category() != Category::Error {
            continue;
        }
        let mut text = Vec::new();
        tsrs_compiler::diagnosticwriter::write_flattened_diagnostic_message(&mut text, diagnostic, "\n");
        let message = String::from_utf8_lossy(&text).into_owned();
        let code = u32::try_from(diagnostic.code()).map_err(|_| format!("invalid diagnostic code: {message}"))?;
        let kind = FindingKind::Compiler(code);
        findings.push(match diagnostic.file() {
            None => Finding::project(kind, message),
            Some(file) => {
                let facts =
                    files.entry(file.file_name().to_owned()).or_insert_with(|| FileFacts::new(file, working_directory));
                facts.finding(kind, message, facts.at(diagnostic.pos(), diagnostic.end()))
            }
        });
    }
    Ok(findings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_configured_rule_exists_and_has_a_kind() {
        let rules = type_aware_rules().unwrap_or_default();
        assert_eq!(rules.len(), 9);
        for rule in &rules {
            assert!(tsrs_lint::registry::create_rule(rule).is_ok(), "{}", rule.name);
            assert!(rule_kind(&rule.name).is_some(), "{}", rule.name);
        }
    }

    #[test]
    fn a_type_test_names_exactly_one_error() {
        for text in
            ["// @ts-expect-error TS2345", "/* @ts-expect-error  TS2345: why */", "@ts-expect-error\tTS2345 why"]
        {
            assert_eq!(expected_code(text), Some(2345), "{text}");
        }
        for text in ["", " why", " 2345", "TS2345", " TS", " TS2345x", " TS2345,TS1", " why TS2345", " TS99999999999"] {
            assert_eq!(expected_code(&format!("// @ts-expect-error{text}")), None, "{text}");
        }
    }

    #[test]
    fn unresolved_types_are_told_from_any_and_from_names() {
        for message in [
            "Unsafe assignment of an error typed value",
            "Unsafe argument of type error typed assigned to a parameter of type string",
            "Unsafe member access .a on an `error` typed value",
            "Unsafe call of a(n) `error` type typed value",
            "Unsafe return of a value of type error",
        ] {
            assert!(is_about_unresolved(message), "{message}");
        }
        for message in [
            "Unsafe assignment of an any value",
            "Unsafe member access .error on an `any` value",
            "Unsafe type assertion: type '\"error\"' is more narrow than the original type",
        ] {
            assert!(!is_about_unresolved(message), "{message}");
        }
    }

    #[test]
    fn upstream_advice_is_dropped() {
        assert_eq!(first_sentence("Promises must be awaited. Or use `void`."), "Promises must be awaited");
        assert_eq!(first_sentence("Unsafe call."), "Unsafe call");
    }

    #[test]
    fn paths_are_relative_inside_the_working_directory_only() {
        assert_eq!(display_path("/w/src/a.ts", "/w"), "src/a.ts");
        assert_eq!(display_path("/work/a.ts", "/w"), "/work/a.ts");
    }
}
