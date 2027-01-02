//! What may run before a handler that is wrapped.
//!
//! A finding in a wrapped handler is wrong if anything checked the request before, so all that is registered for its path
//! counts here, in whatever order, unless it certainly comes later or certainly does not look at the request.

use std::rc::Rc;

use tsrs_ast::{Kind, Node};
use tsrs_core::P;

use super::checks::is_inside;
use super::entry::{Before, ROUTES, is_express, written};
use super::inside;
use super::library::Thing;
use super::trace::{Argument, Tracer, argument, core, is_access, key};

/// How many routers are followed into each other.
const MAX_ROUTERS: u8 = 3;

/// A call that adds handlers to an app or to a router.
#[derive(Debug)]
pub(super) struct Registration {
    call: P<Node>,
    /// Where the app or the router was made. Several, if a function gets them from different callers.
    apps: Vec<P<Node>>,
    /// Whether it can be another one of the same file as well.
    is_open: bool,
    method: &'static str,
    /// None if it can be any.
    path: Option<&'static str>,
    handlers: &'static [P<Node>],
}

/// Whether a path of Express stands for more than itself.
fn is_pattern(path: &str) -> bool {
    path.contains([':', '*', '(', '?', '+', '{', '['])
}

fn is_same_file(one: P<Node>, other: P<Node>) -> bool {
    tsrs_ast::get_source_file_of_node(one) == tsrs_ast::get_source_file_of_node(other)
}

impl Registration {
    /// Whether this runs for `path`, as far as is known. Express does not tell capitals apart, and ignores a `/` at the end.
    fn covers(&self, path: Option<&str>) -> bool {
        let (Some(own), Some(path)) = (self.path.filter(|own| !is_pattern(own)), path) else { return true };
        let (own, path) = (own.trim_end_matches('/'), path.trim_end_matches('/'));
        let is_start = path.get(..own.len()).is_some_and(|start| start.eq_ignore_ascii_case(own));
        is_start && (self.method == "use" || own.len() == path.len())
    }

    fn is_for(&self, method: &str) -> bool {
        self.method == "use" || self.method == "all" || self.method == method
    }
}

impl Tracer<'_, '_> {
    /// Whether anything may check the field `part` of the request before the handler that `call` registers on `app`.
    pub(super) fn may_be_checked(
        &mut self,
        call: P<Node>,
        app: P<Node>,
        path: Option<&str>,
        part: &'static str,
    ) -> bool {
        let method = inside(call).map(core).filter(|&callee| is_access(callee)).map_or("", key);
        self.is_checked_before(call, app, method, path, part, 0)
    }

    fn is_checked_before(
        &mut self,
        call: P<Node>,
        app: P<Node>,
        method: &'static str,
        path: Option<&str>,
        part: &'static str,
        depth: u8,
    ) -> bool {
        if depth > MAX_ROUTERS {
            return true;
        }
        let routes = self.registrations_of_express();
        for other in routes.iter().filter(|other| other.call != call && other.is_for(method)) {
            let is_ours = other.apps.contains(&app) || other.is_open && is_same_file(other.call, app);
            if is_ours
                && other.covers(path)
                && self.may_run_before(other.call, call)
                && (!self.spend(1) || other.handlers.iter().any(|&one| self.may_check(one, method, part, depth)))
            {
                return true;
            }
            // Our router, mounted on another one or on the app: what that runs first comes first.
            if other.method != "use" || !other.handlers.iter().any(|&one| self.is_made_by(one, app)) {
                continue;
            }
            if other.is_open || other.apps.contains(&app) {
                return true;
            }
            let whole = other.path.zip(path).map(|(first, rest)| format!("{}{rest}", first.trim_end_matches('/')));
            let whole = if other.handlers.len() == other.call.arguments().len() { path } else { whole.as_deref() };
            let depth = depth.saturating_add(1);
            if other.apps.iter().any(|&outer| self.is_checked_before(other.call, outer, method, whole, part, depth)) {
                return true;
            }
        }
        false
    }

    /// Whether `handler`, a function or a router, may look at the field `part` of a request.
    fn may_check(&mut self, handler: P<Node>, method: &'static str, part: &'static str, depth: u8) -> bool {
        let maker = match self.within(self.anywhere(), |tracer| tracer.thing(handler)) {
            Some(Thing::Made { export, by, members }) => (is_express(&export) && members.is_empty()).then_some(by),
            _ => None,
        };
        let Some(maker) = maker else {
            let mut before = Before::default();
            self.passes_through(handler, part, &mut before);
            return before.is_unclear;
        };
        if depth >= MAX_ROUTERS {
            return true;
        }
        // Its routes are for other paths, unless they are for any.
        let routes = self.registrations_of_express();
        routes
            .iter()
            .filter(|one| one.apps.contains(&maker) && one.is_for(method))
            .filter(|one| one.method == "use" || one.path.is_none_or(is_pattern))
            .any(|one| {
                one.handlers.iter().any(|&handler| self.may_check(handler, method, part, depth.saturating_add(1)))
            })
    }

    /// Whether `one` is run before `other` as far as is known. In another file, or in a function of its own, it may be.
    fn may_run_before(&mut self, one: P<Node>, other: P<Node>) -> bool {
        let is_apart = |tracer: &mut Self, node: P<Node>, from: P<Node>| {
            tracer.unit(node).is_none_or(|unit| unit.kind() != Kind::SourceFile && !is_inside(from, unit))
        };
        one.pos().source_offset() < other.pos().source_offset()
            || !is_same_file(one, other)
            || is_apart(self, one, other)
            || is_apart(self, other, one)
    }

    /// All calls in the project that add handlers of Express.
    fn registrations_of_express(&mut self) -> Rc<Vec<Registration>> {
        if let Some(known) = &self.routes {
            return Rc::clone(known);
        }
        let mut found = Vec::new();
        let project = self.project;
        for method in ROUTES.into_iter().chain(["use"]) {
            for call in project.index().calls(method) {
                if !self.spend(1) {
                    break;
                }
                found.extend(self.registration(call, method));
            }
        }
        let found = Rc::new(found);
        self.routes = Some(Rc::clone(&found));
        found
    }

    fn registration(&mut self, call: P<Node>, method: &'static str) -> Option<Registration> {
        let arguments = call.arguments();
        if let Some(route) = self.chained(call) {
            let apps = vec![route.by];
            return Some(Registration { call, apps, is_open: false, method, path: route.path, handlers: arguments });
        }
        let callee = core(inside(call)?);
        if !is_access(callee) {
            return None;
        }
        let (apps, is_open) = if let Some(Thing::Made { export, by, members }) =
            self.within(self.carefully(), |tracer| tracer.thing(callee))
        {
            if !is_express(&export) || members != [method] {
                return None;
            }
            (vec![by], false)
        } else {
            self.apps_of_callers(core(inside(callee)?))?
        };
        let &first = arguments.first()?;
        let is_path = method != "use"
            || tsrs_ast::is_string_literal_like(first)
            || matches!(first.kind(), Kind::ArrayLiteralExpression | Kind::RegularExpressionLiteral)
                && arguments.len() > 1;
        let handlers = arguments.get(usize::from(is_path)..)?;
        // `app.get("name")`, or a method with the same name of something else.
        let is_known = |tracer: &mut Self, &one: &P<Node>| {
            matches!(tracer.within(tracer.anywhere(), |tracer| tracer.thing(one)), Some(Thing::Function(..)))
        };
        if handlers.is_empty() || is_open && !handlers.iter().any(|one| is_known(self, one)) {
            return None;
        }
        // Without a path, it is for all of them.
        let path = if is_path { written(Some(&first)) } else { Some("") };
        Some(Registration { call, apps, is_open, method, path, handlers })
    }

    /// For the parameter `name`, the apps and routers that callers pass, and whether one passes something that is not known.
    /// None if it is no parameter, or if nobody is seen to call the function, so that nothing is added.
    fn apps_of_callers(&mut self, name: P<Node>) -> Option<(Vec<P<Node>>, bool)> {
        let (_, parameter) = self.declaration(Some(name).filter(|name| name.kind() == Kind::Identifier)?)?;
        let function = parameter.parent().filter(|_| parameter.kind() == Kind::Parameter)?;
        let at = function.parameters().iter().position(|&one| one == parameter)?;
        let (mut apps, mut is_open) = (Vec::new(), false);
        for &call in self.callers(function).iter() {
            let given = match argument(call, at) {
                Argument::Written(value) => self.within(self.carefully(), |tracer| tracer.thing(value)),
                _ => None,
            };
            match given {
                Some(Thing::Made { export, by, members }) if is_express(&export) && members.is_empty() => apps.push(by),
                Some(Thing::Made { .. } | Thing::Export(_)) => {}
                _ => is_open = true,
            }
        }
        (is_open || !apps.is_empty()).then_some((apps, is_open))
    }
}
