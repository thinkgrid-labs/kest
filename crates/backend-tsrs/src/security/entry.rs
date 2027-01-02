//! Where input from outside enters: the functions that a library calls with it, and what each part of it can hold.
//!
//! Every entry here was tried at run time with the oldest and the newest version that it accepts. Other versions are left
//! alone, because what reaches a function there is not known.

use std::rc::Rc;

use tsrs_ast::{Kind, Node};
use tsrs_checker::TypeFlags;
use tsrs_core::P;

use super::inside;
use super::judge::ALL;
use super::library::{Export, Thing};
use super::project::last_name;
use super::schema::Accepts;
use super::trace::{
    ANY_KEY, Form, Input, Part, Tracer, Value, core, is_access, is_library, key, returned, safe, unknown,
};
use crate::behavior::bare;

/// The kinds of input. Each knows what its parts are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum What {
    /// Any text.
    Text,
    /// Any JSON value.
    Anything,
    /// What a schema of `zod` accepts.
    Schema(P<Node>),
    /// An object whose fields are described by an object of schemas.
    Fields(P<Node>),
    /// The result of `safeParse` with a schema.
    Parsed(P<Node>),
    /// The request that `node:http` gives.
    HttpRequest,
    /// The request that Express gives to the handler which this call registers.
    ExpressRequest(P<Node>),
    /// The request of a route in Nest.
    NestRequest,
    Headers,
    /// `new URL(...)` of an input.
    Url,
    SearchParams,
    /// The result of `url.parse`.
    ParsedUrl,
    /// A whole message of an MCP client, and its parameters.
    McpRequest,
    McpParams,
}

/// What stands between a request and a handler of Express.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Before {
    /// Something that can change the request or end it, in a way that is not known.
    pub(super) is_unclear: bool,
    /// Something that reads the body.
    has_parser: bool,
}

/// A route that handlers are added to one after the other.
pub(super) struct Route {
    /// The app or the router.
    pub(super) by: P<Node>,
    pub(super) path: Option<&'static str>,
    is_unclear: bool,
}

const MCP: &str = "@modelcontextprotocol/sdk";
const MCP_SERVER: &str = "@modelcontextprotocol/server";
const NEST: &str = "@nestjs/common";
pub(super) const ROUTES: [&str; 8] = ["get", "post", "put", "patch", "delete", "options", "head", "all"];

fn input(what: What, owner: impl Into<Rc<str>>, keys: Vec<&'static str>, place: P<Node>) -> Value {
    vec![vec![Part::Outside(Rc::new(Input::new(what, owner.into(), keys, place)))]]
}

/// The text of a name that is written out, to repeat it in a message.
pub(super) fn written(value: Option<&P<Node>>) -> Option<&'static str> {
    value.map(|&value| core(value)).filter(|&value| tsrs_ast::is_string_literal_like(value)).map(|value| value.text())
}

fn owner(kind: &str, name: Option<&str>) -> String {
    name.map_or_else(|| kind.to_owned(), |name| format!("{kind} `{name}`"))
}

impl Tracer<'_, '_> {
    /// What is under `key` in an input.
    pub(super) fn input_member(&mut self, input: &Rc<Input>, key: &'static str) -> Value {
        let with = |what: What, is_named: bool| {
            let mut part = Input::clone(input);
            part.what = what;
            // An address holds some characters only in another form. Anything else that is taken out is a text of its own.
            let is_address = matches!(key, "url" | "originalUrl" | "pathname") && input.what != What::Anything;
            part.form = if is_address { Form::Cut } else { Form::Same };
            if is_named {
                part.keys.push(key);
            }
            vec![vec![Part::Outside(Rc::new(part))]]
        };
        match input.what {
            What::Anything => with(What::Anything, true),
            What::Schema(schema) => match self.accepts(schema) {
                Some(Accepts::Fields(fields)) => {
                    self.field_schema(fields, key).map_or_else(unknown, |field| with(What::Schema(field), true))
                }
                Some(Accepts::ListOf(inner) | Accepts::ValuesOf(inner)) => with(What::Schema(inner), true),
                Some(Accepts::Anything) => with(What::Anything, true),
                Some(Accepts::Harmless) => safe(),
                _ => unknown(),
            },
            What::Fields(fields) => {
                self.field_schema(fields, key).map_or_else(unknown, |field| with(What::Schema(field), true))
            }
            What::Parsed(schema) => match key {
                "data" => with(What::Schema(schema), false),
                "success" => safe(),
                _ => unknown(),
            },
            What::HttpRequest | What::ExpressRequest(_) | What::NestRequest if key == "headers" => {
                if self.is_open(input.what, key) { with(What::Headers, true) } else { unknown() }
            }
            What::HttpRequest | What::ExpressRequest(_) if matches!(key, "url" | "originalUrl") => {
                if self.is_open(input.what, key) { with(What::Text, true) } else { unknown() }
            }
            What::HttpRequest if key == ANY_KEY => with(What::Text, false),
            What::ExpressRequest(_) | What::NestRequest if matches!(key, "query" | "params" | "body") => {
                if self.is_open(input.what, key) { with(What::Anything, true) } else { unknown() }
            }
            What::Headers if key == "content-length" => safe(),
            What::Headers if key != ANY_KEY => with(What::Text, true),
            What::Url => match key {
                "searchParams" => with(What::SearchParams, false),
                "pathname" => with(What::Text, true),
                _ => unknown(),
            },
            What::ParsedUrl => match key {
                "query" => with(What::Anything, true),
                "pathname" => with(What::Text, true),
                _ => unknown(),
            },
            What::McpRequest if key == "params" => with(What::McpParams, false),
            What::McpParams => match key {
                "arguments" => with(What::Anything, false),
                "name" => with(What::Text, true),
                _ => unknown(),
            },
            _ => unknown(),
        }
    }

    /// What a method gives that is called on an input, such as `searchParams.get("host")`.
    pub(super) fn input_call(&mut self, input: &Rc<Input>, name: &str, call: P<Node>) -> Option<Value> {
        let key = written(call.arguments().first());
        let is_reader = match input.what {
            What::SearchParams => matches!(name, "get" | "getAll"),
            What::ExpressRequest(_) => matches!(name, "get" | "header") && self.is_open(input.what, "headers"),
            _ => false,
        };
        if !is_reader || (key == Some("content-length")) {
            return None;
        }
        if input.passing != ALL {
            // What was looked at is the whole, and what that says about this part is not known.
            return None;
        }
        let mut part = Input::clone(input);
        part.what = What::Text;
        part.form = Form::Same;
        part.keys.extend(key);
        let part = Part::Outside(Rc::new(part));
        Some(vec![vec![if name == "getAll" { Part::List(Rc::new(vec![part])) } else { part }]])
    }

    /// What a library passes to the parameter at `index` of `function`. None if no library is known to call it.
    pub(super) fn entered(&mut self, function: P<Node>, index: usize) -> Option<Value> {
        if let Some(value) = self.nest(function, index) {
            return Some(value);
        }
        // For one call of the wrapper that made it, only what is done with the result of that call counts.
        if handed_to(function).is_none()
            && let Some(maker) = self.unit(function)
            && let Some((call, scope)) = self.frame_of(maker)
            && self.gives_back(maker, function)
        {
            return self.within(scope, |tracer| tracer.result_gets(call, function, index));
        }
        let mut found: Option<Value> = None;
        for (call, at) in self.registrations(function) {
            if let Some(value) = self.registered(call, at, index) {
                found.get_or_insert_default().extend(value);
            }
        }
        found
    }

    /// The calls that `function` is handed to, and its position among the arguments.
    pub(super) fn registrations(&mut self, function: P<Node>) -> Vec<(P<Node>, usize)> {
        if let Some(call) = handed_to(function) {
            return vec![call];
        }
        let mut found = Vec::new();
        // `app.get("/", make())`: what `make` returns is handed over.
        if let Some(maker) = self.unit(function).filter(|&maker| returned(maker) == [function]) {
            for &call in self.callers(maker).iter() {
                found.extend(handed_to(call));
            }
        }
        found.extend(self.registered_by_name(function, &Thing::Function(function, None)));
        found
    }

    /// The calls that `value` is handed to under a name, if the name stands for `thing`, and its position.
    pub(super) fn registered_by_name(&mut self, value: P<Node>, thing: &Thing) -> Vec<(P<Node>, usize)> {
        let mut found = Vec::new();
        for name in self.names_of(value) {
            let index = self.project.index();
            for call in index.handed(name) {
                for (at, &argument) in call.arguments().iter().enumerate() {
                    if !self.spend(1) {
                        return Vec::new();
                    }
                    let is_it = last_name(argument) == Some(name)
                        && self.within(self.anywhere(), |tracer| tracer.thing(argument)).as_ref() == Some(thing);
                    if is_it && !found.contains(&(call, at)) {
                        found.push((call, at));
                    }
                }
            }
        }
        found
    }

    /// Whether `maker` returns `function`, which is written in it.
    fn gives_back(&mut self, maker: P<Node>, function: P<Node>) -> bool {
        returned(maker)
            .into_iter()
            .any(|one| matches!(self.thing(one), Some(Thing::Function(given, _)) if given == function))
    }

    /// Whether `call` calls a parameter of a function around its own, as in `(run) => (request) => run(request)`. What that
    /// passes on is asked for each use of the wrapper.
    pub(super) fn is_in_wrapper(&mut self, call: P<Node>) -> bool {
        let Some(callee) = inside(call).map(core).filter(|callee| callee.kind() == Kind::Identifier) else {
            return false;
        };
        let parameter = self.declaration(callee).map(|(_, declaration)| declaration);
        let wrapper = parameter.filter(|one| one.kind() == Kind::Parameter).and_then(|one| one.parent());
        wrapper.is_some() && self.unit(call) != wrapper
    }

    /// What the function that `call` takes as argument `at` gets for its parameter `index`.
    pub(super) fn registered(&mut self, call: P<Node>, at: usize, index: usize) -> Option<Value> {
        let callee = core(inside(call)?);
        let arguments = call.arguments();
        let is_last = arguments.len() == at.saturating_add(1);
        if let Some(route) = self.chained(call) {
            let is_handler = arguments.get(at).is_none_or(|&handler| self.parameters(handler) < Some(4));
            if index != 0 || !is_handler || route.is_unclear {
                return Some(unknown());
            }
            return Some(input(What::ExpressRequest(call), owner("the request to", route.path), Vec::new(), call));
        }
        match self.within(self.anywhere(), |tracer| tracer.thing(callee)) {
            Some(Thing::Made { export, members, .. }) => {
                let name = written(arguments.first());
                match (&export, &members[..]) {
                    (Export { module: MCP | MCP_SERVER, .. }, [method]) if export.name() == "McpServer" => {
                        let method = *method;
                        if index != 0 || !is_last {
                            return Some(unknown());
                        }
                        return Some(self.mcp(&export, method, call, name));
                    }
                    (Export { module: MCP | MCP_SERVER, .. }, [.., "setRequestHandler"]) => {
                        let is_server = match export.name() {
                            "Server" => members.len() == 1,
                            "McpServer" => members.len() == 2 && members.first() == Some(&"server"),
                            _ => false,
                        };
                        let is_known = is_server && index == 0 && at == 1 && self.is_call_request(&export, arguments);
                        return Some(if is_known {
                            input(What::McpRequest, "an MCP request", Vec::new(), call)
                        } else {
                            unknown()
                        });
                    }
                    (Export { module: "http" | "https", .. }, ["on" | "addListener"])
                        if export.name() == "createServer" && name == Some("request") =>
                    {
                        return Some(http(index, call));
                    }
                    (Export { module: "express", .. }, [method]) if is_express(&export) => {
                        let is_route = ROUTES.contains(method) && at > 0;
                        // A handler of errors gets the error first.
                        let is_handler = arguments.get(at).is_none_or(|&handler| self.parameters(handler) < Some(4));
                        if index != 0 || !(is_route || *method == "use") || !is_handler {
                            return Some(unknown());
                        }
                        let path = written(arguments.first()).filter(|_| at > 0);
                        let kind = if path.is_some() { "the request to" } else { "an HTTP request" };
                        return Some(input(What::ExpressRequest(call), owner(kind, path), Vec::new(), call));
                    }
                    _ => {}
                }
            }
            Some(Thing::Function(wrapper, None)) => return self.wrapped(wrapper, call, at, index),
            // `wrap(options)(handler)`: with the options of this call.
            Some(Thing::Function(wrapper, Some(by))) => {
                let scope = self.scope_of_wrapped(wrapper, by)?;
                return self.within(scope, |tracer| tracer.wrapped(wrapper, call, at, index));
            }
            Some(Thing::Export(export)) if matches!(export.module, "http" | "https") => {
                return (export.name() == "createServer" && is_last).then(|| http(index, call));
            }
            _ => {}
        }
        if !is_access(callee) || at != 0 && key(callee) != "on" {
            return None;
        }
        self.called_back(callee, call, at, index)
    }

    /// What a method of the language, or a stream, passes to a function.
    fn called_back(&mut self, callee: P<Node>, call: P<Node>, at: usize, index: usize) -> Option<Value> {
        let object = inside(callee)?;
        let method = key(callee);
        if !self.is_method_of_platform(callee) || index != 0 {
            return None;
        }
        // The function is written here, and so is the object: both belong to the call that is looked at.
        match method {
            "forEach" | "map" | "flatMap" | "filter" | "some" | "every" | "find" if at == 0 => {
                let list = self.wanting(Vec::new(), |tracer| tracer.value(object));
                Some(self.element(list))
            }
            "then" if at == 0 => Some(self.value(object)),
            "on" if at == 1 && written(call.arguments().first()) == Some("data") => {
                let source = self.wanting(Vec::new(), |tracer| tracer.value(object));
                match &source[..] {
                    [shape] => match &shape[..] {
                        [Part::Outside(request)] if matches!(request.what, What::HttpRequest) => {
                            Some(input(What::Text, Rc::clone(&request.owner), vec!["body"], request.place))
                        }
                        _ => None,
                    },
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// What an MCP server passes to the function that `call` registers.
    fn mcp(&mut self, export: &Export, method: &str, call: P<Node>, name: Option<&str>) -> Value {
        let arguments = call.arguments();
        let is_first = export.module == MCP && export.has_major(1..=1);
        let is_second = export.module == MCP_SERVER && export.has_major(2..=2);
        let kind = if method.ends_with("rompt") { "the MCP prompt" } else { "the MCP tool" };
        let found = |what| input(what, owner(kind, name), Vec::new(), call);
        match method {
            "tool" | "prompt" if is_first => {
                let middle = arguments.get(1..arguments.len().saturating_sub(1)).unwrap_or_default();
                // Without schemas the function gets no arguments of the client.
                let fields = middle.iter().copied().find(|&one| self.is_fields(one));
                fields.map_or_else(unknown, |fields| found(What::Fields(fields)))
            }
            "registerTool" | "registerPrompt" if is_first || is_second => {
                let key = if method == "registerTool" { "inputSchema" } else { "argsSchema" };
                let Some(schema) = arguments.get(1).and_then(|&config| self.field_schema(config, key)) else {
                    return unknown();
                };
                if self.is_fields(schema) {
                    found(What::Fields(schema))
                } else if self.accepts(schema).is_some() {
                    found(What::Schema(schema))
                } else {
                    unknown()
                }
            }
            _ => unknown(),
        }
    }

    /// Whether a low-level handler is for the requests that carry arguments of a client.
    fn is_call_request(&mut self, export: &Export, arguments: &[P<Node>]) -> bool {
        let Some(&kind) = arguments.first() else { return false };
        if export.module == MCP_SERVER {
            return export.has_major(2..=2) && matches!(written(Some(&kind)), Some("tools/call" | "prompts/get"));
        }
        export.has_major(1..=1)
            && matches!(self.within(self.anywhere(), |tracer| tracer.thing(kind)), Some(Thing::Export(schema))
                if schema.module == MCP && matches!(schema.name(), "CallToolRequestSchema" | "GetPromptRequestSchema"))
    }

    /// How many parameters the function that `value` stands for has.
    fn parameters(&mut self, value: P<Node>) -> Option<usize> {
        match self.within(self.anywhere(), |tracer| tracer.thing(value))? {
            Thing::Function(function, _) => Some(function.parameters().len()),
            _ => None,
        }
    }

    /// Whether a part of a request reaches the handler as it was sent.
    fn is_open(&mut self, what: What, part: &'static str) -> bool {
        let What::ExpressRequest(call) = what else { return true };
        let (by, path) = if let Some(route) = self.chained(call) {
            (route.by, route.path)
        } else {
            let Some(Thing::Made { by, .. }) = inside(call).and_then(|callee| self.thing(callee)) else { return false };
            (by, written(call.arguments().first()))
        };
        let is_wrapped = self.scope.is_careful
            || call.arguments().iter().any(|&one| {
                matches!(self.within(self.anywhere(), |tracer| tracer.thing(one)), Some(Thing::Function(_, Some(_))))
            });
        let scope = if is_wrapped { self.carefully() } else { self.scope };
        let before = self.within(scope, |tracer| tracer.before(call, by, path, part, 0));
        if is_wrapped && self.within(scope, |tracer| tracer.may_be_checked(call, by, path, part)) {
            return false;
        }
        let is_plain_path = path.is_some_and(|path| !path.contains(['(', ')', '*', '?', '+', '{', '[']));
        let is_known = match part {
            "body" => before.has_parser,
            "params" => is_plain_path && self.project.index().calls("param").next().is_none(),
            "query" => !self.project.index().calls("set").any(|set| {
                written(set.arguments().first()) == Some("query parser") && written(set.arguments().get(1)).is_none()
            }),
            _ => true,
        };
        is_known && !before.is_unclear
    }

    /// The route that `call` adds a handler to, for `router.route("/").get(handler)`.
    pub(super) fn chained(&mut self, call: P<Node>) -> Option<Route> {
        let callee = core(inside(call)?);
        if !is_access(callee) || !ROUTES.contains(&key(callee)) {
            return None;
        }
        let mut is_unclear = false;
        let mut object = core(inside(callee)?);
        while object.kind() == Kind::CallExpression && self.spend(1) {
            let method = Some(core(inside(object)?)).filter(|&method| is_access(method))?;
            if key(method) == "route" {
                let maker = inside(method)?;
                return match self.within(self.anywhere(), |tracer| tracer.thing(maker))? {
                    Thing::Made { export, by, members } if members.is_empty() && is_express(&export) => {
                        Some(Route { by, path: written(object.arguments().first()), is_unclear })
                    }
                    _ => None,
                };
            }
            // Its handlers run first, if they are for all methods.
            is_unclear |= key(method) == "all";
            if !ROUTES.contains(&key(method)) {
                return None;
            }
            object = core(inside(method)?);
        }
        None
    }

    /// What runs before the handler that `call` registers on the app or router that `by` makes.
    fn before(&mut self, call: P<Node>, by: P<Node>, path: Option<&str>, part: &'static str, depth: u8) -> Before {
        let mut before = Before::default();
        if depth > 3 {
            return Before { is_unclear: true, ..before };
        }
        // Handlers of the same route that come first.
        let handlers = call.arguments().iter().skip(usize::from(written(call.arguments().first()).is_some()));
        let own: Vec<P<Node>> = handlers.copied().take_while(|&one| !self.is_final(one, by, call)).collect();
        for handler in own {
            self.passes_through(handler, part, &mut before);
        }
        let project = self.project;
        for other in project.index().calls("use") {
            if !self.spend(1) || other == call || before.is_unclear {
                break;
            }
            let Some(callee) = inside(other) else { continue };
            let Some(Thing::Made { by: app, export, members }) =
                self.within(self.anywhere(), |tracer| tracer.thing(callee))
            else {
                continue;
            };
            if !is_express(&export) || members != ["use"] {
                continue;
            }
            let prefix = written(other.arguments().first());
            let handlers = other.arguments().get(usize::from(prefix.is_some())..).unwrap_or_default();
            if app == by {
                let is_elsewhere =
                    prefix.zip(path).is_some_and(|(prefix, path)| !path.starts_with(prefix.trim_end_matches('/')));
                if !is_elsewhere && is_earlier(other, call) {
                    for &handler in handlers {
                        self.passes_through(handler, part, &mut before);
                    }
                }
            } else if handlers.iter().any(|&one| self.is_made_by(one, by)) {
                // Our router, mounted on another one or on the app: what that runs first comes first.
                let outer = self.before(other, app, None, part, depth.saturating_add(1));
                before.is_unclear |= outer.is_unclear;
                before.has_parser |= outer.has_parser;
            }
        }
        before
    }

    pub(super) fn is_made_by(&mut self, value: P<Node>, maker: P<Node>) -> bool {
        matches!(self.within(self.anywhere(), |tracer| tracer.thing(value)), Some(Thing::Made { by, members, .. })
            if by == maker && members.is_empty())
    }

    /// Whether `handler` is the last one of `call`, or the router that is mounted with it.
    fn is_final(&mut self, handler: P<Node>, by: P<Node>, call: P<Node>) -> bool {
        call.arguments().last() == Some(&handler) || self.is_made_by(handler, by)
    }

    /// Notes what one handler does with the request before it goes on.
    pub(super) fn passes_through(&mut self, handler: P<Node>, part: &'static str, before: &mut Before) {
        let handler = core(handler);
        match self.within(self.anywhere(), |tracer| tracer.thing(handler)) {
            Some(Thing::Made { export, by, members }) if export.module == "express" && members.is_empty() => {
                let is_parser = matches!(export.name(), "json" | "urlencoded" | "text" | "raw");
                let options = by.arguments().first().copied().filter(|_| is_parser);
                let is_plain =
                    options.is_none_or(|options| ["verify", "reviver", "type"].iter().all(|name| lacks(options, name)));
                before.has_parser |= is_parser;
                before.is_unclear |= !(is_plain && (is_parser || matches!(export.name(), "Router" | "static")));
            }
            Some(Thing::Function(function, by)) => {
                let is_for_errors = function.parameters().len() > 3;
                before.is_unclear |= !is_for_errors
                    && self.within(self.anywhere(), |tracer| match by {
                        _ if !tracer.scope.is_careful => tracer.checks_parameter(function, 0, &[part]),
                        // With the handler that the wrapper got here, and not one that it got elsewhere.
                        Some(by) => tracer.wrapped_looks(function, by, part),
                        None => tracer.request_is_looked_at(function, 0, part),
                    });
            }
            Some(Thing::Other(..)) if tsrs_ast::is_string_literal_like(handler) => {}
            _ => before.is_unclear = true,
        }
    }

    /// What Nest passes to a parameter of a route.
    fn nest(&mut self, method: P<Node>, index: usize) -> Option<Value> {
        if method.kind() != Kind::MethodDeclaration {
            return None;
        }
        let parameter = method.parameters().get(index).copied()?;
        let decorators = parameter.decorators();
        let &[decorator] = &decorators[..] else { return (!decorators.is_empty()).then(unknown) };
        let class = method.parent().filter(|&class| tsrs_ast::is_class_like(class))?;
        let (source, call) = self.decorator(decorator)?;
        if source.module != NEST || !source.has_major(10..=12) {
            return Some(unknown());
        }
        // Any other decorator can bring a guard, a pipe or something else that runs first.
        let mut is_route = false;
        for decorator in class.decorators().into_iter().chain(method.decorators()) {
            let name = match self.decorator(decorator) {
                Some((export, _)) if export.module == NEST => export.name(),
                _ => return Some(unknown()),
            };
            match name {
                "Get" | "Post" | "Put" | "Patch" | "Delete" | "Options" | "Head" | "All" => is_route = true,
                "Controller" | "HttpCode" | "Header" | "Version" => {}
                _ => return Some(unknown()),
            }
        }
        if !is_route || !self.is_open_app() {
            return Some(unknown());
        }
        let arguments = call.map_or(&[][..], |call| call.arguments());
        let name = written(arguments.first());
        let pipes = arguments.get(usize::from(name.is_some())..).unwrap_or_default();
        let has_pipe = !pipes.is_empty() || self.project.index().calls("useGlobalPipes").next().is_some();
        if !pipes.iter().all(|&pipe| self.is_validation_pipe(pipe)) || self.is_described(parameter, has_pipe) {
            return Some(unknown());
        }
        let owner =
            owner("the route", method.name().filter(|name| name.kind() == Kind::Identifier).map(|name| name.text()));
        let mut keys: Vec<&'static str> = Vec::new();
        let what = match source.name() {
            "Query" => {
                keys.push("query");
                What::Anything
            }
            "Body" => {
                keys.push("body");
                What::Anything
            }
            "Param" => {
                keys.push("params");
                What::Anything
            }
            "Headers" => {
                keys.push("headers");
                if name.is_some() { What::Text } else { What::Headers }
            }
            "Req" | "Request" if arguments.is_empty() => What::NestRequest,
            _ => return Some(unknown()),
        };
        keys.extend(name);
        Some(input(what, owner, keys, parameter))
    }

    /// Whether nothing that applies to the whole app of Nest can change a request.
    fn is_open_app(&mut self) -> bool {
        let project = self.project;
        let index = project.index();
        let is_provided = ["APP_PIPE", "APP_GUARD", "APP_INTERCEPTOR"].iter().any(|name| index.is_replaceable(name));
        let is_guarded = ["useGlobalGuards", "useGlobalInterceptors", "forRoutes"]
            .iter()
            .any(|name| index.calls(name).next().is_some());
        if is_provided || is_guarded {
            return false;
        }
        let pipes = index.calls("useGlobalPipes").flat_map(|call| call.arguments());
        for &pipe in pipes {
            if !self.spend(1) || !self.is_validation_pipe(pipe) {
                return false;
            }
        }
        for call in index.calls("use") {
            let maker = inside(call).and_then(|callee| self.within(self.anywhere(), |tracer| tracer.thing(callee)));
            if matches!(maker, Some(Thing::Made { export, .. }) if export.module == "@nestjs/core") {
                return false;
            }
        }
        true
    }

    /// Whether `pipe` is the pipe of Nest that looks only at the types and the decorators of classes.
    fn is_validation_pipe(&mut self, pipe: P<Node>) -> bool {
        let export = match self.within(self.anywhere(), |tracer| tracer.thing(pipe)) {
            Some(Thing::Export(export)) => export,
            Some(Thing::Made { export, members, .. }) if members.is_empty() => export,
            _ => return false,
        };
        export.is(NEST, "ValidationPipe")
    }

    /// Whether a pipe of Nest can act on the type of a parameter: a class, whose decorators can say what is allowed, or
    /// a number, which the pipe can make of any text.
    fn is_described(&mut self, parameter: P<Node>, has_pipe: bool) -> bool {
        let converted = TypeFlags::NumberLike | TypeFlags::BooleanLike | TypeFlags::BigIntLike;
        let is_converted = parameter
            .name()
            .is_some_and(|name| self.context.checker.get_type_at_location(name).flags().intersects(converted));
        if is_converted && has_pipe {
            return true;
        }
        let Some(written) = parameter.type_node() else { return false };
        if written.kind() != Kind::TypeReference {
            return false;
        }
        let name = written.as_type_reference_node().type_name;
        self.declaration(name).is_some_and(|(_, declaration)| {
            tsrs_ast::is_class_like(declaration)
                && (is_library(self.context, declaration)
                    || tsrs_ast::get_class_extends_heritage_element(declaration).is_some()
                    || declaration.members().iter().any(|&member| tsrs_ast::has_decorators(member)))
        })
    }

    /// Whether `callee` is a method of the language or of Node.js, or one of a value without a type.
    pub(super) fn is_method_of_platform(&mut self, callee: P<Node>) -> bool {
        let Some(name) = callee.name().filter(|_| callee.kind() == Kind::PropertyAccessExpression) else {
            return false;
        };
        self.context
            .checker
            .get_symbol_at_location_exported(name)
            .is_none_or(|symbol| crate::promises::is_from_platform(symbol, self.context.program))
    }
}

/// The call that `value` is written in as an argument, and its position.
pub(super) fn handed_to(value: P<Node>) -> Option<(P<Node>, usize)> {
    let mut node = value;
    while let Some(parent) = node.parent().filter(|&parent| bare(parent) == value) {
        node = parent;
    }
    let call = node.parent().filter(|call| matches!(call.kind(), Kind::CallExpression | Kind::NewExpression))?;
    let at = call.arguments().iter().position(|&argument| argument == node)?;
    Some((call, at))
}

/// What `node:http` passes to a function that handles requests.
fn http(index: usize, call: P<Node>) -> Value {
    if index == 0 { input(What::HttpRequest, "the HTTP request", Vec::new(), call) } else { unknown() }
}

/// Whether something was made by `express()` or `express.Router()`.
pub(super) fn is_express(export: &Export) -> bool {
    export.module == "express" && export.has_major(4..=5) && matches!(export.name(), "default" | "Router")
}

/// Whether `one` is run before `other` as far as is known: in another file it may be.
fn is_earlier(one: P<Node>, other: P<Node>) -> bool {
    tsrs_ast::get_source_file_of_node(one) != tsrs_ast::get_source_file_of_node(other)
        || one.pos().source_offset() < other.pos().source_offset()
}

/// Whether an object that is written out has no property `name`.
fn lacks(options: P<Node>, name: &str) -> bool {
    let options = core(options);
    options.kind() == Kind::ObjectLiteralExpression
        && options.properties().iter().all(|property| {
            property.name().is_some_and(|own| own.kind() != Kind::ComputedPropertyName && own.text() != name)
        })
}
