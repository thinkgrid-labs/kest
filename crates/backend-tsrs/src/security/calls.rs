//! What calls and `new` give back.

use std::rc::Rc;

use tsrs_ast::{Kind, Node};
use tsrs_core::P;

use super::entry::What;
use super::inside;
use super::judge::ALL;
use super::library::Thing;
use super::trace::{Argument, Form, Input, Part, Tracer, Value, argument, core, formed, is_access, key, safe, unknown};
use crate::behavior::below;

/// Methods of texts and lists that leave in the result what a shell could be harmed by.
const KEEPS: [&str; 17] = [
    "toString",
    "valueOf",
    "trim",
    "trimStart",
    "trimEnd",
    "toLowerCase",
    "toUpperCase",
    "slice",
    "substring",
    "substr",
    "normalize",
    "padStart",
    "padEnd",
    "repeat",
    "concat",
    "flat",
    "reverse",
];

impl Tracer<'_, '_> {
    pub(super) fn call(&mut self, call: P<Node>) -> Value {
        let Some(callee) = inside(call).map(core) else { return unknown() };
        let first = argument(call, 0);
        if is_access(callee)
            && let Some(value) = self.method(callee, call, first)
        {
            return value;
        }
        if callee.kind() == Kind::Identifier {
            let name = callee.text();
            if matches!(name, "Number" | "parseInt" | "parseFloat" | "Boolean" | "BigInt" | "isNaN" | "isFinite")
                && self.is_global(callee, name)
            {
                return safe();
            }
            if matches!(name, "String" | "decodeURIComponent" | "decodeURI" | "unescape")
                && self.is_global(callee, name)
            {
                return self.of(first);
            }
        }
        match self.thing(callee) {
            Some(Thing::Function(function)) => self.result(function, call),
            Some(Thing::Export(export)) => match (export.module, export.name()) {
                ("path", "join" | "resolve" | "normalize" | "basename") => {
                    let mut whole = Vec::new();
                    for &one in call.arguments() {
                        whole.extend(self.of(Argument::Written(one)).into_iter().flatten());
                    }
                    formed(vec![whole], Form::Held)
                }
                ("url", "parse") => self.read_from(first, What::ParsedUrl),
                ("querystring", "parse" | "decode") => self.read_from(first, What::Anything),
                _ => unknown(),
            },
            _ => unknown(),
        }
    }

    /// The value of an argument as a whole.
    fn of(&mut self, argument: Argument) -> Value {
        match argument {
            Argument::Written(value) if value.kind() != Kind::SpreadElement => {
                self.wanting(Vec::new(), |tracer| tracer.value(value))
            }
            _ => unknown(),
        }
    }

    /// What something reads out of a text: input stays input, as `what`.
    fn read_from(&mut self, argument: Argument, what: What) -> Value {
        let value = self.of(argument);
        self.read_as(value, what)
    }

    fn read_as(&mut self, value: Value, what: What) -> Value {
        // A fixed beginning, as in `new URL("http://host" + request.url)`, does not make it less of an input.
        let found = value.into_iter().flatten().find_map(|part| match part {
            // What a check of the text says about what is read out of it is not known.
            Part::Outside(input) if self.passing(&input) == ALL => Some(input),
            _ => None,
        });
        let is_text = matches!(what, What::Schema(_) | What::Parsed(_));
        found.map_or_else(unknown, |input| {
            let form = if is_text { input.form } else { Form::Cut };
            vec![vec![Part::Outside(Rc::new(Input { what, form, ..Input::clone(&input) }))]]
        })
    }

    /// Which of the texts that are tried an input can be. [`ALL`] if it can be any text, and 0 if none is known.
    pub(super) fn passing(&mut self, input: &Input) -> u64 {
        match input.what {
            What::Text | What::Anything => input.passing,
            What::Schema(schema) => input.passing & self.lets_text_through(schema, &[]),
            _ => 0,
        }
    }

    /// What a method gives back, if it is one that is known.
    fn method(&mut self, callee: P<Node>, call: P<Node>, first: Argument) -> Option<Value> {
        let object = inside(callee).map(core)?;
        let name = key(callee);
        if object.kind() == Kind::Identifier {
            match (object.text(), name) {
                ("JSON", "parse") if self.is_global(object, "JSON") => {
                    // A second argument can change every value.
                    let is_plain = call.arguments().len() == 1;
                    return Some(if is_plain { self.read_from(first, What::Anything) } else { unknown() });
                }
                ("JSON", "stringify") if self.is_global(object, "JSON") => {
                    return Some(formed(self.of(first), Form::Held));
                }
                ("Math" | "Date", _) if self.is_global(object, object.text()) => return Some(safe()),
                ("Buffer", "concat") if self.is_global(object, "Buffer") => {
                    let list = self.of(first);
                    return Some(formed(self.element(list), Form::Held));
                }
                ("Buffer", "from") if self.is_global(object, "Buffer") && call.arguments().len() == 1 => {
                    return Some(formed(self.of(first), Form::Held));
                }
                _ => {}
            }
        }
        if matches!(name, "parse" | "safeParse" | "parseAsync" | "safeParseAsync") && self.accepts(object).is_some() {
            let Argument::Written(argument) = first else { return Some(unknown()) };
            // `safeParse` puts what it was given under `data`.
            let is_safe = name.starts_with("safe");
            let mut want = self.wanted();
            if is_safe && !want.is_empty() {
                want.remove(0);
            }
            let value = self.wanting(want, |tracer| tracer.value(argument));
            let what = if is_safe { What::Parsed(object) } else { What::Schema(object) };
            return Some(self.read_as(value, what));
        }
        if matches!(name, "get" | "getAll" | "header") {
            let value = self.of(Argument::Written(object));
            return match &value[..] {
                [shape] => match &shape[..] {
                    [Part::Outside(input)] => self.input_call(&Rc::clone(input), name, call),
                    _ => None,
                },
                _ => None,
            };
        }
        let is_known = KEEPS.contains(&name) || matches!(name, "join" | "split" | "map" | "filter");
        // `path.normalize(value)` is no method of a text.
        let is_method =
            is_known && self.is_method_of_platform(callee) && !matches!(self.thing(object), Some(Thing::Export(_)));
        if !is_method {
            return None;
        }
        // `buffer.toString("hex")` leaves nothing of the text.
        if name == "toString" && !call.arguments().is_empty() {
            let Argument::Written(encoding) = first else { return Some(unknown()) };
            let encoding = core(encoding);
            let is_text = tsrs_ast::is_string_literal_like(encoding) && matches!(encoding.text(), "utf8" | "utf-8");
            if !is_text {
                return Some(unknown());
            }
        }
        let value = self.of(Argument::Written(object));
        let form = match name {
            "toString" | "valueOf" | "trim" | "trimStart" | "trimEnd" | "normalize" | "flat" | "filter"
            // The results of the function have their own.
            | "map" => Form::Same,
            "toLowerCase" | "padStart" | "padEnd" | "repeat" | "concat" | "join" => Form::Held,
            _ => Form::Cut,
        };
        let changed = match name {
            "join" => {
                let mut parts = self.element(value).into_iter().flatten().collect::<Vec<_>>();
                parts.extend(call.arguments().iter().flat_map(|&one| self.of(Argument::Written(one))).flatten());
                vec![parts]
            }
            "split" => vec![vec![Part::List(Rc::new(value.into_iter().flatten().collect()))]],
            "map" => {
                let function = match first {
                    Argument::Written(function) => self.thing(function),
                    _ => None,
                };
                let Some(Thing::Function(function)) = function else { return Some(unknown()) };
                // Its parameter gets the elements, which `parameter` finds by itself.
                let mut parts = Vec::new();
                for result in super::trace::returned(function) {
                    parts.extend(self.of(Argument::Written(result)).into_iter().flatten());
                }
                vec![vec![Part::List(Rc::new(parts))]]
            }
            "filter" => {
                let is_harmless = matches!(first, Argument::Written(test) if self.is_global(core(test), "Boolean"));
                if is_harmless { value } else { unknown() }
            }
            "concat" => self.concatenated(value, call),
            _ => value,
        };
        Some(if form == Form::Same { changed } else { formed(changed, form) })
    }

    /// `value.concat(...)`, of a text or of a list.
    fn concatenated(&mut self, value: Value, call: P<Node>) -> Value {
        let is_list = value.iter().flatten().any(|part| matches!(part, Part::List(_) | Part::Written(..)));
        let value = if is_list { self.element(value) } else { value };
        let mut parts: Vec<Part> = value.into_iter().flatten().collect();
        for &one in call.arguments() {
            let more = self.of(Argument::Written(one));
            parts.extend(if is_list { self.element(more) } else { more }.into_iter().flatten());
        }
        vec![if is_list { vec![Part::List(Rc::new(parts))] } else { parts }]
    }

    pub(super) fn construction(&mut self, made: P<Node>) -> Value {
        let Some(class) = inside(made).map(core) else { return unknown() };
        let first = argument(made, 0);
        if self.is_global(class, "URL") {
            // Relative to an address of the program: only the first argument is input.
            return self.read_from(first, What::Url);
        }
        if self.is_global(class, "URLSearchParams") {
            return self.read_from(first, What::SearchParams);
        }
        if self.is_global(class, "Promise")
            && let Argument::Written(executor) = first
        {
            return self.promised(core(executor));
        }
        unknown()
    }

    /// What `new Promise((resolve) => { ... resolve(value) })` gives.
    fn promised(&mut self, executor: P<Node>) -> Value {
        if !matches!(executor.kind(), Kind::ArrowFunction | Kind::FunctionExpression) {
            return unknown();
        }
        let resolve = executor.parameters().first().and_then(|parameter| parameter.name());
        let Some(resolve) = resolve.filter(|name| name.kind() == Kind::Identifier) else { return unknown() };
        let mut results = Vec::new();
        let mut nodes = 0_usize;
        below(executor, &mut |node| {
            nodes = nodes.saturating_add(1);
            let callee = inside(node).filter(|_| node.kind() == Kind::CallExpression);
            if callee.is_some_and(|callee| callee.kind() == Kind::Identifier && callee.text() == resolve.text()) {
                results.extend(node.arguments().first().copied());
            }
            true
        });
        self.spend(nodes.checked_div(16).unwrap_or(nodes));
        let mut all = Vec::new();
        for result in results {
            all.extend(self.value(result));
        }
        if all.is_empty() { unknown() } else { all }
    }
}
