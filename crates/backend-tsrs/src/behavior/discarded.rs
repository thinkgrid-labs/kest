//! Promises that are discarded although the code looks as if something took care of them.
//!
//! The rule for discarded promises accepts any function as a handler, and counts a promise as handled once it is passed
//! on. Both are right as a rule and wrong where the function is written out and shows the opposite: a handler that always
//! fails itself, or a function that never touches the promise it is given.

use tsrs_ast::{Kind, Node};
use tsrs_core::P;
use tsrs_lint::rule::RuleContext;

use super::outcome::{Fate, Outcomes, bare, below, member};
use super::{Loss, MAX_STEPS, Walked, origin};
use crate::promises::Packages;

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
        } else if let Some(handler) = found {
            walked.losses.push(Loss {
                place: handler,
                message: "this handler always fails, so nothing handles the rejection".to_owned(),
                related: Vec::new(),
                promises_from: Vec::new(),
            });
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
    fn faulty_handler(&mut self, chain: P<Node>) -> Option<P<Node>> {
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
                if self.is_faulty(handler) {
                    return Some(handler);
                }
            }
            if name != "finally" {
                return None;
            }
            chain = before;
        }
    }

    /// Whether `handler` throws, whatever it is given.
    fn is_faulty(&mut self, handler: P<Node>) -> bool {
        let Some(function) = self.fixed_function(bare(handler)) else { return false };
        if function.body_data().is_some_and(|body| body.asterisk_token.is_some()) {
            return false;
        }
        let Some(body) = function.body() else { return false };
        if let Some(&known) = self.failing.get(&function) {
            return known;
        }
        let fails =
            if body.kind() == Kind::Block { self.always_fails(body.statements()) } else { self.is_rejection(body) };
        self.failing.insert(function, fails);
        fails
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
}
