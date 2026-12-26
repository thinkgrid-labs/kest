//! How a promise can end: whether the code that makes it leaves it a way to be rejected, and whether waiting for it lets
//! anything else happen first.
//!
//! What a name means is always looked up. A function that is called `setTimeout` or an object that is called `console`
//! counts as the one of the platform only if it is declared there.

use std::collections::{HashMap, HashSet};

use tsrs_ast::{Kind, Node, OuterExpressionKinds, Symbol};
use tsrs_checker::{Type, TypeFlags};
use tsrs_core::P;
use tsrs_lint::rule::RuleContext;
use tsrs_lint::utils;

use crate::promises::{package_directory, symbol_of};

/// How many functions of the project are looked into, one through another.
const STEPS: u8 = 4;

/// What can happen to a promise that an expression gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Fate {
    /// It starts here, and nothing in the code that makes it can reject it.
    CannotFail,
    /// It starts here, and the code that makes it does not show a way to reject it.
    Unclear,
    /// It may have started elsewhere, where it can have a handler already.
    Elsewhere,
    /// It starts here on at least one way, and can be rejected there.
    CanFail,
}

/// Answers questions about promises in one file. Remembers what it found out about functions.
pub(super) struct Outcomes<'a, 'c> {
    pub(super) context: &'a mut RuleContext<'c>,
    /// Nodes that may still be looked at.
    left: usize,
    fates: HashMap<(P<Node>, u8), Fate>,
    calm: HashMap<(P<Node>, u8), bool>,
    waiting: HashMap<(P<Node>, u8), bool>,
    /// Whether a function ignores its parameter at a position.
    ignored: HashMap<(P<Node>, usize), bool>,
    /// Whether a function always fails when it is a handler.
    pub(super) failing: HashMap<P<Node>, bool>,
    /// Whether a method only works on its object.
    pub(super) unbound: HashMap<P<Node>, bool>,
    /// The members that each class assigns itself. None if it could assign any of them.
    pub(super) assigned: HashMap<P<Node>, Option<HashSet<&'static str>>>,
}

/// `value` without parentheses and type assertions.
pub(super) fn bare(value: P<Node>) -> P<Node> {
    tsrs_ast::skip_outer_expressions(value, OuterExpressionKinds::Parentheses | OuterExpressionKinds::Assertions)
}

/// Visits everything below `node`, except where `visitor` returns false.
pub(super) fn below(node: P<Node>, visitor: &mut dyn FnMut(P<Node>) -> bool) {
    node.for_each_child(&mut |child| {
        if visitor(child) {
            below(child, visitor);
        }
        false
    });
}

/// The object and the name in `object.name`.
pub(super) fn member(value: P<Node>) -> Option<(P<Node>, &'static str)> {
    if value.kind() != Kind::PropertyAccessExpression {
        return None;
    }
    Some((bare(value.expression()?), value.name()?.text()))
}

/// The function that `value` writes out.
fn written_function(value: P<Node>) -> Option<P<Node>> {
    let value = bare(value);
    matches!(value.kind(), Kind::ArrowFunction | Kind::FunctionExpression).then_some(value)
}

/// `undefined` or `null` where a handler could be.
fn is_absent(handler: Option<&P<Node>>) -> bool {
    handler.is_none_or(|&handler| {
        let handler = bare(handler);
        handler.kind() == Kind::NullKeyword || (handler.kind() == Kind::Identifier && handler.text() == "undefined")
    })
}

/// What `function` returns.
fn returned(function: P<Node>) -> Vec<P<Node>> {
    let Some(body) = function.body() else { return Vec::new() };
    if body.kind() != Kind::Block {
        return vec![body];
    }
    let mut found = Vec::new();
    below(body, &mut |node| {
        if node.kind() == Kind::ReturnStatement {
            found.extend(node.expression());
        }
        !tsrs_ast::is_function_like(node) && !tsrs_ast::is_class_like(node)
    });
    found
}

impl<'a, 'c> Outcomes<'a, 'c> {
    pub(super) fn new(context: &'a mut RuleContext<'c>) -> Self {
        Self {
            context,
            left: 0,
            fates: HashMap::new(),
            calm: HashMap::new(),
            waiting: HashMap::new(),
            ignored: HashMap::new(),
            failing: HashMap::new(),
            unbound: HashMap::new(),
            assigned: HashMap::new(),
        }
    }

    /// Allows `steps` nodes to be looked at from now on.
    pub(super) fn allow(&mut self, steps: usize) {
        self.left = steps;
    }

    /// Counts `steps` nodes. False once there are none left.
    pub(super) fn spend(&mut self, steps: usize) -> bool {
        self.left = self.left.saturating_sub(steps);
        self.left > 0
    }

    pub(super) fn is_spent(&self) -> bool {
        self.left == 0
    }

    /// Whether a value of this type is always a promise of the language. The promises of some libraries are types of
    /// their own, because they only start to work when somebody waits for them.
    pub(super) fn is_promise(&mut self, value_type: P<Type>) -> bool {
        let value_type = self.context.checker.get_apparent_type(value_type);
        let parts = utils::union_type_parts(&value_type);
        !parts.is_empty()
            && parts.iter().all(|part| {
                part.symbol().is_some_and(|symbol| symbol.name() == "Promise" && self.is_from_platform(symbol))
            })
    }

    /// The same for a list of promises.
    pub(super) fn is_promise_list(&mut self, value_type: P<Type>) -> bool {
        if !self.context.checker.is_array_type(value_type) {
            return false;
        }
        let element = self.context.checker.get_type_arguments_exported(value_type).first().copied();
        element.is_some_and(|element| self.is_promise(element))
    }

    pub(super) fn is_promise_value(&mut self, value: P<Node>) -> bool {
        let value_type = self.context.checker.get_type_at_location(value);
        self.is_promise(value_type)
    }

    /// Whether `symbol` belongs to the language, the browser or Node.js.
    fn is_from_platform(&self, symbol: P<Symbol>) -> bool {
        let declarations = symbol.declarations();
        !declarations.is_empty()
            && declarations.iter().all(|&declaration| {
                tsrs_ast::get_source_file_of_node(declaration).is_some_and(|file| {
                    self.context.program.is_source_file_default_library(file.path())
                        || package_directory(file.file_name()).is_some_and(|(_, name)| name == "@types/node")
                })
            })
    }

    /// Whether `value` is the global called `name`.
    pub(super) fn is_global(&mut self, value: P<Node>, name: &str) -> bool {
        value.kind() == Kind::Identifier
            && value.text() == name
            && symbol_of(value, self.context).is_some_and(|symbol| self.is_from_platform(symbol))
    }

    /// Whether `value` cannot be waited for: its type is known, and it is no promise.
    fn is_plain(&mut self, value: P<Node>) -> bool {
        let value_type = self.context.checker.get_type_at_location(value);
        let open = TypeFlags::AnyOrUnknown | TypeFlags::Instantiable;
        !utils::union_type_parts(&value_type).iter().any(|part| part.flags().intersects(open))
            && !utils::is_thenable_type(self.context.checker, value, value_type)
    }

    /// Whether calling `callee` keeps nothing of its arguments and does nothing with them but read them.
    pub(super) fn only_reads(&mut self, callee: P<Node>) -> bool {
        if let Some((object, name)) = member(callee) {
            return self.is_global(object, "console")
                || (name == "stringify" && self.is_global(object, "JSON"))
                || (name == "is" && self.is_global(object, "Object"));
        }
        ["String", "Boolean"].iter().any(|name| self.is_global(callee, name))
    }

    /// Whether `callee` is `Promise.resolve`, which gives back the promise it is given.
    pub(super) fn is_promise_resolve(&mut self, callee: P<Node>) -> bool {
        member(callee).is_some_and(|(object, name)| name == "resolve" && self.is_global(object, "Promise"))
    }

    /// Whether `callee` starts a timer that calls back later.
    fn is_timer(&mut self, callee: P<Node>) -> bool {
        const TIMERS: [&str; 5] =
            ["setTimeout", "setImmediate", "setInterval", "queueMicrotask", "requestAnimationFrame"];
        let is_timer = |name: &str| TIMERS.contains(&name);
        if let Some((object, name)) = member(callee) {
            return is_timer(name)
                && ["globalThis", "window", "global"].iter().any(|global| {
                    object.kind() == Kind::Identifier
                        && object.text() == *global
                        && symbol_of(callee, self.context).is_some_and(|symbol| self.is_from_platform(symbol))
                });
        }
        callee.kind() == Kind::Identifier
            && symbol_of(callee, self.context)
                .is_some_and(|symbol| is_timer(symbol.name()) && self.is_from_platform(symbol))
    }

    /// Whether `call` is a function of the platform that does not throw when it is called as its type asks.
    fn is_harmless_call(&mut self, callee: P<Node>) -> bool {
        if self.only_reads(callee) || self.is_timer(callee) {
            return true;
        }
        if let Some((object, name)) = member(callee) {
            if (name == "isArray" && self.is_global(object, "Array"))
                || (name == "now" && ["Date", "performance"].iter().any(|global| self.is_global(object, global)))
                // What becomes of the promise they give is another question.
                || self.is_global(object, "Promise")
            {
                return true;
            }
            let object_type = self.context.checker.get_type_at_location(object);
            let holder = object_type.symbol().filter(|symbol| ["Map", "Set", "Array"].contains(&symbol.name()));
            return matches!(name, "get" | "set" | "has" | "add" | "delete" | "clear" | "push")
                && holder.is_some_and(|symbol| self.is_from_platform(symbol));
        }
        ["Number", "clearTimeout", "clearInterval", "clearImmediate"].iter().any(|name| self.is_global(callee, name))
    }

    /// The function of the project that calling `callee` runs, if it is written out.
    fn implementation(&mut self, callee: P<Node>) -> Option<P<Node>> {
        if let Some(function) = written_function(callee) {
            return Some(function);
        }
        let symbol = symbol_of(callee, self.context)?;
        let mut functions = symbol.declarations().iter().filter_map(|&declaration| match declaration.kind() {
            Kind::FunctionDeclaration | Kind::MethodDeclaration => declaration.body().map(|_| declaration),
            Kind::VariableDeclaration if !tsrs_ast::is_var_const(declaration) => None,
            Kind::VariableDeclaration | Kind::PropertyDeclaration | Kind::PropertyAssignment => {
                declaration.initializer().and_then(written_function)
            }
            _ => None,
        });
        functions.next().filter(|_| functions.next().is_none())
    }

    /// The same, if no other function can take its place, as one can for a method or a property.
    pub(super) fn fixed_function(&mut self, callee: P<Node>) -> Option<P<Node>> {
        let function = self.implementation(callee)?;
        let is_fixed = function.kind() == Kind::FunctionDeclaration
            || function == bare(callee)
            || function.parent().is_some_and(|parent| parent.kind() == Kind::VariableDeclaration);
        is_fixed.then_some(function)
    }

    /// Whether calling `callee` does nothing with the argument at `index`: the function is written out, and does not
    /// mention the parameter, except to discard it.
    pub(super) fn ignores(&mut self, callee: P<Node>, index: usize) -> bool {
        let Some(function) = self.fixed_function(callee) else { return false };
        if let Some(&known) = self.ignored.get(&(function, index)) {
            return known;
        }
        let ignores = self.never_mentions(function, index);
        self.ignored.insert((function, index), ignores);
        ignores
    }

    fn never_mentions(&mut self, function: P<Node>, index: usize) -> bool {
        let Some(before) = function.parameters().get(..=index) else { return false };
        // `this` as the first parameter takes no argument.
        let is_this = before
            .first()
            .and_then(|first| first.name())
            .is_some_and(|name| name.kind() == Kind::Identifier && name.text() == "this");
        if is_this || before.iter().any(|&one| utils::is_rest_parameter_declaration(one)) {
            return false;
        }
        let Some(name) = before.last().and_then(|parameter| parameter.name()) else { return false };
        if name.kind() != Kind::Identifier {
            return false;
        }
        let (mut nodes, mut is_mentioned) = (0_usize, false);
        below(function, &mut |node| {
            nodes = nodes.saturating_add(1);
            is_mentioned |= node.kind() == Kind::Identifier
                && node != name
                && (node.text() == name.text() || node.text() == "arguments")
                && node.parent().is_none_or(|parent| parent.kind() != Kind::VoidExpression);
            !is_mentioned
        });
        self.spend(nodes) && !is_mentioned
    }

    /// Whether a call such as `process.exit()` never comes back.
    pub(super) fn never_returns(&mut self, call: P<Node>) -> bool {
        self.context.checker.get_type_at_location(call).flags().intersects(TypeFlags::Never)
    }

    /// What can happen to the promise that `value` gives.
    pub(super) fn fate(&mut self, value: P<Node>) -> Fate {
        self.fate_within(value, STEPS)
    }

    /// What can happen to the promises in the list that `value` gives. Only lists that `map` makes or that are
    /// written out are followed.
    pub(super) fn fate_of_list(&mut self, value: P<Node>) -> Fate {
        let value = bare(value);
        let is_mapped = value.kind() == Kind::CallExpression
            && member(bare(value.as_call_expression().expression)).is_some_and(|(_, name)| name == "map");
        if is_mapped || value.kind() == Kind::ArrayLiteralExpression {
            self.fate_of_list_within(value, STEPS)
        } else {
            Fate::Elsewhere
        }
    }

    fn fate_of_list_within(&mut self, value: P<Node>, steps: u8) -> Fate {
        if value.kind() == Kind::ArrayLiteralExpression {
            let mut worst = Fate::CannotFail;
            for &element in value.elements() {
                worst = worst.max(match element.kind() {
                    Kind::SpreadElement => Fate::Elsewhere,
                    _ if self.is_plain(element) => Fate::CannotFail,
                    _ => self.fate_within(element, steps),
                });
            }
            return worst;
        }
        if value.kind() != Kind::CallExpression {
            return Fate::Elsewhere;
        }
        // `items.map(load)` and `Array.from(items, load)`.
        let make = match member(bare(value.as_call_expression().expression)) {
            Some((list, "map")) => {
                let list_type = self.context.checker.get_type_at_location(list);
                let list_type = self.context.checker.get_apparent_type(list_type);
                let is_list =
                    self.context.checker.is_array_type(list_type) || tsrs_checker::is_tuple_type_exported(list_type);
                value.arguments().first().filter(|_| is_list)
            }
            Some((array, "from")) if self.is_global(array, "Array") => value.arguments().get(1),
            _ => None,
        };
        let Some(&make) = make else { return Fate::Elsewhere };
        match self.implementation(bare(make)) {
            Some(function) => self.fate_of_result(function, steps),
            None => Fate::CanFail,
        }
    }

    fn fate_within(&mut self, value: P<Node>, steps: u8) -> Fate {
        if !self.spend(1) {
            return Fate::Unclear;
        }
        let value = bare(value);
        match value.kind() {
            Kind::ConditionalExpression => {
                let choice = value.as_conditional_expression();
                self.fate_within(choice.when_true, steps).max(self.fate_within(choice.when_false, steps))
            }
            Kind::NewExpression => match value.expression() {
                Some(class) if self.is_global(bare(class), "Promise") => self.fate_of_executor(value, steps),
                _ => Fate::Elsewhere,
            },
            Kind::CallExpression if self.is_promise_value(value) => self.fate_of_call(value, steps),
            _ => Fate::Elsewhere,
        }
    }

    fn fate_of_call(&mut self, call: P<Node>, steps: u8) -> Fate {
        let callee = bare(call.as_call_expression().expression);
        let arguments = call.arguments();
        if let Some((object, name)) = member(callee) {
            if self.is_global(object, "Promise") {
                return self.fate_of_combinator(name, arguments, steps);
            }
            if matches!(name, "then" | "catch" | "finally") && self.is_promise_value(object) {
                return self.fate_of_derived(object, name, arguments, steps);
            }
        }
        if self.is_waiting_timer(callee, arguments) {
            return Fate::CannotFail;
        }
        match self.implementation(callee) {
            Some(function) => self.fate_of_result(function, steps),
            None => Fate::CanFail,
        }
    }

    /// `setTimeout` of `node:timers/promises`, or the one that `promisify` makes. With options, a signal can end it early.
    fn is_waiting_timer(&mut self, callee: P<Node>, arguments: &[P<Node>]) -> bool {
        if arguments.len() > 2 {
            return false;
        }
        let Some(symbol) = symbol_of(callee, self.context) else { return false };
        if ["setTimeout", "setImmediate"].contains(&symbol.name()) && self.is_from_platform(symbol) {
            return true;
        }
        let Some(made) = symbol.value_declaration().filter(|&declaration| tsrs_ast::is_var_const(declaration)) else {
            return false;
        };
        if made.kind() != Kind::VariableDeclaration {
            return false;
        }
        let Some(made) = made.initializer().map(bare).filter(|made| made.kind() == Kind::CallExpression) else {
            return false;
        };
        let promisify = symbol_of(bare(made.as_call_expression().expression), self.context);
        promisify.is_some_and(|symbol| symbol.name() == "promisify" && self.is_from_platform(symbol))
            && made.arguments().first().is_some_and(|&timer| self.is_timer(bare(timer)))
    }

    /// `Promise.name(...)`.
    fn fate_of_combinator(&mut self, name: &str, arguments: &[P<Node>], steps: u8) -> Fate {
        let Some(&first) = arguments.first() else {
            return if name == "resolve" { Fate::CannotFail } else { Fate::CanFail };
        };
        match name {
            // Gives back a promise it is given, and follows anything else that has a `then`.
            "resolve" if self.is_plain(first) => Fate::CannotFail,
            "resolve" => {
                let given = self.context.checker.get_type_at_location(first);
                let is_foreign = !utils::union_type_parts(&given).iter().any(|&part| {
                    part.flags().intersects(TypeFlags::AnyOrUnknown | TypeFlags::Instantiable) || self.is_promise(part)
                });
                if is_foreign { Fate::CanFail } else { self.fate_within(first, steps) }
            }
            "allSettled" => {
                let given = self.context.checker.get_type_at_location(first);
                let is_list = self.context.checker.is_array_type(given) || tsrs_checker::is_tuple_type_exported(given);
                if is_list { Fate::CannotFail } else { Fate::CanFail }
            }
            "all" | "race" | "any" => {
                let list = bare(first);
                let is_empty = list.kind() == Kind::ArrayLiteralExpression && list.elements().is_empty();
                // This one is new, wherever the others come from.
                match self.fate_of_list_within(list, steps) {
                    fate @ (Fate::CannotFail | Fate::Unclear) if name != "any" || !is_empty => fate,
                    _ => Fate::CanFail,
                }
            }
            _ => Fate::CanFail,
        }
    }

    /// `before.name(...)`: a new promise, which is rejected if a handler throws or if nothing handled `before`.
    fn fate_of_derived(&mut self, before: P<Node>, name: &str, handlers: &[P<Node>], steps: u8) -> Fate {
        let before = self.fate_within(before, steps);
        let mut after = |handler: Option<&P<Node>>| {
            if is_absent(handler) {
                None
            } else if self.is_calm_handler(handler, steps) {
                Some(Fate::CannotFail)
            } else {
                Some(Fate::CanFail)
            }
        };
        let fate = match name {
            "then" => after(handlers.first()).max(Some(after(handlers.get(1)).unwrap_or(before))).unwrap_or(before),
            "catch" if before == Fate::CannotFail => before,
            "catch" => after(handlers.first()).unwrap_or(before),
            _ => after(handlers.first()).max(Some(before)).unwrap_or(before),
        };
        // This one is new, wherever `before` comes from.
        if fate == Fate::Elsewhere { Fate::CanFail } else { fate }
    }

    fn is_calm_handler(&mut self, handler: Option<&P<Node>>, steps: u8) -> bool {
        let Some(&handler) = handler else { return false };
        let handler = bare(handler);
        self.is_harmless_call(handler)
            || self.implementation(handler).is_some_and(|function| self.is_calm_function(function, steps))
    }

    /// `new Promise(executor)`. Without a `reject`, only an error in the executor itself or a promise given to `resolve`
    /// can reject it. Where the code calls something that is not known, neither is claimed.
    fn fate_of_executor(&mut self, made: P<Node>, steps: u8) -> Fate {
        let arguments = if made.as_new_expression().arguments.is_some() { made.arguments() } else { &[] };
        let Some(executor) = arguments.first().and_then(|&executor| written_function(executor)) else {
            return Fate::CanFail;
        };
        let (parameters, body) = (executor.parameters(), executor.body());
        let Some(body) = body.filter(|_| parameters.len() < 2 && !tsrs_ast::is_async_function(executor)) else {
            return Fate::CanFail;
        };
        let resolve = match parameters.first().and_then(|parameter| parameter.name()) {
            Some(name) if name.kind() == Kind::Identifier => Some((name, name.text())),
            Some(_) => return Fate::CanFail,
            None => None,
        };
        let (mut throws, mut is_clear) = (false, true);
        let mut names = Vec::new();
        let mut look = |node: P<Node>| {
            if node.kind() == Kind::Identifier
                && (node.text() == "arguments" || resolve.is_some_and(|it| it.1 == node.text()))
            {
                names.push(node);
            }
            true
        };
        look(body);
        below(body, &mut look);
        for name in names {
            let call = name.parent().filter(|parent| parent.kind() == Kind::CallExpression);
            let Some(call) = call.filter(|_| name.text() != "arguments") else {
                is_clear = false;
                continue;
            };
            let callee = bare(call.as_call_expression().expression);
            if callee != name {
                is_clear &= self.is_timer(callee);
            } else if let Some(&value) = call.arguments().first()
                && !self.is_plain(value)
                && self.fate_within(value, steps) != Fate::CannotFail
            {
                let value_type = self.context.checker.get_type_at_location(value);
                throws |= utils::is_thenable_type(self.context.checker, value, value_type);
                is_clear = false;
            }
        }
        below(body, &mut |node| {
            throws |= node.kind() == Kind::ThrowStatement;
            !tsrs_ast::is_function_like(node)
        });
        if throws {
            Fate::CanFail
        } else if is_clear && self.is_calm(body, resolve.map(|(_, name)| name), steps) {
            Fate::CannotFail
        } else {
            Fate::Unclear
        }
    }

    /// What can happen to the promise that calling `function` gives.
    fn fate_of_result(&mut self, function: P<Node>, steps: u8) -> Fate {
        let Some(steps) = steps.checked_sub(1) else { return Fate::CanFail };
        if let Some(&known) = self.fates.get(&(function, steps)) {
            return known;
        }
        let fate = if tsrs_ast::is_async_function(function) {
            if self.is_calm_function(function, steps) { Fate::CannotFail } else { Fate::CanFail }
        } else {
            let mut worst = None;
            for value in returned(function) {
                let fate = self.fate_of_returned(value, function, steps);
                worst = worst.max(Some(fate));
            }
            worst.unwrap_or(Fate::CanFail)
        };
        self.fates.insert((function, steps), fate);
        fate
    }

    /// The same for one of the values that `function` returns. A constant that is only made and returned is as good as
    /// what it was made from.
    fn fate_of_returned(&mut self, value: P<Node>, function: P<Node>, steps: u8) -> Fate {
        let value = bare(value);
        if value.kind() != Kind::Identifier {
            return self.fate_within(value, steps);
        }
        let declaration = symbol_of(value, self.context).and_then(|symbol| symbol.value_declaration());
        let made = declaration
            .filter(|&one| one.kind() == Kind::VariableDeclaration && tsrs_ast::is_var_const(one))
            .and_then(|one| one.initializer());
        let Some(made) = made else { return Fate::Elsewhere };
        let (mut uses, mut nodes) = (0_usize, 0_usize);
        below(function, &mut |node| {
            nodes = nodes.saturating_add(1);
            if node.kind() == Kind::Identifier && node.text() == value.text() {
                uses = uses.saturating_add(1);
            }
            true
        });
        self.spend(nodes);
        if uses == 2 { self.fate_within(made, steps) } else { Fate::Elsewhere }
    }

    /// Whether calling `function` cannot throw, and what it returns cannot fail either.
    fn is_calm_function(&mut self, function: P<Node>, steps: u8) -> bool {
        let Some(steps) = steps.checked_sub(1) else { return false };
        if let Some(&known) = self.calm.get(&(function, steps)) {
            return known;
        }
        let takes_plainly = function.parameters().iter().all(|parameter| {
            parameter.initializer().is_none() && parameter.name().is_some_and(|name| name.kind() == Kind::Identifier)
        });
        let is_calm = takes_plainly
            && function.body().is_some_and(|body| {
                if body.kind() == Kind::Block {
                    self.is_calm(body, None, steps)
                } else {
                    self.is_calm_result(body, steps)
                }
            });
        self.calm.insert((function, steps), is_calm);
        is_calm
    }

    fn is_calm_result(&mut self, value: P<Node>, steps: u8) -> bool {
        if !self.is_calm(value, None, steps) {
            return false;
        }
        // Whatever the handler was given: `(error) => error`.
        let is_parameter = bare(value).kind() == Kind::Identifier
            && symbol_of(bare(value), self.context)
                .and_then(|symbol| symbol.value_declaration())
                .is_some_and(|declaration| declaration.kind() == Kind::Parameter);
        is_parameter || self.is_plain(value) || self.fate_within(value, steps) == Fate::CannotFail
    }

    /// Whether running `node` cannot throw, as far as its types are right. `resolve` is the function that settles the
    /// promise being made, whose uses are looked at elsewhere.
    fn is_calm(&mut self, node: P<Node>, resolve: Option<&'static str>, steps: u8) -> bool {
        if !self.spend(1) {
            return false;
        }
        if tsrs_ast::is_function_like(node) || tsrs_ast::is_type_node(node) {
            return true;
        }
        match node.kind() {
            Kind::ThrowStatement
            | Kind::DeleteExpression
            | Kind::TaggedTemplateExpression
            | Kind::YieldExpression
            | Kind::ClassDeclaration
            | Kind::ClassExpression
            | Kind::WithStatement => return false,
            Kind::AwaitExpression => {
                let operand = node.as_await_expression().expression;
                if !self.is_plain(operand) && self.fate_within(operand, steps) != Fate::CannotFail {
                    return false;
                }
            }
            Kind::ReturnStatement => {
                return node.expression().is_none_or(|value| self.is_calm_result(value, steps));
            }
            Kind::CallExpression => {
                let callee = bare(node.as_call_expression().expression);
                let settles = callee.kind() == Kind::Identifier && resolve == Some(callee.text());
                if !settles
                    && !self.is_harmless_call(callee)
                    && !self.implementation(callee).is_some_and(|function| self.is_calm_function(function, steps))
                {
                    return false;
                }
            }
            Kind::NewExpression => {
                const CLASSES: [&str; 8] =
                    ["Error", "TypeError", "RangeError", "Map", "Set", "Date", "AbortController", "Promise"];
                let class = node.expression().map(bare);
                if !class.is_some_and(|class| CLASSES.iter().any(|name| self.is_global(class, name))) {
                    return false;
                }
            }
            Kind::ForOfStatement => {
                let each = node.as_for_in_or_of_statement();
                let list = self.context.checker.get_type_at_location(each.expression);
                if each.await_modifier.is_some() || !self.context.checker.is_array_type(list) {
                    return false;
                }
            }
            _ => {}
        }
        let mut is_calm = true;
        node.for_each_child(&mut |child| {
            is_calm = is_calm && self.is_calm(child, resolve, steps);
            false
        });
        is_calm
    }

    /// Whether anything else can happen while a function waits for `value`. Nothing can if `value` is no promise or a
    /// settled one: the function then goes on before Node.js looks for rejections that nobody handles.
    pub(super) fn waits(&mut self, value: P<Node>) -> bool {
        self.waits_within(value, STEPS)
    }

    fn waits_within(&mut self, value: P<Node>, steps: u8) -> bool {
        if !self.spend(1) {
            return false;
        }
        let value = bare(value);
        // A value of type `any` is an error of its own, and says nothing here.
        let value_type = self.context.checker.get_type_at_location(value);
        if !utils::is_thenable_type(self.context.checker, value, value_type) {
            return false;
        }
        match value.kind() {
            Kind::ConditionalExpression => {
                let choice = value.as_conditional_expression();
                self.waits_within(choice.when_true, steps) || self.waits_within(choice.when_false, steps)
            }
            Kind::Identifier => {
                let Some(steps) = steps.checked_sub(1) else { return true };
                let declaration = symbol_of(value, self.context).and_then(|symbol| symbol.value_declaration());
                let made = declaration
                    .filter(|&one| one.kind() == Kind::VariableDeclaration && tsrs_ast::is_var_const(one))
                    .and_then(|one| one.initializer());
                made.is_none_or(|made| self.waits_within(made, steps))
            }
            Kind::CallExpression => self.waits_for_call(value, steps),
            _ => true,
        }
    }

    fn waits_for_call(&mut self, call: P<Node>, steps: u8) -> bool {
        let callee = bare(call.as_call_expression().expression);
        let arguments = call.arguments();
        if let Some((object, name)) = member(callee) {
            if self.is_global(object, "Promise") {
                return match name {
                    "resolve" => arguments.first().is_some_and(|&value| self.waits_within(value, steps)),
                    "reject" => false,
                    "all" | "allSettled" | "race" | "any" => {
                        let list = arguments.first().map(|&list| bare(list));
                        let list = list.filter(|list| list.kind() == Kind::ArrayLiteralExpression);
                        list.is_none_or(|list| {
                            list.elements().iter().any(|&element| {
                                element.kind() == Kind::SpreadElement || self.waits_within(element, steps)
                            })
                        })
                    }
                    _ => true,
                };
            }
            if matches!(name, "then" | "catch" | "finally") && self.is_promise_value(object) {
                return self.waits_within(object, steps)
                    || arguments.iter().any(|&handler| {
                        !is_absent(Some(&handler))
                            && self
                                .implementation(bare(handler))
                                .is_none_or(|function| self.waits_in_function(function, steps))
                    });
            }
        }
        self.implementation(callee).is_none_or(|function| self.waits_in_function(function, steps))
    }

    /// Whether the promise that calling `function` gives is still open when the call returns.
    fn waits_in_function(&mut self, function: P<Node>, steps: u8) -> bool {
        let Some(steps) = steps.checked_sub(1) else { return true };
        if let Some(&known) = self.waiting.get(&(function, steps)) {
            return known;
        }
        let mut awaited = returned(function);
        let mut waits = false;
        if tsrs_ast::is_async_function(function) {
            below(function, &mut |node| {
                match node.kind() {
                    Kind::AwaitExpression => awaited.push(node.as_await_expression().expression),
                    Kind::ForOfStatement => waits |= node.as_for_in_or_of_statement().await_modifier.is_some(),
                    _ => {}
                }
                !tsrs_ast::is_function_like(node)
            });
        } else {
            // A generator, which hands out an iterator.
            waits = function.body_data().is_some_and(|body| body.asterisk_token.is_some());
        }
        let waits = waits || awaited.into_iter().any(|value| self.waits_within(value, steps));
        self.waiting.insert((function, steps), waits);
        waits
    }
}
