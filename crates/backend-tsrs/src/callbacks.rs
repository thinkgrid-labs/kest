//! Recognizes an `async` callback that deals with every failure itself.
//!
//! The rule for misused promises reports every callback that returns a promise where nobody waits for one, because its
//! failure would be lost. A function that is one `try` with a `catch` has none to lose:
//!
//! ```ts
//! router.get("/", async (request, response, next) => {
//!   try { response.json(await load()); } catch (error) { next(error); }
//! });
//! ```
//!
//! The promise it returns fails only if `catch` or `finally` throws. That is what `load().catch(next)` promises too,
//! which the rule for unhandled promises accepts. Everything else in the function has to be inside the `try`, and the
//! code is judged as it is written.

use tsrs_ast::{Kind, Node, NodeFlags};
use tsrs_checker::{Checker, Type, TypeFlags};
use tsrs_core::P;
use tsrs_lint::utils;

/// Whether no failure in `function` can leave it, other than one that its `catch` or `finally` causes.
pub(crate) fn handles_its_failures(function: P<Node>, checker: &mut Checker) -> bool {
    let function = tsrs_ast::skip_parentheses(function);
    if !matches!(function.kind(), Kind::ArrowFunction | Kind::FunctionExpression | Kind::MethodDeclaration)
        || !tsrs_ast::is_async_function(function)
        || !function.parameters().iter().copied().all(is_plain_parameter)
    {
        return false;
    }
    let Some(body) = function.body().filter(|body| body.kind() == Kind::Block) else { return false };
    let &[only] = body.statements() else { return false };
    if only.kind() != Kind::TryStatement {
        return false;
    }
    let attempt = only.as_try_statement();
    let Some(catch) = attempt.catch_clause else { return false };
    let catch = catch.as_catch_clause();
    // `catch {}` drops the failure instead of handling it.
    !catch.block.statements().is_empty()
        && catch
            .variable_declaration()
            .and_then(|error| error.name())
            .is_none_or(|name| name.kind() == Kind::Identifier)
        && returns_no_promise(attempt.try_block, checker)
        && [Some(catch.block), attempt.finally_block]
            .into_iter()
            .flatten()
            .all(|block| !has_way_to_fail(block) && returns_no_promise(block, checker))
}

/// A default value or a pattern runs before the `try`, and can fail.
fn is_plain_parameter(parameter: P<Node>) -> bool {
    parameter.initializer().is_none() && parameter.name().is_some_and(|name| name.kind() == Kind::Identifier)
}

/// Whether `block` itself throws or waits for something. What it calls is not looked at.
fn has_way_to_fail(block: P<Node>) -> bool {
    any(block, &mut |node| match node.kind() {
        Kind::ThrowStatement | Kind::AwaitExpression => true,
        Kind::ForOfStatement => node.as_for_in_or_of_statement().await_modifier().is_some(),
        // Disposal runs at the end of the block. This includes `await using`.
        Kind::VariableDeclarationList => node.flags().intersects(NodeFlags::Using),
        _ => false,
    })
}

/// Whether nothing that `block` returns could be a promise. The function would take over its failure, which `catch` does
/// not see without an `await`.
fn returns_no_promise(block: P<Node>, checker: &mut Checker) -> bool {
    !any(block, &mut |node| {
        let returned =
            Some(node).filter(|node| node.kind() == Kind::ReturnStatement).and_then(|node| node.expression());
        returned.is_some_and(|value| {
            let value_type = checker.get_type_at_location(value);
            could_be_promise(value, value_type, checker)
        })
    })
}

fn could_be_promise(value: P<Node>, value_type: P<Type>, checker: &mut Checker) -> bool {
    const UNCLEAR: TypeFlags = TypeFlags::AnyOrUnknown.union(TypeFlags::Instantiable).union(TypeFlags::NonPrimitive);
    utils::union_type_parts(&value_type).iter().any(|part| part.flags().intersects(UNCLEAR))
        || utils::is_thenable_type(checker, value, value_type)
}

/// Whether `test` holds for a node in `block`, leaving out functions inside it: they run on their own.
fn any(block: P<Node>, test: &mut dyn FnMut(P<Node>) -> bool) -> bool {
    test(block) || block.for_each_child(&mut |child| !tsrs_ast::is_function_like(child) && any(child, test))
}
