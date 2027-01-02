//! Security rules: whether input from outside reaches a shell, and whether a connection accepts any certificate.
//!
//! Both start at an operation and look back from it. The operation counts only if the code shows which library it
//! belongs to, and the input only if the code shows that it comes from outside, such as the arguments of an MCP tool. A
//! type proves neither. Where something is not known the rules are silent: that is a limit of the check and no proof
//! that the code is safe. `docs/rules.md` lists what is not followed.
//!
//! One budget covers everything that is done for one file. It counts steps and not time, so the same source gets the same
//! answer on every machine. Running out of it is not a finding: the check then counts as not done, and there is no
//! verdict.

mod calls;
mod checks;
mod entry;
mod fields;
mod judge;
mod library;
mod loads;
mod names;
mod pattern;
mod places;
mod project;
mod routes;
mod schema;
mod shell;
mod tls;
mod trace;
mod trial;
mod wrappers;

use kest_core::{FindingKind, Role};
use tsrs_ast::{Kind, Node};
use tsrs_core::P;
use tsrs_lint::rule::RuleContext;

use crate::promises::Packages;
pub(crate) use loads::{Load, may_load};
pub(crate) use project::Project;
use trace::Tracer;

/// How many steps the rules can take in one file.
const MAX_STEPS: usize = 2_000_000;

/// How many more they can take to try checks. After that, a check counts as one that is not known.
const MAX_TRIES: usize = 400_000;

/// How deep expressions can be nested. Beyond it, the check counts as not done.
const MAX_DEPTH: usize = 10_000;

/// How many calls a value is followed through.
const MAX_CALLS: u8 = 2;

/// How many wrappers a handler can have around it. They do not count as calls.
const MAX_WRAPPERS: u8 = 3;

/// Most ways in which one value can be made that are told apart.
const MAX_SHAPES: usize = 24;

/// Most parts of one text that are told apart.
const MAX_PARTS: usize = 48;

/// The expression that `node` is written around, such as the object of `object.name`. None for any other kind of node:
/// the function of the same name in the compiler stops the program for those.
fn inside(node: P<Node>) -> Option<P<Node>> {
    let has_one = matches!(
        node.kind(),
        Kind::PropertyAccessExpression
            | Kind::ElementAccessExpression
            | Kind::ParenthesizedExpression
            | Kind::CallExpression
            | Kind::NewExpression
            | Kind::ExpressionWithTypeArguments
            | Kind::NonNullExpression
            | Kind::TypeAssertionExpression
            | Kind::AsExpression
            | Kind::SatisfiesExpression
            | Kind::SpreadAssignment
            | Kind::SpreadElement
            | Kind::AwaitExpression
            | Kind::DeleteExpression
            | Kind::ExpressionStatement
            | Kind::ReturnStatement
            | Kind::ThrowStatement
            | Kind::ExternalModuleReference
            | Kind::ExportAssignment
            | Kind::Decorator
    );
    if has_one { node.expression() } else { None }
}

/// An unsafe operation.
pub(crate) struct Danger {
    pub(crate) kind: FindingKind,
    /// The part of the source to mark.
    pub(crate) place: P<Node>,
    pub(crate) message: String,
    pub(crate) related: Vec<(Role, P<Node>)>,
    /// What tells this cause apart from others at the same place, in a fixed order.
    pub(crate) causes: Vec<Cause>,
}

/// One reason why an operation is unsafe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Cause {
    /// What it is, such as the name of the tool and of its argument.
    pub(crate) what: String,
    /// The place it is written at.
    pub(crate) place: P<Node>,
}

/// What the rules found in one file.
#[derive(Default)]
pub(crate) struct Examined {
    pub(crate) dangers: Vec<Danger>,
    /// The files that it loads by a path. This is no rule of its own: whether something checks them is asked later.
    pub(crate) loads: Vec<Load>,
    /// Whether the budget was enough.
    pub(crate) is_done: bool,
}

/// Looks at `operations` and `loading`, the nodes of one file for which [`Names::may_be_operation`] and [`may_load`] hold.
pub(crate) fn examine(
    operations: &[P<Node>],
    loading: &[P<Node>],
    project: &Project,
    packages: &mut Packages,
    context: &mut RuleContext<'_>,
) -> Examined {
    if operations.is_empty() && loading.is_empty() {
        return Examined { is_done: true, ..Examined::default() };
    }
    let mut tracer = Tracer::new(project, packages, context);
    let mut dangers = Vec::new();
    for &operation in operations {
        let mut found = Vec::new();
        if operation.kind() == Kind::CallExpression {
            found.extend(tracer.shell(operation));
        }
        found.extend(tracer.unverified(operation));
        if !found.is_empty() && !tracer.is_patched(operation) {
            dangers.append(&mut found);
        }
        if tracer.is_spent() {
            break;
        }
    }
    let loads = tracer.loads(loading);
    Examined { is_done: !tracer.is_spent(), dangers, loads }
}
