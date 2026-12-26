//! What the reused type-aware rules of tsrs 7.1.0 pass over, looked at here.
//!
//! tsrs ported these rules from tsgolint before a round of fixes there. Four of the missing fixes let ordinary code
//! past the policy, so they are made up for here; rarer ones are listed in `validation/known.json`. After an upgrade
//! of tsrs, the comparison with tsgolint shows which parts can go.

use kest_core::FindingKind;
use tsrs_ast::{Kind, Node, SourceFile};
use tsrs_checker::{Checker, ContextFlags, SignatureKind, Type, TypeFlags};
use tsrs_core::P;
use tsrs_lint::protocol::Range;
use tsrs_lint::rule::{Listener, Rule, RuleContext, trim_node_range};
use tsrs_lint::utils;

/// The message for a type that could not be resolved, in the words that mark it as such.
const UNSAFE_ERROR: &str = "Unsafe assignment of an error typed value";

/// A finding, the node it is about and what is wrong.
type Gap = (P<Node>, FindingKind, &'static str);

/// Looks at one node of the syntax tree.
pub(crate) fn examine(node: P<Node>, checker: &mut Checker) -> Vec<Gap> {
    match node.kind() {
        // An assignment target such as `({ a: b } = value)` is not a value.
        Kind::ObjectLiteralExpression if !tsrs_ast::is_assignment_target(node) => skipped_properties(node, checker),
        Kind::MethodDeclaration => misused_method(node, checker).into_iter().collect(),
        Kind::ClassDeclaration | Kind::ClassExpression => unsafe_base(node, checker).into_iter().collect(),
        _ => Vec::new(),
    }
}

/// Runs `rule` on `node`, and on what its own traversal does not lead it to.
pub(crate) fn visit(name: &str, rule: &mut dyn Rule, listener: Listener, node: P<Node>, context: &mut RuleContext<'_>) {
    // Waiting for a promise in `finally` is what the method is for, although its type says `() => void`
    // (<https://github.com/oxc-project/tsgolint/pull/1479>).
    if name == "no-misused-promises" && is_promise_finally(node, context) {
        return;
    }
    if rule.listens_to(listener) {
        rule.visit(listener, node, context);
    }
    // The rule only looks at statements, so `() => void save()` and `return void save()` would discard a promise
    // unseen (<https://github.com/oxc-project/tsgolint/pull/1471> covers the first). It reads nothing of the statement
    // but its expression, and a `void` expression has one as well.
    if name == "no-floating-promises" && listener == Listener::Enter(Kind::VoidExpression) {
        rule.visit(Listener::Enter(Kind::ExpressionStatement), node, context);
    }
}

fn is_promise_finally(node: P<Node>, context: &mut RuleContext<'_>) -> bool {
    if node.kind() != Kind::CallExpression {
        return false;
    }
    let callee = node.as_call_expression().expression;
    if callee.kind() != Kind::PropertyAccessExpression || callee.name().is_none_or(|name| name.text() != "finally") {
        return false;
    }
    let Some(receiver) = callee.expression() else { return false };
    let receiver = context.checker.get_type_at_location(receiver);
    let receiver = context.checker.get_apparent_type(receiver);
    utils::union_type_parts(&receiver)
        .iter()
        .any(|&part| utils::is_builtin_symbol_like(context.program, context.checker, part, &["Promise"]))
}

/// `any` values after the first property whose value is an assignment, as in `{ a: (n = 1), b: anyValue }`
/// (<https://github.com/oxc-project/tsrs/issues/1505>). Looks at exactly the properties that the rule skips, in the
/// same way.
fn skipped_properties(literal: P<Node>, checker: &mut Checker) -> Vec<Gap> {
    let value = |property: P<Node>| {
        let value = match property.kind() {
            Kind::PropertyAssignment => property.initializer(),
            Kind::ShorthandPropertyAssignment => property.name(),
            _ => None,
        };
        value.map(tsrs_ast::skip_parentheses)
    };
    let is_assignment =
        |property: P<Node>| value(property).is_some_and(|value| tsrs_ast::is_assignment_expression(value, false));
    let mut found = Vec::new();
    for &property in literal.properties().iter().skip_while(|&&property| !is_assignment(property)) {
        let Some(value) = value(property) else { continue };
        let sender = checker.get_type_at_location(value);
        if !sender.flags().intersects(TypeFlags::Any) {
            // A generic type with `any` inside it, such as `any[]` where `string[]` is expected.
            if tsrs_checker::is_non_deferred_type_reference(sender)
                && let Some(receiver) = checker.get_contextual_type(value, ContextFlags::None)
                && utils::is_unsafe_assignment(sender, receiver, checker, Some(value)).is_some()
            {
                found.push((property, FindingKind::UnsafeAny, "Unsafe assignment between incompatible types"));
            }
            continue;
        }
        let receiver = checker.get_contextual_type(value, ContextFlags::None);
        if !receiver.is_some_and(|receiver| receiver.flags().intersects(TypeFlags::Unknown)) {
            let is_error = utils::is_intrinsic_error_type(sender);
            let message = if is_error { UNSAFE_ERROR } else { "Unsafe assignment of an any value" };
            found.push((property, FindingKind::UnsafeAny, message));
        }
    }
    found
}

/// An `async` method where the expected object can also be absent, as in `open({ async onClose() {} })` with an
/// optional parameter (<https://github.com/oxc-project/tsgolint/pull/1480>). The rule asks the whole union for the
/// property, and `undefined` has none.
fn misused_method(method: P<Node>, checker: &mut Checker) -> Option<Gap> {
    let object = method.parent().filter(|parent| parent.kind() == Kind::ObjectLiteralExpression)?;
    let name = method.name().filter(|name| name.kind() != Kind::ComputedPropertyName)?;
    let expected = checker.get_contextual_type(object, ContextFlags::None)?;
    let parts = utils::union_type_parts(&expected);
    if parts.len() < 2 {
        return None;
    }
    let method_type = checker.get_type_at_location(method);
    if returns(checker, method, method_type) != Some(Returns::Promise) {
        return None;
    }
    for &part in parts {
        let Some(property) = checker.get_property_of_type(part, name.text()) else { continue };
        let Some(property) = checker.get_type_of_symbol_at_location(property, Some(name)) else { continue };
        if returns(checker, name, property) == Some(Returns::Nothing) {
            let message = "Promise-returning function provided to property where a void return was expected";
            return Some((method, FindingKind::MisusedPromise, message));
        }
    }
    None
}

/// A callback that returns a promise, returned where a callback without a result is expected, in the two forms that the
/// rule does not look at: `() => async () => { ... }`, which has no `return`, and a `return` in a function whose result
/// type is in parentheses, as in `(): (() => void) => { ... }`.
pub(crate) fn returned_callback(node: P<Node>, checker: &mut Checker) -> Option<P<Node>> {
    let value = match node.kind() {
        Kind::ArrowFunction => node.body().filter(|body| body.kind() != Kind::Block)?,
        Kind::ReturnStatement => {
            let value = node.expression()?;
            let function = tsrs_ast::get_containing_function(node)?;
            function.type_node().filter(|written| written.kind() == Kind::ParenthesizedType)?;
            value
        }
        _ => return None,
    };
    // Most returned values are no functions, and their own type is known already.
    let value_type = checker.get_type_at_location(value);
    let value_type = checker.get_apparent_type(value_type);
    if returns(checker, value, value_type) != Some(Returns::Promise) {
        return None;
    }
    let expected = checker.get_contextual_type(value, ContextFlags::None)?;
    (returns(checker, value, expected) == Some(Returns::Nothing)).then_some(value)
}

/// Callbacks that return a promise among the values that `node` chooses from, where a callback without a result is
/// expected: `const run: () => void = isReady ? async () => { ... } : () => {}`. The compiler drops the narrower type from
/// the type of the whole, which is all that the rule looks at.
pub(crate) fn chosen_callbacks(node: P<Node>, checker: &mut Checker) -> Vec<P<Node>> {
    let is_choice = node.kind() == Kind::ConditionalExpression
        || (node.kind() == Kind::BinaryExpression && tsrs_ast::is_logical_or_coalescing_binary_expression(node));
    if !is_choice || is_part_of_choice(node) {
        return Vec::new();
    }
    let mut callbacks = Vec::new();
    let mut open = vec![node];
    while let Some(value) = open.pop() {
        let value = tsrs_ast::skip_parentheses(value);
        if value.kind() == Kind::ConditionalExpression {
            let choice = value.as_conditional_expression();
            open.extend([choice.when_false, choice.when_true]);
        } else if value.kind() == Kind::BinaryExpression && tsrs_ast::is_logical_or_coalescing_binary_expression(value)
        {
            let choice = value.as_binary_expression();
            open.push(choice.right());
            // The left side of `&&` is only a result when it is no function.
            if choice.operator_token.kind() != Kind::AmpersandAmpersandToken {
                open.push(choice.left);
            }
        } else if can_be_function(value) {
            let value_type = checker.get_type_at_location(value);
            let value_type = checker.get_apparent_type(value_type);
            if returns(checker, value, value_type) == Some(Returns::Promise) {
                callbacks.push(value);
            }
        }
    }
    if callbacks.is_empty() {
        return callbacks;
    }
    let whole = checker.get_type_at_location(node);
    let whole = checker.get_apparent_type(whole);
    // The rule sees these.
    if returns(checker, node, whole) == Some(Returns::Promise) {
        return Vec::new();
    }
    let expected = checker.get_contextual_type(node, ContextFlags::None);
    if expected.is_none_or(|expected| returns(checker, node, expected) != Some(Returns::Nothing)) {
        return Vec::new();
    }
    callbacks
}

/// Whether the value of `node` can be a function, by syntax alone. Most choices are between other things.
fn can_be_function(node: P<Node>) -> bool {
    match node.kind() {
        Kind::ArrowFunction
        | Kind::FunctionExpression
        | Kind::Identifier
        | Kind::PropertyAccessExpression
        | Kind::ElementAccessExpression
        | Kind::CallExpression
        | Kind::NonNullExpression
        | Kind::AsExpression
        | Kind::SatisfiesExpression
        | Kind::TypeAssertionExpression
        | Kind::AwaitExpression => true,
        Kind::BinaryExpression => {
            node.as_binary_expression().operator_token.kind() == Kind::CommaToken
                || tsrs_ast::is_assignment_expression(node, false)
        }
        _ => false,
    }
}

/// Whether `node` is one of the values of a larger choice, only decides something, or its type is asserted.
fn is_part_of_choice(node: P<Node>) -> bool {
    let mut child = node;
    while let Some(parent) = child.parent() {
        match parent.kind() {
            Kind::ParenthesizedExpression => child = parent,
            Kind::ConditionalExpression => return parent.as_conditional_expression().condition != child,
            Kind::BinaryExpression => return tsrs_ast::is_logical_or_coalescing_binary_expression(parent),
            Kind::AsExpression
            | Kind::SatisfiesExpression
            | Kind::TypeAssertionExpression
            | Kind::PrefixUnaryExpression
            | Kind::IfStatement
            | Kind::WhileStatement
            | Kind::DoStatement => return true,
            _ => return false,
        }
    }
    false
}

/// The message for one of these.
pub(crate) const CHOSEN_CALLBACK: &str = "Promise-returning function chosen where a void return was expected";

/// The message for a returned callback, in the words of the rule.
pub(crate) const RETURNED_CALLBACK: &str = "Promise-returning function provided to return value where a void return was \
                                            expected";

/// The part of a callback to mark, as the rule does.
pub(crate) fn callback_range(file: P<SourceFile>, callback: P<Node>) -> Range {
    let callback = tsrs_ast::skip_parentheses(callback);
    if !tsrs_ast::is_function_like(callback) {
        return trim_node_range(file, callback);
    }
    if let Some(written) = callback.type_node() {
        return trim_node_range(file, written);
    }
    if callback.kind() == Kind::ArrowFunction
        && let Some(arrow) = callback.as_arrow_function().equals_greater_than_token
    {
        return trim_node_range(file, arrow);
    }
    utils::get_function_head_loc(file, callback)
}

#[derive(PartialEq, Eq)]
enum Returns {
    Promise,
    Nothing,
}

/// What a function of type `function` returns. A promise from any signature decides.
fn returns(checker: &mut Checker, node: P<Node>, function: P<Type>) -> Option<Returns> {
    let mut found = None;
    for &part in utils::union_type_parts(&function) {
        for &signature in checker.get_signatures_of_type(part, SignatureKind::Call) {
            let result = checker.get_return_type_of_signature(signature);
            if utils::is_thenable_type(checker, node, result) {
                return Some(Returns::Promise);
            }
            if result.flags().intersects(TypeFlags::Void) {
                found = Some(Returns::Nothing);
            }
        }
    }
    found
}

/// A class whose base class is `any`, which makes every inherited member `any`
/// (<https://github.com/oxc-project/tsgolint/pull/1542>).
fn unsafe_base(class: P<Node>, checker: &mut Checker) -> Option<Gap> {
    let base = tsrs_ast::get_extends_heritage_clause_elements(class).first()?.expression()?;
    let base_type = checker.get_type_at_location(base);
    if !base_type.flags().intersects(TypeFlags::Any) {
        return None;
    }
    let message = if utils::is_intrinsic_error_type(base_type) {
        "Unsafe use of an error typed value as a base class"
    } else {
        "Unsafe use of an any value as a base class"
    };
    // Where the rule reports the member that is taken from an `any` value.
    let place = if base.kind() == Kind::PropertyAccessExpression { base.name()? } else { base };
    Some((place, FindingKind::UnsafeAny, message))
}
