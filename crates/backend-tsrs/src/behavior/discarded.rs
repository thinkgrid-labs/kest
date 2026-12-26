//! Promises that are discarded although the code looks as if something took care of them.
//!
//! The rule for discarded promises accepts any function as a handler, and counts a promise as handled once it is passed
//! on. Both are right as a rule and wrong where the function is written out and shows the opposite: a handler that always
//! fails itself, or a function that never touches the promise it is given.

use std::collections::HashSet;

use tsrs_ast::{Kind, Node};
use tsrs_core::P;
use tsrs_lint::rule::RuleContext;

use super::outcome::{Fate, Outcomes, bare, below, member};
use super::{Loss, MAX_STEPS, Walked, origin};
use crate::promises::{Packages, symbol_of};

/// Why a handler handles nothing.
enum Fault {
    /// It throws, whatever it is given.
    Throws,
    /// It is a method that uses `this`, and is called without its object.
    NeedsReceiver,
}

/// The chain of `then`, `catch` and `finally` that `node` discards, by syntax alone.
pub(crate) fn discarded_chain(node: P<Node>) -> Option<P<Node>> {
    if !matches!(node.kind(), Kind::ExpressionStatement | Kind::VoidExpression) {
        return None;
    }
    let value = bare(node.expression()?);
    link(value).map(|_| value)
}

/// Whether `node` is a call that passes on what another call or `new` makes, by syntax alone.
pub(crate) fn passes_result(node: P<Node>) -> bool {
    node.kind() == Kind::CallExpression && node.arguments().iter().any(|&argument| is_made_here(bare(argument)))
}

fn is_made_here(value: P<Node>) -> bool {
    matches!(value.kind(), Kind::CallExpression | Kind::NewExpression)
}

/// The promise and the name in `promise.catch(...)`.
fn link(value: P<Node>) -> Option<(P<Node>, &'static str)> {
    if value.kind() != Kind::CallExpression {
        return None;
    }
    member(bare(value.as_call_expression().expression))
        .filter(|(_, name)| matches!(*name, "then" | "catch" | "finally"))
}

/// Whether the rule for discarded promises accepts `value`, because its chain has a handler for a rejection.
fn has_handler(value: P<Node>) -> bool {
    let mut value = value;
    loop {
        let handlers = if value.kind() == Kind::CallExpression { value.arguments().len() } else { 0 };
        match link(value) {
            Some((_, "catch")) => return handlers >= 1,
            Some((_, "then")) => return handlers >= 2,
            Some((before, _)) => value = before,
            None => return false,
        }
    }
}

/// Looks at `chains` for handlers that handle nothing, and at `calls` for promises passed to a function that ignores
/// them.
pub(crate) fn examine_discarded(
    chains: &[P<Node>],
    calls: &[P<Node>],
    packages: &mut Packages,
    context: &mut RuleContext<'_>,
) -> Walked {
    let mut walked = Walked::default();
    let mut outcomes = Outcomes::new(context);
    for &chain in chains.iter().filter(|&&chain| has_handler(chain)) {
        outcomes.allow(MAX_STEPS);
        let found = outcomes.faulty_handler(chain);
        if outcomes.is_spent() {
            walked.unfinished.push(unit_of(chain, outcomes.context));
        } else if let Some((handler, fault)) = found {
            let message = match fault {
                Fault::Throws => "this handler always fails, so nothing handles the rejection".to_owned(),
                Fault::NeedsReceiver => {
                    let name = member(bare(handler)).map_or("the method", |(_, name)| name);
                    format!("`{name}` uses `this` and is called without its object here, so this handler fails itself")
                }
            };
            walked.losses.push(Loss { place: handler, message, related: Vec::new(), promises_from: Vec::new() });
        }
    }
    for &call in calls {
        outcomes.allow(MAX_STEPS);
        let callee = bare(call.as_call_expression().expression);
        let mut ignored = Vec::new();
        for (index, &argument) in call.arguments().iter().enumerate() {
            if argument.kind() == Kind::SpreadElement {
                break;
            }
            let value = bare(argument);
            if is_made_here(value)
                && !has_handler(value)
                && outcomes.ignores(callee, index)
                && outcomes.is_promise_value(value)
                && outcomes.fate(value) == Fate::CanFail
            {
                ignored.push(value);
            }
        }
        if outcomes.is_spent() {
            walked.unfinished.push(unit_of(call, outcomes.context));
            continue;
        }
        for value in ignored {
            let from = origin(value, outcomes.context).map_or_else(String::new, |origin| format!(" from `{origin}`"));
            let to = origin(call, outcomes.context).map_or_else(|| "a function".to_owned(), |to| format!("`{to}`"));
            walked.losses.push(Loss {
                place: value,
                message: format!("the promise{from} is passed to {to}, which does nothing with it"),
                related: Vec::new(),
                promises_from: packages.origin_of_value(value, outcomes.context),
            });
        }
    }
    walked
}

/// The function around `node`, or the file.
fn unit_of(node: P<Node>, context: &RuleContext<'_>) -> P<Node> {
    tsrs_ast::get_containing_function(node).unwrap_or_else(|| context.source_file.as_node())
}

impl Outcomes<'_, '_> {
    /// The first handler in `chain` that is called and handles nothing.
    fn faulty_handler(&mut self, chain: P<Node>) -> Option<(P<Node>, Fault)> {
        let mut chain = chain;
        loop {
            let (before, name) = link(chain)?;
            let arguments = chain.arguments();
            if arguments.iter().any(|argument| argument.kind() == Kind::SpreadElement) || !self.is_promise_value(before)
            {
                return None;
            }
            let count = if name == "then" { 2 } else { 1 };
            for (index, &handler) in arguments.iter().take(count).enumerate() {
                // Only called if there is something to handle.
                let handles_failure = name == "catch" || index == 1;
                if handles_failure && self.fate(before) == Fate::CannotFail {
                    continue;
                }
                if let Some(fault) = self.fault(handler) {
                    return Some((handler, fault));
                }
            }
            if name != "finally" {
                return None;
            }
            chain = before;
        }
    }

    fn fault(&mut self, handler: P<Node>) -> Option<Fault> {
        let handler = bare(handler);
        if self.needs_receiver(handler) {
            return Some(Fault::NeedsReceiver);
        }
        let function = self.fixed_function(handler)?;
        if function.body_data().is_some_and(|body| body.asterisk_token.is_some()) {
            return None;
        }
        let body = function.body()?;
        let fails = if let Some(&known) = self.failing.get(&function) {
            known
        } else {
            let fails =
                if body.kind() == Kind::Block { self.always_fails(body.statements()) } else { self.is_rejection(body) };
            self.failing.insert(function, fails);
            fails
        };
        fails.then_some(Fault::Throws)
    }

    /// `Promise.reject(...)`.
    fn is_rejection(&mut self, value: P<Node>) -> bool {
        let value = bare(value);
        value.kind() == Kind::CallExpression
            && member(bare(value.as_call_expression().expression))
                .is_some_and(|(object, name)| name == "reject" && self.is_global(object, "Promise"))
    }

    /// Whether running `statements` always ends in an error. Only a `throw` that nothing before it can avoid counts.
    fn always_fails(&mut self, statements: &[P<Node>]) -> bool {
        for &statement in statements {
            match statement.kind() {
                Kind::ThrowStatement => return true,
                Kind::ReturnStatement => return statement.expression().is_some_and(|value| self.is_rejection(value)),
                Kind::FunctionDeclaration => continue,
                _ => {}
            }
            let may_end = |node: P<Node>| {
                matches!(
                    node.kind(),
                    Kind::ReturnStatement | Kind::WhileStatement | Kind::DoStatement | Kind::ForStatement
                )
            };
            let (mut nodes, mut can_end) = (1_usize, may_end(statement));
            let mut calls = Vec::new();
            below(statement, &mut |node| {
                nodes = nodes.saturating_add(1);
                can_end |= may_end(node);
                if node.kind() == Kind::CallExpression {
                    calls.push(node);
                }
                !can_end && !tsrs_ast::is_function_like(node)
            });
            // `process.exit()` ends the program before the `throw`.
            if !self.spend(nodes) || can_end || calls.into_iter().any(|call| self.never_returns(call)) {
                return false;
            }
        }
        false
    }

    /// Whether `method` is a method of a class of the project that uses `this`, taken from its object.
    fn needs_receiver(&mut self, method: P<Node>) -> bool {
        if method.kind() != Kind::PropertyAccessExpression {
            return false;
        }
        let Some(symbol) = symbol_of(method, self.context) else { return false };
        let &[declaration] = symbol.declarations() else { return false };
        if let Some(&known) = self.unbound.get(&declaration) {
            return known;
        }
        let is_unbound = self.uses_receiver(declaration, symbol.name());
        self.unbound.insert(declaration, is_unbound);
        is_unbound
    }

    /// Whether the method that `declaration` writes out uses `this`, and nothing in its class can bind it.
    ///
    /// Left alone is any class that could: by a decorator, by an assignment, by handing `this` to something while it is
    /// made, or in a base class.
    fn uses_receiver(&mut self, declaration: P<Node>, name: &str) -> bool {
        let Some(class) = declaration.parent().filter(|&parent| tsrs_ast::is_class_like(parent)) else { return false };
        let Some(body) = declaration.body().filter(|_| declaration.kind() == Kind::MethodDeclaration) else {
            return false;
        };
        if tsrs_ast::has_decorators(declaration)
            || tsrs_ast::has_decorators(class)
            || !tsrs_ast::get_extends_heritage_clause_elements(class).is_empty()
        {
            return false;
        }
        let (mut nodes, mut uses_this) = (0_usize, false);
        below(body, &mut |node| {
            nodes = nodes.saturating_add(1);
            uses_this |= node.kind() == Kind::ThisKeyword && receives(node) && !is_optional(node);
            node.kind() == Kind::ArrowFunction || !(tsrs_ast::is_function_like(node) || tsrs_ast::is_class_like(node))
        });
        if !self.spend(nodes) || !uses_this {
            return false;
        }
        if !self.assigned.contains_key(&class) {
            let assigned = self.assigned_in(class);
            self.assigned.insert(class, assigned);
        }
        self.assigned.get(&class).is_some_and(|assigned| assigned.as_ref().is_some_and(|names| !names.contains(name)))
    }

    /// The members that `class` assigns. None if it could assign any of them.
    fn assigned_in(&mut self, class: P<Node>) -> Option<HashSet<&'static str>> {
        let (mut nodes, mut any, mut names) = (0_usize, false, HashSet::new());
        below(class, &mut |node| {
            nodes = nodes.saturating_add(1);
            if node.kind() == Kind::ThisKeyword {
                if receives(node) {
                    if let Some(target) = assigned_member(node) {
                        any |= target.kind() == Kind::ElementAccessExpression;
                        names.extend(target.name().map(|name| name.text()));
                    }
                } else {
                    // `autoBind(this)`. Other methods run later.
                    any |= tsrs_ast::get_containing_function(node)
                        .is_none_or(|function| function.kind() != Kind::MethodDeclaration);
                }
            }
            !any
        });
        (self.spend(nodes) && !any).then_some(names)
    }
}

/// Whether `this` is the object in `this.name` or `this[name]`.
fn receives(this: P<Node>) -> bool {
    this.parent().is_some_and(|parent| {
        matches!(parent.kind(), Kind::PropertyAccessExpression | Kind::ElementAccessExpression)
            && parent.expression() == Some(this)
    })
}

/// `this?.name`.
fn is_optional(this: P<Node>) -> bool {
    this.parent().is_some_and(tsrs_ast::is_optional_chain)
}

/// `this.name` or `this[name]`, if something is assigned to it.
fn assigned_member(this: P<Node>) -> Option<P<Node>> {
    let target = this.parent()?;
    let assignment = target.parent()?;
    (tsrs_ast::is_assignment_expression(assignment, false) && assignment.as_binary_expression().left == target)
        .then_some(target)
}
