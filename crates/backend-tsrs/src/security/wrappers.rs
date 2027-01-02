//! Handlers that a function of the project wraps, as in `app.get("/", handled(async (request) => { ... }))`.
//!
//! Nothing goes by names. What the handler gets is read from the code of the wrapper: the calls of the parameter that holds
//! the handler, in the functions that the wrapper makes. What those get depends on where the result of this one call goes,
//! so that routes which share a wrapper are told apart.
//!
//! A wrapper can check the request in many ways. So it is followed only if all that it does with the request is understood,
//! see [`Tracer::hand_overs`]. Any other wrapper says nothing, and neither does its handler.

use tsrs_ast::{Kind, Node};
use tsrs_core::P;

use super::checks::{is_inside, is_rest};
use super::library::Thing;
use super::trace::{
    ANY_KEY, Argument, Read, Scope, Tracer, Value, argument, core, is_access, key, pass, returned, unknown,
};
use super::{MAX_WRAPPERS, inside};
use crate::behavior::{bare, below};

/// How often one wrapper may call its handler, in different branches.
const MAX_HAND_OVERS: usize = 8;

/// Fields of a request that hold the address, and with it what `query` and `params` are made of.
const ADDRESS: [&str; 4] = ["url", "originalUrl", "_parsedUrl", "_parsedOriginalUrl"];

/// The fields of a request that `part` can be checked by, or changed by.
fn sources(part: &'static str) -> Vec<&'static str> {
    let mut all = vec![part];
    if part != "body" {
        all.extend(ADDRESS);
    }
    if part == "params" {
        all.push("path");
    }
    all
}

/// Whether `field` of a request holds what the client sends.
pub(super) fn is_input(field: &str) -> bool {
    matches!(field, "query" | "params" | "body" | "path") || ADDRESS.contains(&field)
}

/// Whether `access` is the function in `request.get("name")`, which asks for a header.
fn is_header_read(access: P<Node>) -> bool {
    access.kind() == Kind::PropertyAccessExpression
        && matches!(key(access), "get" | "header")
        && access.parent().is_some_and(|call| call.kind() == Kind::CallExpression && inside(call) == Some(access))
}

/// What is done with a handler inside of a wrapper.
enum Use {
    /// `run(...)`, `run.call(this, ...)` or `run.apply(this, ...)`.
    Call(P<Node>),
    /// It is handed to another function, as the argument at this position.
    Argument(P<Node>, usize),
    /// The wrapper gives it back as it is.
    Result,
}

/// `node` with everything that is only written around it.
fn outermost(node: P<Node>) -> P<Node> {
    let mut outer = node;
    while let Some(parent) = outer.parent().filter(|&parent| bare(parent) == node) {
        outer = parent;
    }
    outer
}

/// The call that `callee` is called by.
fn called_by(callee: P<Node>) -> Option<P<Node>> {
    callee.parent().filter(|&call| call.kind() == Kind::CallExpression && inside(call) == Some(callee))
}

/// `query` in `request.query.name`.
fn field_of(value: P<Node>) -> Option<&'static str> {
    let mut field = core(value);
    while is_access(field) {
        let object = core(inside(field)?);
        if object.kind() == Kind::Identifier {
            return Some(key(field));
        }
        field = object;
    }
    None
}

/// What `call` calls, if it is a call.
fn inside_call(call: P<Node>) -> Option<P<Node>> {
    inside(call).filter(|_| call.kind() == Kind::CallExpression)
}

/// The call that has `value` among its arguments, on its own or in a list or an object that is written there.
fn call_with(value: P<Node>) -> Option<P<Node>> {
    let mut node = outermost(value);
    while let Some(parent) = node.parent() {
        match parent.kind() {
            Kind::CallExpression => return (inside(parent) != Some(node)).then_some(parent),
            Kind::ArrayLiteralExpression | Kind::ObjectLiteralExpression | Kind::ShorthandPropertyAssignment => {}
            Kind::PropertyAssignment if parent.initializer() == Some(node) => {}
            _ => return None,
        }
        node = outermost(parent);
    }
    None
}

/// What `run(...)`, `run.call(...)` and `run.apply(...)` call, and the method if there is one.
fn callee(call: P<Node>) -> Option<(P<Node>, Option<&'static str>)> {
    let callee = core(inside(call)?);
    if is_access(callee) && matches!(key(callee), "call" | "apply") {
        return Some((core(inside(callee)?), Some(key(callee))));
    }
    Some((callee, None))
}

/// The arguments that `call` gives to the function that it calls. None for a list, as in `run.apply(this, list)`.
fn given(call: P<Node>) -> Option<&'static [P<Node>]> {
    match callee(call)?.1 {
        Some("apply") => None,
        Some(_) => call.arguments().get(1..),
        None => Some(call.arguments()),
    }
}

/// The one list that holds all arguments: `run(...list)` or `run.apply(this, list)`.
fn given_list(call: P<Node>) -> Option<P<Node>> {
    match (given(call), call.arguments()) {
        (Some([only]), _) if only.kind() == Kind::SpreadElement => inside(*only).map(core),
        (None, [_, list]) => Some(core(*list)),
        _ => None,
    }
}

impl Tracer<'_, '_> {
    /// What the handler that `call` hands to `wrapper` as argument `at` gets for its parameter `index`. None if the
    /// wrapper does nothing with it that is followed.
    pub(super) fn wrapped(&mut self, wrapper: P<Node>, call: P<Node>, at: usize, index: usize) -> Option<Value> {
        let &parameter = wrapper.parameters().get(at)?;
        let name = parameter.name().filter(|name| !is_rest(parameter) && name.kind() == Kind::Identifier)?;
        let Argument::Written(handler) = argument(call, at) else { return None };
        if self.scope.wrappers >= MAX_WRAPPERS || !self.is_plain_wrapper(wrapper) || self.hands_back_code(handler) {
            return None;
        }
        let (symbol, _) = self.declaration(name)?;
        let uses = self.uses(symbol, parameter);
        if !uses.is_constant() || uses.reads.len() > MAX_HAND_OVERS {
            return None;
        }
        let goal = self.scope.goal;
        let scope = self.entering_wrapper(wrapper, call);
        let mut all: Option<Value> = None;
        for read in &uses.reads {
            if !self.spend(1) {
                return None;
            }
            let found = match self.use_of(read, wrapper) {
                Some(Use::Call(called)) => Some(self.within(scope, |tracer| {
                    let scope = tracer.aiming_at(goal.map(|_| called));
                    tracer.within(scope, |tracer| tracer.handed_over(called, wrapper, index))
                })),
                Some(Use::Argument(called, at)) => self.within(scope, |tracer| tracer.registered(called, at, index)),
                Some(Use::Result) => match self.thing(call) {
                    Some(Thing::Function(handler, _)) => self.result_gets(call, handler, index),
                    _ => None,
                },
                None => None,
            };
            if let Some(found) = found {
                all = Some(match all {
                    Some(all) => self.either(all, found),
                    None => found,
                });
            }
        }
        all
    }

    /// Whether `wrapper` is a function with a name that stands for nothing else.
    fn is_plain_wrapper(&mut self, wrapper: P<Node>) -> bool {
        match wrapper.kind() {
            Kind::ArrowFunction | Kind::FunctionExpression => true,
            Kind::FunctionDeclaration => {
                let Some(name) = wrapper.name() else { return true };
                self.declaration(name).is_some_and(|(symbol, _)| self.uses(symbol, wrapper).is_constant())
            }
            // Which object a method belongs to would have to be known.
            _ => false,
        }
    }

    /// Whether calling `handler` only makes the code that runs later: a generator, or a function that it gives back.
    fn hands_back_code(&mut self, handler: P<Node>) -> bool {
        let Some(Thing::Function(handler, None)) = self.thing(handler) else { return false };
        handler.body_data().is_some_and(|body| body.asterisk_token.is_some())
            || returned(handler).into_iter().any(|one| holds_code(core(one)))
    }

    fn use_of(&mut self, read: &Read, wrapper: P<Node>) -> Option<Use> {
        let name = outermost(read.name);
        let parent = name.parent()?;
        let is_method = is_access(parent) && matches!(key(parent), "call" | "apply");
        let called = if is_method { called_by(outermost(parent)) } else { called_by(name) };
        if let Some(called) = called {
            // One that the wrapper calls itself is no handler.
            return (self.unit(called) != Some(wrapper)).then_some(Use::Call(called));
        }
        match parent.kind() {
            Kind::CallExpression => {
                let at = parent.arguments().iter().position(|&one| one == name)?;
                Some(Use::Argument(parent, at))
            }
            Kind::ReturnStatement | Kind::ArrowFunction if self.unit(name) == Some(wrapper) => Some(Use::Result),
            _ => None,
        }
    }

    /// What `call` gives to the parameter `index` of the handler that it calls.
    fn handed_over(&mut self, call: P<Node>, wrapper: P<Node>, index: usize) -> Value {
        let Some(made) = self.made_by(wrapper, call) else { return unknown() };
        let want = self.wanted();
        // In a list, the request could be checked under the name of its parameter.
        let is_named = given_list(call).is_none_or(|list| list.kind() == Kind::ArrayLiteralExpression);
        let part = want.first().copied().or_else(|| given(call)?.get(index).and_then(|&given| field_of(given)));
        let calls = self.hand_overs(made, part, is_named).filter(|calls| calls.len() <= MAX_HAND_OVERS);
        let handler = callee(call).map(|(callee, _)| callee.text());
        // Another function that the wrapper got can be a check.
        let others = calls.map(|calls| {
            calls.into_iter().filter(|&one| callee(one).map(|(callee, _)| callee.text()) != handler).collect::<Vec<_>>()
        });
        if others.is_none_or(|others| {
            others.into_iter().any(|one| part.is_none_or(|part| self.hand_over_looks(one, made, part)))
        }) || !self.are_simple(call, made, index)
        {
            return unknown();
        }
        let given = match given_list(call) {
            Some(list) if list.kind() == Kind::ArrayLiteralExpression => {
                let is_plain = list.elements().iter().all(|one| one.kind() != Kind::SpreadElement);
                list.elements().get(index).copied().filter(|_| is_plain)
            }
            // `arguments`, or the `args` of `(...args) => run(...args)`. The other uses were looked at above.
            Some(_) if index == 0 => {
                let mut value = self.entered(made, 0).unwrap_or_else(unknown);
                value.iter_mut().flatten().for_each(|part| pass(part, call));
                return value;
            }
            Some(_) => None,
            None => given(call).and_then(|given| given.get(index)).copied(),
        };
        let Some(given) = given.filter(|one| one.kind() != Kind::SpreadElement) else { return unknown() };
        let mut value = self.value(given);
        value.iter_mut().flatten().for_each(|part| pass(part, call));
        value
    }

    /// The function around `node` that `wrapper` makes.
    fn made_by(&mut self, wrapper: P<Node>, node: P<Node>) -> Option<P<Node>> {
        let mut function = self.unit(node)?;
        while self.spend(1) {
            let outer = self.unit(function)?;
            if outer == wrapper {
                return Some(function);
            }
            function = outer;
        }
        None
    }

    /// Whether the arguments of `call` besides the one at `index` tell the handler nothing about the request, such as the
    /// result of a check.
    fn are_simple(&mut self, call: P<Node>, made: P<Node>, index: usize) -> bool {
        let list = given_list(call).filter(|list| list.kind() == Kind::ArrayLiteralExpression);
        let Some(given) = list.map_or_else(|| given(call), |list| Some(list.elements())) else { return true };
        given.iter().enumerate().all(|(at, &one)| {
            let one = core(if one.kind() == Kind::SpreadElement { inside(one).unwrap_or(one) } else { one });
            at == index
                || tsrs_ast::is_function_like(one)
                || tsrs_ast::is_string_literal_like(one)
                || matches!(one.kind(), Kind::NumericLiteral | Kind::ThisKeyword | Kind::NullKeyword)
                || one.kind() == Kind::ElementAccessExpression && is_plain_element(one)
                || one.kind() == Kind::Identifier
                    && (one.text() == "arguments"
                        || self
                            .declaration(one)
                            .is_some_and(|(_, known)| known.kind() == Kind::Parameter || !is_inside(known, made)))
        })
    }

    /// The calls by which `made`, a function that a wrapper makes, hands its first argument on, which is the request. None if
    /// it does something else with the request that could look at the field `part` of it or change that. If `is_followed`, the
    /// caller finds out what is done with that field by its name.
    fn hand_overs(&mut self, made: P<Node>, part: Option<&'static str>, is_followed: bool) -> Option<Vec<P<Node>>> {
        let mut calls = Vec::new();
        let mut names = Vec::new();
        if made.kind() != Kind::ArrowFunction {
            below(made, &mut |node| {
                if node.kind() == Kind::Identifier && node.text() == "arguments" {
                    names.push(node);
                }
                true
            });
        }
        let Some(&parameter) = made.parameters().first() else {
            return names.into_iter().all(|name| self.is_list_handed_on(name, &mut calls)).then_some(calls);
        };
        let name = parameter.name().filter(|name| name.kind() == Kind::Identifier)?;
        let (symbol, _) = self.declaration(name)?;
        let uses = self.uses(symbol, parameter);
        if !uses.is_constant() || parameter.initializer().is_some() {
            return None;
        }
        if !names.into_iter().all(|name| self.is_list_handed_on(name, &mut calls)) {
            return None;
        }
        if is_rest(parameter) {
            let is_clear =
                uses.is_unchanged() && uses.reads.iter().all(|read| self.is_list_handed_on(read.name, &mut calls));
            return is_clear.then_some(calls);
        }
        let part = part?;
        // `response.req` is the request as well.
        if let Some(name) = made.parameters().get(1).and_then(|response| response.name()) {
            let is_plain = name.kind() == Kind::Identifier
                && self.declaration(name).is_some_and(|(symbol, response)| {
                    self.uses(symbol, response).reads.iter().all(|read| read.keys.first() != Some(&"req"))
                });
            if !is_plain {
                return None;
            }
        }
        let sources = sources(part);
        let is_other =
            |keys: &[&'static str]| keys.first().is_some_and(|first| *first != ANY_KEY && !sources.contains(first));
        let is_left = |keys: &[&'static str]| is_followed && keys.first() == Some(&part);
        if !uses.pushes.is_empty()
            || !uses.fields.iter().all(|(field, _)| is_other(&field.keys) || is_left(&field.keys))
        {
            return None;
        }
        for read in &uses.reads {
            if !self.spend(1) {
                return None;
            }
            if is_other(&read.keys) || is_left(&read.keys) {
                continue;
            }
            if let Some(call) = call_with(read.name).filter(|&call| read.keys.is_empty() && self.is_handler_call(call))
            {
                calls.push(call);
            } else if read.keys.is_empty() {
                // `authorize(request)` or `request.get("name")`: whether that looks at it.
                let is_followed = outermost(read.name)
                    .parent()
                    .is_some_and(|parent| is_header_read(parent) || parent.kind() == Kind::CallExpression);
                if !is_followed || sources.iter().any(|&field| self.is_looked_at(read.whole, &[field])) {
                    return None;
                }
            } else if read.keys.first() == Some(&ANY_KEY) || self.is_looked_at(read.whole, &[]) {
                return None;
            }
        }
        Some(calls)
    }

    /// Whether `name`, a list of all arguments, is handed to the handler as a whole, or asked for anything but the first one.
    fn is_list_handed_on(&mut self, name: P<Node>, calls: &mut Vec<P<Node>>) -> bool {
        let list = outermost(name);
        let Some(parent) = list.parent().filter(|_| self.spend(1)) else { return false };
        let call = match parent.kind() {
            Kind::SpreadElement => parent.parent(),
            Kind::CallExpression => Some(parent),
            Kind::PropertyAccessExpression => return inside(parent) == Some(list) && key(parent) == "length",
            Kind::ElementAccessExpression if inside(parent) == Some(list) => {
                if is_plain_element(parent) {
                    return true;
                }
                let element = outermost(parent);
                let is_first = key(parent) == "0";
                element.parent().filter(|&call| is_first && inside_call(call) != Some(element))
            }
            _ => None,
        };
        let Some(call) = call.filter(|&call| call.kind() == Kind::CallExpression && self.is_handler_call(call)) else {
            return false;
        };
        calls.push(call);
        true
    }

    /// Whether `call` calls something that the wrapper got.
    fn is_handler_call(&mut self, call: P<Node>) -> bool {
        call.kind() == Kind::CallExpression
            && callee(call).is_some_and(|(callee, _)| {
                self.handed_in(callee).is_some_and(|(given, _)| given.kind() != Kind::StringLiteral)
            })
    }

    /// Whether a middleware that the wrapper in `by` makes may look at the field `part` of the request, or change it.
    pub(super) fn wrapped_looks(&mut self, made: P<Node>, by: P<Node>, part: &'static str) -> bool {
        let Some(scope) = self.scope_of_wrapped(made, by).filter(|_| self.scope.wrappers < MAX_WRAPPERS) else {
            return true;
        };
        self.within(scope, |tracer| {
            let calls = tracer.hand_overs(made, Some(part), false).filter(|calls| calls.len() <= MAX_HAND_OVERS);
            calls.is_none_or(|calls| calls.into_iter().any(|call| tracer.hand_over_looks(call, made, part)))
        })
    }

    /// Whether the function that `call` hands the request to, which the wrapper of `made` got, may look at the field `part`.
    fn hand_over_looks(&mut self, call: P<Node>, made: P<Node>, part: &'static str) -> bool {
        let Some((callee, _)) = callee(call) else { return true };
        let at = match given(call).filter(|_| given_list(call).is_none()) {
            Some(given) => given.iter().position(|&one| self.is_first_argument(one, made)),
            None => Some(0),
        };
        let Some(at) = at else { return true };
        let Some(Thing::Function(handler, by)) = self.thing(callee) else { return true };
        let (value, outer) = self.handed_from(callee);
        self.within(outer, |tracer| match by {
            Some(by) if at == 0 => tracer.wrapped_looks(handler, by, part),
            Some(_) => true,
            None => {
                tracer.hands_back_code(value)
                    || tracer.request_is_looked_at(handler, at, part)
                    || !gives_nothing_back(tracer, handler)
            }
        })
    }

    /// Whether the second parameter of `function`, a handler, is the response, and not something that a wrapper puts there.
    pub(super) fn gets_response(&mut self, function: P<Node>) -> bool {
        self.registrations(function).into_iter().all(|(call, at)| self.hands_response_on(call, at, MAX_WRAPPERS))
    }

    fn hands_response_on(&mut self, call: P<Node>, at: usize, levels: u8) -> bool {
        let Some(Thing::Function(wrapper, _)) = inside(call).and_then(|callee| self.thing(callee)) else { return true };
        let Some(&parameter) = wrapper.parameters().get(at) else { return false };
        let Some((symbol, _)) = parameter.name().and_then(|name| self.declaration(name)) else { return false };
        let uses = self.uses(symbol, parameter);
        uses.reads.iter().all(|read| match self.use_of(read, wrapper) {
            Some(Use::Call(called)) => {
                let given = match given_list(called) {
                    Some(list) if list.kind() == Kind::ArrayLiteralExpression => list.elements(),
                    Some(_) => return true,
                    None => given(called).unwrap_or_default(),
                };
                let response = self.made_by(wrapper, called).and_then(|made| made.parameters().get(1).copied());
                let name = given.get(1).map(|&one| core(one)).filter(|one| one.kind() == Kind::Identifier);
                let known = name.and_then(|name| self.declaration(name)).map(|(_, declaration)| declaration);
                response.is_some() && response == known
            }
            Some(Use::Argument(outer, at)) => levels > 0 && self.hands_response_on(outer, at, levels.saturating_sub(1)),
            Some(Use::Result) => true,
            None => false,
        })
    }

    /// Whether `one` is the request that `made` gets.
    fn is_first_argument(&mut self, one: P<Node>, made: P<Node>) -> bool {
        let one = core(one);
        match one.kind() {
            Kind::Identifier => {
                let declaration = self.declaration(one).map(|(_, declaration)| declaration);
                declaration.is_some() && declaration == made.parameters().first().copied()
            }
            Kind::ElementAccessExpression => key(one) == "0",
            _ => false,
        }
    }

    /// Whether a handler looks at the field `part` of a request, or at the address that holds it as well.
    pub(super) fn request_is_looked_at(&mut self, handler: P<Node>, at: usize, part: &'static str) -> bool {
        sources(part).into_iter().any(|field| self.checks_parameter(handler, at, &[field]))
    }

    /// What the library that gets the result of `call` passes to the parameter `index` of `function`, which is that result.
    pub(super) fn result_gets(&mut self, call: P<Node>, function: P<Node>, index: usize) -> Option<Value> {
        // Express calls one with four for errors, and what comes first is the error then.
        if function.parameters().len() > 3 {
            return None;
        }
        if let Some((outer, at)) = super::entry::handed_to(call) {
            return self.registered(outer, at, index);
        }
        // `const handled = (run) => other(run)`: where the result of the outer wrapper goes.
        let holder = self.unit(call)?;
        if let Some((outer, scope)) = self.frame_of(holder)
            && returned(holder).into_iter().any(|one| core(one) == call)
        {
            return self.within(scope, |tracer| tracer.nested(|tracer| tracer.result_gets(outer, function, index)))?;
        }
        let mut all: Option<Value> = None;
        for (outer, at) in self.registered_by_name(call, &Thing::Function(function, Some(call))) {
            if let Some(found) = self.registered(outer, at, index) {
                all.get_or_insert_default().extend(found);
            }
        }
        all
    }

    /// The argument that `callee` stands for, several wrappers further out if need be, and the scope in which it is written.
    fn handed_from(&mut self, callee: P<Node>) -> (P<Node>, Scope) {
        let (mut value, mut scope) = (callee, self.scope);
        while let Some((given, outer)) = self.within(scope, |tracer| tracer.handed_in(value)).filter(|_| self.spend(1))
        {
            (value, scope) = (given, outer);
        }
        (value, scope)
    }

    /// The argument that the parameter `name` stands for in the call that is looked at, and the scope of that call.
    fn handed_in(&mut self, name: P<Node>) -> Option<(P<Node>, Scope)> {
        if name.kind() != Kind::Identifier {
            return None;
        }
        let (_, parameter) = self.declaration(name)?;
        let function = parameter.parent().filter(|_| parameter.kind() == Kind::Parameter)?;
        let at = function.parameters().iter().position(|&one| one == parameter)?;
        let (call, outer) = self.frame_of(function)?;
        match argument(call, at) {
            Argument::Written(value) => Some((core(value), outer)),
            _ => None,
        }
    }

    /// The scope in which `function` runs, which the wrapper in `call` makes.
    pub(super) fn scope_of_wrapped(&mut self, function: P<Node>, call: P<Node>) -> Option<Scope> {
        let callee = core(inside(call)?);
        let Some(Thing::Function(wrapper, by)) = self.thing(callee) else { return None };
        if self.scope.wrappers >= MAX_WRAPPERS || !self.is_plain_wrapper(wrapper) {
            return None;
        }
        // `wrap(options)(handler)`: the options are those of this call.
        let scope = match by {
            Some(by) => self.nested(|tracer| tracer.scope_of_wrapped(wrapper, by))??,
            None => self.scope,
        };
        let scope = self.within(scope, |tracer| tracer.entering_wrapper(wrapper, call));
        if self.unit(function) == Some(wrapper) {
            return Some(scope);
        }
        match returned(wrapper)[..] {
            [inner] if core(inner).kind() == Kind::CallExpression => {
                self.within(scope, |tracer| tracer.scope_of_wrapped(function, core(inner)))
            }
            _ => None,
        }
    }
}

/// Whether `value`, which a handler gives back, can be or hold a function that runs later.
fn holds_code(value: P<Node>) -> bool {
    if matches!(value.kind(), Kind::CallExpression | Kind::NewExpression) {
        return false;
    }
    let mut found =
        value.kind() == Kind::Identifier && value.text() != "undefined" || tsrs_ast::is_function_like(value);
    below(value, &mut |node| {
        found |= tsrs_ast::is_function_like(node);
        !found
    });
    found
}

/// Whether the result of `function` holds nothing that it got: there is none, or it is that of `next()`.
fn gives_nothing_back(tracer: &mut Tracer<'_, '_>, function: P<Node>) -> bool {
    returned(function).into_iter().all(|one| {
        let one = core(one);
        one.kind() == Kind::CallExpression
            && one.arguments().is_empty()
            && inside(one).map(core).is_some_and(|callee| {
                callee.kind() == Kind::Identifier
                    && tracer.declaration(callee).is_some_and(|(_, next)| next.kind() == Kind::Parameter)
            })
    })
}

/// Whether `access` is `args[1]` or `args[args.length - 1]`, which is not the request.
fn is_plain_element(access: P<Node>) -> bool {
    let Some(list) = inside(access).map(core).filter(|list| list.kind() == Kind::Identifier) else { return false };
    if key(access).parse::<usize>().is_ok_and(|at| at > 0) {
        return true;
    }
    if access.kind() != Kind::ElementAccessExpression {
        return false;
    }
    let at = bare(access.as_element_access_expression().argument_expression);
    if at.kind() != Kind::BinaryExpression {
        return false;
    }
    let difference = at.as_binary_expression();
    let (all, one) = (core(difference.left), core(difference.right()));
    difference.operator_token.kind() == Kind::MinusToken
        && is_access(all)
        && key(all) == "length"
        && inside(all).map(core).is_some_and(|name| name.kind() == Kind::Identifier && name.text() == list.text())
        && one.kind() == Kind::NumericLiteral
        && one.text() == "1"
}
