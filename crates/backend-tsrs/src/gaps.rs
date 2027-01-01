//! Where the policy and the reused type-aware rules of tsrs differ.
//!
//! tsrs ports these rules from tsgolint. Both pass over some code that the policy does not allow, and report a promise
//! that has a handler. `validation/known.json` lists the differences. After an upgrade of tsrs, try to remove each part of
//! this file: the fixtures `compiler-differences`, `jsdoc-assertions`, `object-after-assignment` and `reused-rule-gaps`
//! show whether it is still needed.

use std::borrow::Cow;

use kest_core::FindingKind;
use tsrs_ast::{Kind, Node, NodeFlags, SourceFile};
use tsrs_checker::{Checker, ContextFlags, ObjectFlags, SignatureKind, Type, TypeFlags};
use tsrs_core::P;
use tsrs_lint::protocol::Range;
use tsrs_lint::rule::{Listener, Rule, RuleContext, trim_node_range};
use tsrs_lint::utils;

/// A finding, the node it is about and what is wrong.
type Gap = (P<Node>, FindingKind, Cow<'static, str>);

/// Looks at one node of the syntax tree.
pub(crate) fn examine(node: P<Node>, checker: &mut Checker) -> Vec<Gap> {
    match node.kind() {
        Kind::MethodDeclaration => misused_method(node, checker).into_iter().collect(),
        Kind::ClassDeclaration | Kind::ClassExpression => unsafe_base(node, checker).into_iter().collect(),
        Kind::AsExpression => jsdoc_assertion(node, checker).into_iter().collect(),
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
    let before = context.diagnostics.len();
    if rule.listens_to(listener) {
        rule.visit(listener, node, context);
    }
    if name != "no-floating-promises" {
        return;
    }
    // The rule only looks at statements and at `() => void save()`, so `return void save()` would discard a promise
    // unseen. It reads nothing of a statement but its expression, and a `void` expression has one as well.
    if listener == Listener::Enter(Kind::VoidExpression)
        && tsrs_ast::walk_up_parenthesized_expressions(node.parent())
            .is_none_or(|parent| parent.kind() != Kind::ArrowFunction)
    {
        rule.visit(Listener::Enter(Kind::ExpressionStatement), node, context);
    }
    if context.diagnostics.len() > before
        && let Some(value) = discarded(node)
    {
        accept_handled_chains(before, value, context);
    }
}

/// The value that the rule for discarded promises looks at in `node`.
pub(crate) fn discarded(node: P<Node>) -> Option<P<Node>> {
    // An arrow function has no expression, and asking for one is a panic.
    if node.kind() == Kind::ArrowFunction { node.body() } else { node.expression() }
}

/// Takes back reports from `first` on that are about an optional chain with a handler, as in
/// `isReady && promise?.catch(report)`. tsgolint counts a handler there only if the chain is the whole statement
/// (<https://github.com/oxc-project/tsgolint/pull/1467>), and stops at the first report. So the rest of `value` has not
/// been looked at, and the first promise in it without a handler is reported instead.
fn accept_handled_chains(first: usize, value: P<Node>, context: &mut RuleContext<'_>) {
    let parts = parts_of(value);
    let reported = context.diagnostics.split_off(first);
    for mut diagnostic in reported {
        let is_about = |part: P<Node>, context: &RuleContext<'_>| {
            let range = trim_node_range(context.source_file, part);
            diagnostic.range.as_ref().is_some_and(|at| (at.pos, at.end) == (range.pos, range.end))
        };
        let handled = parts.iter().position(|&part| is_about(part, context) && has_handler(part, context));
        let Some(handled) = handled else {
            context.diagnostics.push(diagnostic);
            continue;
        };
        for &part in parts.iter().skip(handled).skip(1) {
            let Some(message) = lost_promise(part, context) else { continue };
            diagnostic.range = Some(trim_node_range(context.source_file, part));
            diagnostic.message.description = message.into();
            context.diagnostics.push(diagnostic);
            break;
        }
    }
}

/// The values that `value` chooses from or goes through, in the order in which the rule looks at them.
fn parts_of(value: P<Node>) -> Vec<P<Node>> {
    let (mut parts, mut open) = (Vec::new(), vec![value]);
    while let Some(value) = open.pop() {
        let value = tsrs_ast::skip_parentheses(value);
        match value.kind() {
            Kind::VoidExpression => open.extend(value.expression()),
            Kind::ConditionalExpression => {
                let choice = value.as_conditional_expression();
                open.extend([choice.when_true, choice.when_false]);
            }
            Kind::BinaryExpression
                if tsrs_ast::is_comma_expression(value)
                    || tsrs_ast::is_logical_or_coalescing_binary_expression(value) =>
            {
                let binary = value.as_binary_expression();
                open.extend([binary.right(), binary.left]);
            }
            _ => parts.push(value),
        }
    }
    parts
}

/// Whether `value` is a chain that ends in `catch(handler)` or `then(done, handler)`, perhaps with `finally` after it.
fn has_handler(value: P<Node>, context: &mut RuleContext<'_>) -> bool {
    let mut value = tsrs_ast::skip_parentheses(value);
    while value.kind() == Kind::CallExpression {
        let callee = value.as_call_expression().expression;
        let index = match utils::get_static_member_access_value(context.checker, callee).as_deref() {
            Some("catch") => 0,
            Some("then") => 1,
            Some("finally") => {
                let Some(before) = callee.expression() else { return false };
                value = tsrs_ast::skip_parentheses(before);
                continue;
            }
            _ => return false,
        };
        let arguments = value.arguments();
        let is_spread = arguments.iter().any(|argument| argument.kind() == Kind::SpreadElement);
        return !is_spread
            && arguments.get(index).is_some_and(|&handler| {
                let handler = context.checker.get_type_at_location(handler);
                !context.checker.get_signatures_of_type(handler, SignatureKind::Call).is_empty()
            });
    }
    false
}

/// What the rule says about `value` if it is a promise that nothing handles, or a list of promises.
fn lost_promise(value: P<Node>, context: &mut RuleContext<'_>) -> Option<&'static str> {
    if value.kind() == Kind::AwaitExpression || tsrs_ast::is_assignment_expression(value, false) {
        return None;
    }
    let value_type = context.checker.get_type_at_location(value);
    for &part in utils::union_type_parts(&value_type) {
        let part = context.checker.get_apparent_type(part);
        if (context.checker.is_array_type(part) || tsrs_checker::is_tuple_type_exported(part))
            && context.checker.get_type_arguments(part).iter().any(|&element| is_promise(element, context))
        {
            return Some("An array of Promises may be unintentional.");
        }
    }
    (is_promise(value_type, context) && !has_handler(value, context))
        .then_some("Promises must be awaited, add await operator.")
}

/// Whether `value` can be a promise.
fn is_promise(value: P<Type>, context: &mut RuleContext<'_>) -> bool {
    let value = context.checker.get_apparent_type(value);
    utils::union_type_parts(&value)
        .iter()
        .any(|&part| utils::is_builtin_symbol_like(context.program, context.checker, part, &["Promise"]))
}

/// An assertion in a comment, `/** @type {T} */ (value)`, that nothing checks. The rule leaves these out on purpose, because
/// JavaScript has no other way to write one. The policy does not: the value is used as a `T` all the same. Decides as the
/// rule does for `value as T`, in the same words.
fn jsdoc_assertion(assertion: P<Node>, checker: &mut Checker) -> Option<Gap> {
    let written = assertion.type_node().filter(|written| written.flags().intersects(NodeFlags::Reparsed))?;
    let value = assertion.expression()?;
    let from = checker.get_type_at_location(value);
    let to = checker.get_type_at_location(written);
    // `any` is reported where it is written.
    if from == to || (to.flags().intersects(TypeFlags::Any) && from.flags().intersects(TypeFlags::Unknown)) {
        return None;
    }
    let found = |message| Some((assertion, FindingKind::UncheckedAssertion, message));
    if let Some((_, part)) = utils::is_unsafe_assignment(from, to, checker, Some(value)) {
        let is_error = utils::is_intrinsic_error_type(part);
        let what = if is_error { "error typed" } else { "`any`" };
        return found(format!("Unsafe assertion from {what} detected").into());
    }
    if utils::is_unsafe_assignment(to, from, checker, Some(written)).is_some() {
        return None;
    }
    let is_literal =
        from.flags().intersects(TypeFlags::Object) && from.object_flags().intersects(ObjectFlags::ObjectLiteral);
    let from = if is_literal { checker.get_widened_type(from) } else { from };
    if checker.is_type_assignable_to(from, to) {
        return None;
    }
    let name = checker.type_to_string_exported(to);
    if to.flags().intersects(TypeFlags::TypeParameter) {
        let Some(constraint) = checker.get_base_constraint_of_type(to) else {
            let message = format!(
                "Unsafe type assertion: '{name}' could be instantiated with an arbitrary type which could be unrelated to \
                 the original type"
            );
            return found(message.into());
        };
        if checker.is_type_assignable_to(from, constraint) {
            let message = format!(
                "Unsafe type assertion: the original type is assignable to the constraint of type '{name}', but '{name}' \
                 could be instantiated with a different subtype of its constraint"
            );
            return found(message.into());
        }
    }
    found(format!("Unsafe type assertion: type '{name}' is more narrow than the original type").into())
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
    is_promise(receiver, context)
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
            return Some((method, FindingKind::MisusedPromise, message.into()));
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
    Some((place, FindingKind::UnsafeAny, message.into()))
}
