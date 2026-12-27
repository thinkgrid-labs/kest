//! Promises that are kept in a variable and get no handler in time.
//!
//! The type-aware rules see a promise that is dropped where it is made. One that is stored first looks fine at every
//! single place; only the order of these places shows that it can fail while nobody is there to handle it. So each
//! function that stores a promise in a local variable is walked through once, in the order in which it runs.
//!
//! What cannot be followed is left alone, never guessed at: other names for the same promise, properties, variables that
//! an inner function uses, promises handed to other code. `docs/rules.md` lists it all.
//!
//! The budget counts steps and not time, so the same source gets the same answer on every machine. Running out of it is
//! not a finding: the check then counts as not done, and there is no verdict.

mod conditions;
mod discarded;
mod flow;
mod outcome;

use std::collections::{HashMap, HashSet};

use kest_core::{LibraryFunction, Role};
use tsrs_ast::{Kind, ModifierFlags, Node, Symbol};
use tsrs_core::P;
use tsrs_lint::rule::{RuleContext, trim_node_range};

use crate::promises::{Packages, symbol_of};
pub(crate) use discarded::{discarded_chain, examine_discarded, passes_result};
use flow::{Started, Walk};
use outcome::{Fate, Outcomes};
pub(crate) use outcome::{bare, below};

/// How many steps the walk through one function can take: about 4,500 times what the largest function seen in 17
/// projects needs.
const MAX_STEPS: usize = 2_000_000;

/// Longest name of a called function that a message repeats, in characters.
const MAX_NAME: usize = 60;

/// A part of the source text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Span {
    pub(crate) start: u32,
    pub(crate) end: u32,
}

/// Where `node` is, with the space before it.
fn span(node: P<Node>) -> Span {
    Span { start: node.pos().source_offset().unwrap_or(0), end: node.end().source_offset().unwrap_or(0) }
}

fn inside(inner: Span, outer: Span) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

/// A promise that gets lost.
pub(crate) struct Loss {
    /// The variable, where the promise is put into it.
    pub(crate) place: P<Node>,
    pub(crate) message: String,
    /// Where it gets lost. A place can be listed twice.
    pub(crate) related: Vec<(Role, Span)>,
    pub(crate) promises_from: Vec<LibraryFunction>,
}

/// What the walks through one file found.
#[derive(Default)]
pub(crate) struct Walked {
    pub(crate) losses: Vec<Loss>,
    /// The functions whose budget ran out.
    pub(crate) unfinished: Vec<P<Node>>,
}

/// A local variable that holds promises.
struct Variable {
    name: &'static str,
    /// The block that it is declared in.
    scope: Span,
    is_list: bool,
    /// Whether it is a list that no other code gets hold of, so that what is added later has no handler there.
    is_own_list: bool,
    /// The function that it is declared in.
    unit: P<Node>,
    /// Where it is used, in the order of the source.
    uses: Vec<u32>,
    /// Whether other functions or files can reach it. Then it is not followed.
    escapes: bool,
}

impl Variable {
    fn is_used_in(&self, place: Span) -> bool {
        let first = self.uses.partition_point(|&at| at < place.start);
        self.uses.get(first).is_some_and(|&at| at < place.end)
    }
}

/// Something that an assignment changes.
#[derive(Clone, Copy, Debug)]
enum Written {
    /// A variable, by the place of its declaration.
    Variable(u32),
    /// A property of any object.
    Property(&'static str),
}

/// What the names in one file stand for.
#[derive(Default)]
struct Names {
    /// The names that are followed variables, with the position of the variable. Declarations are among them.
    uses: HashMap<P<Node>, usize>,
    /// All assignments, in the order of the source.
    writes: Vec<(u32, Written)>,
    /// The one function that assigns to a variable, by the place of its declaration. None if there are several.
    writers: HashMap<u32, Option<P<Node>>>,
}

/// Whether `node` declares a variable that a promise could be kept in. Looks at types only where the syntax fits.
pub(crate) fn is_candidate(node: P<Node>) -> bool {
    if node.kind() != Kind::VariableDeclaration || node.name().is_none_or(|name| name.kind() != Kind::Identifier) {
        return false;
    }
    let Some(list) = node.parent().filter(|list| list.kind() == Kind::VariableDeclarationList) else { return false };
    let Some(statement) = list.parent() else { return false };
    if matches!(statement.kind(), Kind::ForInStatement | Kind::ForOfStatement)
        || tsrs_ast::has_syntactic_modifier(statement, ModifierFlags::Export)
        || tsrs_ast::has_syntactic_modifier(statement, ModifierFlags::Ambient)
    {
        return false;
    }
    let makes_something = |value: P<Node>| match bare(value).kind() {
        Kind::CallExpression | Kind::NewExpression | Kind::ConditionalExpression | Kind::Identifier => true,
        Kind::ArrayLiteralExpression => {
            let makes = |one: &P<Node>| matches!(bare(*one).kind(), Kind::CallExpression | Kind::NewExpression);
            node.type_node().is_some() || bare(value).elements().iter().any(makes)
        }
        _ => false,
    };
    match node.initializer() {
        Some(value) if tsrs_ast::is_var_const(node) => makes_something(value),
        Some(_) => true,
        None => node.type_node().is_some(),
    }
}

/// The variables among `candidates` that hold a promise or a list of them, and the position of each by its symbol.
fn variables_of(candidates: &[P<Node>], outcomes: &mut Outcomes<'_, '_>) -> (Vec<Variable>, HashMap<P<Symbol>, usize>) {
    let mut variables = Vec::new();
    let mut by_symbol: HashMap<P<Symbol>, usize> = HashMap::new();
    let texts: HashSet<&str> = candidates.iter().filter_map(|one| one.name()).map(|name| name.text()).collect();
    for &candidate in candidates {
        let Some(name) = candidate.name() else { continue };
        // Another name matters only for a promise that is followed under its first one.
        let first = candidate.initializer().map(bare).filter(|value| value.kind() == Kind::Identifier);
        if first.is_some_and(|first| tsrs_ast::is_var_const(candidate) && !texts.contains(first.text())) {
            continue;
        }
        let value_type = outcomes.context.checker.get_type_at_location(name);
        let is_list = outcomes.is_promise_list(value_type);
        if !is_list && !outcomes.is_promise(value_type) {
            continue;
        }
        let Some(symbol) = symbol_of(name, outcomes.context) else { continue };
        // `var` can declare the same variable again.
        if by_symbol.contains_key(&symbol) {
            continue;
        }
        by_symbol.insert(symbol, variables.len());
        let scope = tsrs_ast::get_enclosing_block_scope_container(candidate).unwrap_or(candidate);
        let is_block = tsrs_ast::get_combined_node_flags(candidate).intersects(tsrs_ast::NodeFlags::BlockScoped);
        let whole = Span { start: 0, end: u32::MAX };
        let scope = if is_block { span(scope) } else { whole };
        let name = name.text();
        variables.push(Variable {
            name,
            scope,
            is_list,
            is_own_list: is_list,
            unit: candidate,
            uses: Vec::new(),
            escapes: false,
        });
    }
    (variables, by_symbol)
}

/// Walks through every function that declares one of `candidates`.
pub(crate) fn examine(candidates: &[P<Node>], packages: &mut Packages, context: &mut RuleContext<'_>) -> Walked {
    let mut outcomes = Outcomes::new(context);
    let (mut variables, by_symbol) = variables_of(candidates, &mut outcomes);
    if variables.is_empty() {
        return Walked::default();
    }
    let file = outcomes.context.source_file;
    let mut scan = Scan {
        texts: variables.iter().map(|variable| variable.name).collect(),
        by_symbol,
        uses: Vec::new(),
        names: Names::default(),
        context: outcomes.context,
    };
    scan.visit(file.as_node(), file.as_node());
    let Scan { uses, mut names, .. } = scan;

    // A script shares its variables with all other scripts.
    let is_script = !tsrs_ast::is_external_or_common_js_module(file);
    for used in uses.iter().filter(|used| used.declares) {
        if let Some(variable) = variables.get_mut(used.variable) {
            variable.unit = used.unit;
        }
    }
    for used in &uses {
        let Some(variable) = variables.get_mut(used.variable) else { continue };
        if used.unit != variable.unit || used.escapes || (is_script && used.unit == file.as_node()) {
            variable.escapes = true;
        }
        if !used.declares {
            variable.is_own_list = variable.is_own_list && keeps_list(used.name);
            variable.uses.push(span(used.name).start);
        }
    }
    let (mut units, mut known) = (Vec::new(), HashSet::new());
    for used in &uses {
        if variables.get(used.variable).is_some_and(|variable| !variable.escapes) {
            names.uses.insert(used.name, used.variable);
            if known.insert(used.unit) {
                units.push(used.unit);
            }
        }
    }
    for variable in &mut variables {
        let unit = span(variable.unit);
        if !inside(variable.scope, unit) {
            variable.scope = unit;
        }
    }

    let mut walked = Walked::default();
    for unit in units {
        let body = match unit.kind() {
            Kind::SourceFile | Kind::ModuleBlock => unit,
            _ => match unit.body() {
                Some(body) if body.kind() == Kind::Block => body,
                _ => continue,
            },
        };
        outcomes.allow(MAX_STEPS);
        let mut walk = Walk::new(&mut outcomes, &names, &variables, unit);
        walk.run(body);
        let started = walk.started;
        if outcomes.is_spent() {
            walked.unfinished.push(unit);
            continue;
        }
        for one in started.into_iter().filter(|one| !one.losses.is_empty()) {
            let Some(variable) = variables.get(one.variable) else { continue };
            walked.losses.push(Loss {
                place: one.place,
                message: message(&one, variable, outcomes.context),
                related: one.losses,
                promises_from: packages.origin_of_value(one.made, outcomes.context),
            });
        }
    }
    walked
}

/// Whether nobody else holds the list `name` after this use: something is done with it at once, or with its elements.
fn keeps_list(name: P<Node>) -> bool {
    let Some(parent) = name.parent() else { return false };
    match parent.kind() {
        Kind::PropertyAccessExpression | Kind::ReturnStatement | Kind::SpreadElement => true,
        Kind::ForOfStatement => parent.as_for_in_or_of_statement().expression == name,
        Kind::CallExpression => outcome::member(bare(parent.as_call_expression().expression))
            .is_some_and(|(object, _)| object.kind() == Kind::Identifier && object.text() == "Promise"),
        _ => false,
    }
}

/// What happens to the promise. If it gets lost in several ways, the first of them that would show is told.
fn message(started: &Started, variable: &Variable, context: &RuleContext<'_>) -> String {
    let name = variable.name;
    let from = match origin(started.made, context) {
        Some(origin) if variable.is_list => format!("a promise from `{origin}` in `{name}`"),
        Some(origin) => format!("the promise from `{origin}` in `{name}`"),
        None if variable.is_list => format!("a promise in `{name}`"),
        None => format!("the promise in `{name}`"),
    };
    let has = |role: Role| started.losses.iter().any(|&(other, _)| other == role);
    if has(Role::WaitsHere) {
        format!("{from} can be rejected before it has a handler, because the function waits for something else first")
    } else if has(Role::OverwrittenHere) {
        format!("{from} is replaced before it has a handler")
    } else if variable.uses.is_empty() {
        format!("{from} is never used, so nothing handles its rejection")
    } else {
        format!("{from} never gets a handler on one of the ways through the function")
    }
}

/// Whether a file can return a promise past its error handling. That takes these words: the compiler does not accept
/// keywords that are written with escapes.
pub(crate) fn may_escape(text: &str) -> bool {
    text.contains("async") && (text.contains("try") || text.contains("using"))
}

/// What it means that `value` is returned without `await`, and the places that this concerns. None if it means nothing:
/// the promise cannot be rejected and nothing runs too early.
pub(crate) fn escape(value: P<Node>, context: &mut RuleContext<'_>) -> Option<(String, Vec<(Role, Span)>)> {
    let mut related = Vec::new();
    let mut child = value;
    while let Some(parent) = child.parent() {
        if tsrs_ast::is_function_like(parent) {
            // An `async` generator waits for what it returns, at the `return`.
            if parent.body_data().is_some_and(|body| body.asterisk_token.is_some()) {
                return None;
            }
            break;
        }
        if parent.kind() == Kind::TryStatement {
            let attempt = parent.as_try_statement();
            if let Some(clause) = attempt.catch_clause.filter(|_| child == attempt.try_block) {
                related.push((Role::NotCaughtHere, first_word(clause, "catch", context)));
            }
            if let Some(finally) = attempt.finally_block.filter(|&finally| child != finally) {
                related.push((Role::NotAwaitedHere, first_word(finally, "{", context)));
            }
        }
        child = parent;
    }
    let mut outcomes = Outcomes::new(context);
    outcomes.allow(MAX_STEPS);
    let (can_fail, waits) = (outcomes.fate(value) != Fate::CannotFail, outcomes.waits(value));
    let has = |role: Role| related.iter().any(|&(other, _)| other == role);
    let (is_uncaught, is_early) = (can_fail && has(Role::NotCaughtHere), waits && has(Role::NotAwaitedHere));
    let consequence = match (is_uncaught, is_early) {
        (true, true) => "if it is rejected, `catch` does not run, and `finally` does not wait for it",
        (true, false) => "if it is rejected, the `catch` around it does not run",
        (false, true) => "`finally` runs before it is settled",
        // Without `try`, the function holds something with `using`.
        (false, false) if waits && related.is_empty() => "what `using` holds is released before it is settled",
        (false, false) => return None,
    };
    Some((format!("this promise is returned without `await`: {consequence}"), related))
}

/// The place of the `word` that `node` starts with.
fn first_word(node: P<Node>, word: &str, context: &RuleContext<'_>) -> Span {
    let start = trim_node_range(context.source_file, node).pos;
    Span { start, end: start.saturating_add(u32::try_from(word.len()).unwrap_or(0)) }
}

/// The function whose call makes a promise, as it is written.
fn origin(made: P<Node>, context: &RuleContext<'_>) -> Option<String> {
    let callee = match made.kind() {
        Kind::CallExpression => made.as_call_expression().expression,
        Kind::NewExpression => return Some("new Promise".to_owned()),
        _ => return None,
    };
    let range = trim_node_range(context.source_file, callee);
    let (start, end) = (usize::try_from(range.pos).ok()?, usize::try_from(range.end).ok()?);
    let text = context.source_file.text().get(start..end)?;
    let is_name = text.chars().count() <= MAX_NAME && !text.contains(['\n', '\r', '`']);
    is_name.then(|| text.to_owned())
}

/// The name of `function` for a message.
pub(crate) fn name_of_unit(unit: P<Node>) -> Option<&'static str> {
    let is_named = |name: &P<Node>| name.kind() == Kind::Identifier;
    let own = if unit.kind() == Kind::SourceFile { None } else { unit.name() };
    let given = || unit.parent().filter(|parent| parent.kind() == Kind::VariableDeclaration)?.name();
    own.or_else(given).filter(is_named).map(|name| name.text())
}

/// One name that stands for a followed variable.
struct Used {
    name: P<Node>,
    variable: usize,
    unit: P<Node>,
    declares: bool,
    /// Whether other files can reach the variable through it.
    escapes: bool,
}

/// One pass over a file, to find out what its names stand for.
struct Scan<'s, 'c> {
    texts: HashSet<&'static str>,
    by_symbol: HashMap<P<Symbol>, usize>,
    uses: Vec<Used>,
    names: Names,
    context: &'s mut RuleContext<'c>,
}

impl Scan<'_, '_> {
    fn visit(&mut self, node: P<Node>, unit: P<Node>) {
        if tsrs_ast::is_type_node(node) {
            return;
        }
        let starts_unit = tsrs_ast::is_function_like(node)
            || tsrs_ast::is_class_like(node)
            || matches!(node.kind(), Kind::ModuleBlock | Kind::ClassStaticBlockDeclaration);
        let unit = if starts_unit { node } else { unit };
        match node.kind() {
            Kind::Identifier => self.name(node, unit),
            Kind::BinaryExpression if tsrs_ast::is_assignment_expression(node, false) => {
                self.written(node.as_binary_expression().left, unit);
            }
            Kind::PrefixUnaryExpression => {
                let prefix = node.as_prefix_unary_expression();
                if matches!(prefix.operator, Kind::PlusPlusToken | Kind::MinusMinusToken) {
                    self.written(prefix.operand, unit);
                }
            }
            Kind::PostfixUnaryExpression => self.written(node.as_postfix_unary_expression().operand, unit),
            Kind::DeleteExpression => {
                if let Some(target) = node.expression() {
                    self.written(target, unit);
                }
            }
            Kind::ForInStatement | Kind::ForOfStatement => {
                let target = node.as_for_in_or_of_statement().initializer;
                if target.kind() != Kind::VariableDeclarationList {
                    self.written(target, unit);
                }
            }
            _ => {}
        }
        node.for_each_child(&mut |child| {
            self.visit(child, unit);
            false
        });
    }

    fn name(&mut self, name: P<Node>, unit: P<Node>) {
        if !self.texts.contains(name.text()) {
            return;
        }
        let parent = name.parent();
        let escapes = parent.is_some_and(|parent| parent.kind() == Kind::ExportSpecifier);
        let symbol = if escapes {
            // `export { saved }`: the name of the export, which stands for the variable.
            parent.and_then(|parent| self.context.checker.get_export_specifier_local_target_symbol(parent))
        } else {
            symbol_of(name, self.context)
        };
        let Some(&variable) = symbol.and_then(|symbol| self.by_symbol.get(&symbol)) else { return };
        let declares =
            parent.is_some_and(|parent| parent.kind() == Kind::VariableDeclaration && parent.name() == Some(name));
        self.uses.push(Used { name, variable, unit, declares, escapes });
    }

    /// Notes that an assignment changes `target`.
    fn written(&mut self, target: P<Node>, unit: P<Node>) {
        let target = bare(target);
        let at = span(target).start;
        match target.kind() {
            Kind::Identifier => {
                let declaration = symbol_of(target, self.context).and_then(|symbol| symbol.value_declaration());
                let Some(root) = declaration.map(|declaration| span(declaration).start) else { return };
                self.names.writes.push((at, Written::Variable(root)));
                let writers = &mut self.names.writers;
                let writer = writers.get(&root).copied().unwrap_or(Some(unit)).filter(|&writer| writer == unit);
                writers.insert(root, writer);
            }
            Kind::PropertyAccessExpression => {
                if let Some(name) = target.name() {
                    self.names.writes.push((at, Written::Property(name.text())));
                }
            }
            // `list[index] = ...` changes the list.
            Kind::ElementAccessExpression => self.written(target.as_element_access_expression().expression, unit),
            Kind::ArrayLiteralExpression | Kind::ObjectLiteralExpression => {
                let mut inner = Vec::new();
                outcome::below(target, &mut |node| {
                    let is_target = matches!(node.kind(), Kind::Identifier | Kind::PropertyAccessExpression);
                    if is_target {
                        inner.push(node);
                    }
                    !is_target
                });
                for target in inner {
                    self.written(target, unit);
                }
            }
            _ => {}
        }
    }
}
