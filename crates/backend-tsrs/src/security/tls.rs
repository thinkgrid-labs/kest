//! SEC002: connections that accept any certificate.
//!
//! The setting counts only where a connection gets it. An object with `rejectUnauthorized: false` that no known function
//! receives says nothing, and neither does its type. What each library does with the setting was tried at run time.

use kest_core::{FindingKind, Role};
use tsrs_ast::{Kind, Node};
use tsrs_checker::{Type, TypeFlags};
use tsrs_core::P;

use super::checks::is_inside;
use super::fields::Field;
use super::library::{Export, Thing};
use super::project::{SETTING, VARIABLE};
use super::trace::{Argument, Definition, Scope, Tracer, argument, core, is_access, is_taken, key};
use super::{Cause, Danger, MAX_CALLS, inside};
use crate::behavior::{bare, below};

/// What an object says about a setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Found {
    /// Nothing.
    Absent,
    /// It is turned off here.
    Off(P<Node>),
    /// It is set to something else, or it is not known to what.
    Other,
}

/// Where a function of a library takes the setting from.
struct Receiver {
    /// The arguments that can hold it. A later one goes first.
    arguments: &'static [usize],
    /// The name of the object that holds it, if it is not in the argument itself.
    within: Option<&'static str>,
}

/// The function that `export` is, if it is known what it does with the setting.
fn receiver(export: &Export, is_new: bool) -> Option<Receiver> {
    let known = |arguments, within| Some(Receiver { arguments, within });
    match (export.module, export.name(), is_new) {
        ("https", "request" | "get", false) => known(&[1, 0], None),
        ("https", "Agent", true) => known(&[0], None),
        ("undici", "Agent", true) if export.has_major(5..=8) => known(&[0], Some("connect")),
        ("undici", "Client" | "Pool", true) if export.has_major(5..=8) => known(&[1], Some("connect")),
        ("pg", "Client" | "Pool", true) if export.has_major(8..=8) => known(&[0], Some("ssl")),
        ("ioredis", "default" | "Redis", true) if export.has_major(5..=6) => known(&[2, 1, 0], Some("tls")),
        ("ws", "default" | "WebSocket", true) if export.has_major(8..=8) => known(&[2, 1], None),
        ("nodemailer", "createTransport", false) if export.has_major(6..=11) => known(&[0], Some("tls")),
        _ => None,
    }
}

impl Tracer<'_, '_> {
    /// Looks at one call, `new` or assignment.
    pub(super) fn unverified(&mut self, node: P<Node>) -> Option<Danger> {
        if node.kind() == Kind::BinaryExpression {
            return self.variable_is_set(node);
        }
        let is_new = node.kind() == Kind::NewExpression;
        let callee = core(inside(node)?);
        let Some(Thing::Export(export)) = self.thing(callee) else { return None };
        let receiver = receiver(&export, is_new)?;
        let mut off = None;
        for &index in receiver.arguments {
            let Argument::Written(options) = argument(node, index) else { continue };
            let options = core(options);
            // `https.request(options)` with an agent of its own uses the settings of the agent.
            if !is_new && export.module == "https" && self.setting(options, &["agent"]) == Found::Other {
                return None;
            }
            if export.module == "pg" && self.names_tls(options) {
                return None;
            }
            let found = match receiver.within {
                Some(within) => self.setting(options, &[within, SETTING]),
                None => self.setting(options, &[SETTING]),
            };
            match found {
                Found::Absent => {}
                Found::Off(place) => {
                    off = Some(place);
                    break;
                }
                Found::Other => return None,
            }
        }
        let off = off?;
        if export.module == "nodemailer" && (self.only_writes_mail(node) || self.opens_no_connection(node, off)) {
            return None;
        }
        if self.is_unused(node) || self.checks_certificate(node) || self.is_spent() {
            return None;
        }
        let name = if export.names.is_empty() || export.name() == "default" {
            export.module.to_owned()
        } else {
            format!("{}.{}", export.module, export.name())
        };
        let message = format!("`{name}` accepts any certificate, because `{SETTING}` is `false`");
        Some(Danger {
            kind: FindingKind::UnverifiedTls,
            place: node,
            message,
            related: vec![(Role::TurnedOffHere, off)],
            causes: vec![Cause { what: name, place: off }],
        })
    }

    /// Whether `createTransport` certainly makes a transport that hands the mail back and never connects. It asks for `url`
    /// and `pool` first, and both connect. The same in versions 6 to 11, whose code was read and tried.
    fn only_writes_mail(&mut self, call: P<Node>) -> bool {
        let Argument::Written(options) = argument(call, 0) else { return false };
        let mut options = core(options);
        if options.kind() == Kind::Identifier {
            let Some((symbol, declaration)) = self.declaration(options) else { return false };
            let uses = self.uses(symbol, declaration);
            // Whoever else gets the object could change it.
            let is_ours =
                uses.is_constant() && uses.is_unchanged() && uses.reads.len() == 1 && !is_exported(declaration);
            let Some(value) = declaration.initializer().filter(|_| is_ours) else { return false };
            options = core(value);
        }
        if options.kind() != Kind::ObjectLiteralExpression {
            return false;
        }
        let mut is_written = false;
        for &property in options.properties() {
            let name = property.name().filter(|name| name.kind() != Kind::ComputedPropertyName);
            match name.map(|name| name.text()) {
                None | Some("url" | "pool") => return false,
                Some("jsonTransport" | "streamTransport") => {
                    let value = Some(property).filter(|one| one.kind() == Kind::PropertyAssignment);
                    if value
                        .and_then(|one| one.initializer())
                        .is_none_or(|value| core(value).kind() != Kind::TrueKeyword)
                    {
                        return false;
                    }
                    is_written = true;
                }
                Some(_) => {}
            }
        }
        is_written
    }

    /// The same for what is put together in the file: options from constants and assignments, and a transport of its own,
    /// which is an object with a function `send`. Everything that could read the settings again counts against it, so the
    /// program may do nothing with the result but send mail.
    fn opens_no_connection(&mut self, call: P<Node>, off: P<Node>) -> bool {
        let Argument::Written(options) = argument(call, 0) else { return false };
        if !self.only_sends(call) {
            return false;
        }
        let options = self.returned_object(options);
        match self.field_of(options, "send") {
            Field::Is(send) => self.is_closed_transport(send, off),
            Field::Absent => {
                let only_writes = self.field_of(options, "jsonTransport").is_true()
                    || self.field_of(options, "streamTransport").is_true();
                only_writes && self.field_of(options, "url").is_absent() && self.field_of(options, "pool").is_absent()
            }
            Field::Unknown => false,
        }
    }

    /// The object that `value` is, if it is a call of a function that only this call uses, and that returns in one place.
    fn returned_object(&mut self, value: P<Node>) -> P<Node> {
        let call = core(value);
        let callee = inside(call).map(core).filter(|_| call.kind() == Kind::CallExpression);
        let Some(callee) = callee.filter(|callee| callee.kind() == Kind::Identifier) else { return value };
        let Some(Thing::Function(function, _)) = self.thing(callee) else { return value };
        let Some((symbol, declaration)) = self.declaration(callee) else { return value };
        let uses = self.uses(symbol, declaration);
        match super::trace::returned(function)[..] {
            [object] if uses.reads.len() == 1 && uses.is_constant() && !is_exported(declaration) => object,
            _ => value,
        }
    }

    /// Whether the program does nothing with the transport that `call` makes but to call `sendMail`, `verify` and `close`.
    /// It gives back its options and its parts to everybody else.
    fn only_sends(&mut self, call: P<Node>) -> bool {
        if is_sending(call) {
            return true;
        }
        let Some(variable) = call.parent().filter(|one| one.kind() == Kind::VariableDeclaration) else { return false };
        let name = variable.name().filter(|name| name.kind() == Kind::Identifier && !is_exported(variable));
        let Some((symbol, declaration)) = name.and_then(|name| self.declaration(name)) else { return false };
        let uses = self.uses(symbol, declaration);
        uses.is_constant()
            && uses.is_unchanged()
            && uses.reads.iter().all(|read| read.keys.is_empty() && is_sending(read.whole))
    }

    /// Whether `send` is the function of a transport whose settings nothing can read: they are written in the same object,
    /// and no function in it gets hold of that.
    fn is_closed_transport(&mut self, send: P<Node>, off: P<Node>) -> bool {
        let property = match send.kind() {
            Kind::MethodDeclaration => Some(send),
            Kind::FunctionExpression | Kind::ArrowFunction => send.parent(),
            _ => None,
        };
        let transport = property.and_then(|property| property.parent());
        let Some(transport) = transport.filter(|one| one.kind() == Kind::ObjectLiteralExpression) else {
            return false;
        };
        let mut is_closed = is_inside(off, transport);
        below(transport, &mut |node| {
            is_closed &= match node.kind() {
                Kind::ThisKeyword | Kind::SuperKeyword => false,
                Kind::Identifier => node.text() != "arguments",
                _ => true,
            };
            is_closed
        });
        // nodemailer gives `send` a mail whose `mailer.transporter` is the object.
        let Some(&mail) = send.parameters().first().filter(|_| is_closed) else { return is_closed };
        let is_plain = mail.initializer().is_none()
            && mail.as_parameter_declaration().dot_dot_dot_token().is_none()
            && mail.name().is_some_and(|name| name.kind() == Kind::Identifier);
        let Some((symbol, declaration)) = mail.name().filter(|_| is_plain).and_then(|name| self.declaration(name))
        else {
            return false;
        };
        let uses = self.uses(symbol, declaration);
        uses.is_constant()
            && uses.is_unchanged()
            && uses.reads.iter().all(|read| matches!(read.keys.first(), Some(&("message" | "data"))))
    }

    /// `process.env.NODE_TLS_REJECT_UNAUTHORIZED = "0"`.
    fn variable_is_set(&mut self, assignment: P<Node>) -> Option<Danger> {
        let target = bare(assignment.as_binary_expression().left);
        if !self.is_variable(target) || !self.is_zero(assignment.as_binary_expression().right()) {
            return None;
        }
        if self.is_undone_at_once(assignment) || self.is_spent() {
            return None;
        }
        let message = format!(
            "`{VARIABLE}` is set to `0`, so TLS connections of this process accept any certificate unless they say otherwise"
        );
        Some(Danger {
            kind: FindingKind::UnverifiedTls,
            place: assignment,
            message,
            related: Vec::new(),
            causes: vec![Cause { what: VARIABLE.to_owned(), place: assignment }],
        })
    }

    /// Whether `target` is the variable in the environment of this process.
    fn is_variable(&mut self, target: P<Node>) -> bool {
        if !is_access(target) || key(target) != VARIABLE {
            return false;
        }
        let Some(environment) = inside(target).map(core) else { return false };
        if is_access(environment) && key(environment) == "env" {
            let Some(process) = inside(environment).map(core) else { return false };
            if self.is_global(process, "process") {
                return true;
            }
            let is_of_global = is_access(process)
                && key(process) == "process"
                && inside(process)
                    .map(core)
                    .is_some_and(|object| self.is_global(object, "globalThis") || self.is_global(object, "global"));
            if is_of_global {
                return true;
            }
        }
        match self.thing(environment) {
            Some(Thing::Export(export)) => export.is("process", "env"),
            Some(Thing::Other(value, _)) if value != environment => {
                is_access(value)
                    && key(value) == "env"
                    && inside(value).map(core).is_some_and(|process| self.is_global(process, "process"))
            }
            _ => false,
        }
    }

    /// `"0"`, or `0`, which becomes the same. One way is enough.
    fn is_zero(&mut self, value: P<Node>) -> bool {
        let value = core(value);
        match value.kind() {
            Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral | Kind::NumericLiteral => value.text() == "0",
            Kind::ConditionalExpression => {
                let choice = value.as_conditional_expression();
                self.nested(|tracer| tracer.is_zero(choice.when_true) || tracer.is_zero(choice.when_false))
                    .unwrap_or(false)
            }
            Kind::Identifier => self.fixed_text(value) == Some("0"),
            _ => false,
        }
    }

    /// Whether the variable gets another value before anything else can run.
    fn is_undone_at_once(&mut self, assignment: P<Node>) -> bool {
        let Some(statement) = assignment.parent().filter(|parent| parent.kind() == Kind::ExpressionStatement) else {
            return false;
        };
        let Some(block) = statement.parent().filter(|block| matches!(block.kind(), Kind::Block | Kind::SourceFile))
        else {
            return false;
        };
        for &next in block.statements().iter().skip_while(|&&one| one != statement).skip(1) {
            if !self.spend(1) {
                return false;
            }
            if let Some(value) = inside(next).filter(|_| next.kind() == Kind::ExpressionStatement) {
                let value = bare(value);
                let is_deleted = value.kind() == Kind::DeleteExpression
                    && inside(value).is_some_and(|target| self.is_variable(bare(target)));
                // Also by another `"0"`, which is then the one to report.
                let is_replaced = value.kind() == Kind::BinaryExpression && {
                    let other = value.as_binary_expression();
                    other.operator_token.kind() == Kind::EqualsToken
                        && self.is_variable(bare(other.left))
                        && tsrs_ast::is_string_literal_like(core(other.right()))
                };
                if is_deleted || is_replaced {
                    return true;
                }
            }
            let mut runs = false;
            below(next, &mut |node| {
                runs |= matches!(
                    node.kind(),
                    Kind::CallExpression | Kind::NewExpression | Kind::AwaitExpression | Kind::TaggedTemplateExpression
                );
                !runs
            });
            if runs {
                return false;
            }
        }
        false
    }

    /// What `options` say about the setting that `path` leads to.
    fn setting(&mut self, options: P<Node>, path: &[&'static str]) -> Found {
        self.nested(|tracer| tracer.setting_within(options, path)).unwrap_or(Found::Other)
    }

    fn setting_within(&mut self, options: P<Node>, path: &[&'static str]) -> Found {
        let options = core(options);
        let Some((&first, rest)) = path.split_first() else { return self.is_off(options) };
        if self.is_narrowed_to_text(options) {
            return Found::Absent;
        }
        match options.kind() {
            Kind::ObjectLiteralExpression => {
                for &property in options.properties().iter().rev() {
                    if property.kind() == Kind::SpreadAssignment {
                        let Some(source) = inside(property) else { return Found::Other };
                        match self.setting(source, path) {
                            Found::Absent => continue,
                            found => return found,
                        }
                    }
                    let Some(name) = property.name() else { return Found::Other };
                    if name.kind() == Kind::ComputedPropertyName {
                        return Found::Other;
                    }
                    if name.text() != first {
                        continue;
                    }
                    return match property.kind() {
                        Kind::PropertyAssignment => {
                            property.initializer().map_or(Found::Other, |value| self.setting(value, rest))
                        }
                        Kind::ShorthandPropertyAssignment => self.setting(name, rest),
                        _ => Found::Other,
                    };
                }
                Found::Absent
            }
            Kind::ConditionalExpression => {
                let choice = options.as_conditional_expression();
                either(self.setting(choice.when_true, path), self.setting(choice.when_false, path))
            }
            Kind::BinaryExpression => {
                let operation = options.as_binary_expression();
                match operation.operator_token.kind() {
                    Kind::BarBarToken | Kind::QuestionQuestionToken => {
                        either(self.setting(operation.left, path), self.setting(operation.right(), path))
                    }
                    // `...(isLocal && { rejectUnauthorized: false })`.
                    Kind::AmpersandAmpersandToken => self.setting(operation.right(), path),
                    _ => Found::Other,
                }
            }
            Kind::StringLiteral
            | Kind::NoSubstitutionTemplateLiteral
            | Kind::TemplateExpression
            | Kind::NumericLiteral
            | Kind::ArrayLiteralExpression
            | Kind::ArrowFunction
            | Kind::FunctionExpression
            | Kind::TrueKeyword
            | Kind::FalseKeyword
            | Kind::NullKeyword => Found::Absent,
            Kind::Identifier => self.setting_of_variable(options, path),
            Kind::CallExpression if self.is_freeze(options) => {
                options.arguments().first().map_or(Found::Other, |&object| self.setting(object, path))
            }
            Kind::NewExpression => {
                let is_address = inside(options).is_some_and(|class| self.is_global(core(class), "URL"));
                if is_address { Found::Absent } else { Found::Other }
            }
            _ => match self.thing(options) {
                Some(Thing::Other(value, scope)) if value != options => {
                    self.within(scope, |tracer| tracer.setting(value, path))
                }
                Some(Thing::Other(call, _)) if call.kind() == Kind::CallExpression => {
                    self.setting_of_result(call, path)
                }
                _ => Found::Other,
            },
        }
    }

    /// Whether a test before `value` leaves only a text here, as in `typeof options === "string" ? new Redis(options) : …`.
    /// A type that is only written down is no such test: the declared type then says the same.
    fn is_narrowed_to_text(&mut self, value: P<Node>) -> bool {
        let name = match value.kind() {
            Kind::Identifier => Some(value),
            Kind::PropertyAccessExpression => value.name(),
            _ => None,
        };
        let is_text = |kind: P<Type>| kind.flags().intersects(TypeFlags::StringLike);
        let Some(name) = name.filter(|_| is_text(self.context.checker.get_type_at_location(value))) else {
            return false;
        };
        let symbol = self.context.checker.get_symbol_at_location_exported(name);
        symbol.is_some_and(|symbol| !is_text(self.context.checker.get_type_of_symbol(symbol)))
    }

    /// `Object.freeze(options)`, which gives back what it gets.
    fn is_freeze(&mut self, call: P<Node>) -> bool {
        let callee = inside(call).map(core).filter(|&callee| is_access(callee) && key(callee) == "freeze");
        callee.and_then(inside).map(core).is_some_and(|object| self.is_global(object, "Object"))
    }

    /// What a function of the project returns.
    fn setting_of_result(&mut self, call: P<Node>, path: &[&'static str]) -> Found {
        let Some(Thing::Function(function, _)) = inside(call).and_then(|callee| self.thing(callee)) else {
            return Found::Other;
        };
        let Some(scope) = self.entering(function, call) else { return Found::Other };
        let mut all = None;
        for value in super::trace::returned(function) {
            let found = self.within(scope, |tracer| tracer.setting(value, path));
            all = Some(all.map_or(found, |all| either(all, found)));
        }
        all.unwrap_or(Found::Other)
    }

    fn setting_of_variable(&mut self, name: P<Node>, path: &[&'static str]) -> Found {
        if name.text() == "undefined" {
            return Found::Absent;
        }
        let Some((symbol, declaration)) = self.declaration(name) else { return Found::Other };
        if matches!(self.thing(name), Some(Thing::Function(..))) {
            // A callback.
            return Found::Absent;
        }
        let is_here = tsrs_ast::get_source_file_of_node(declaration) == tsrs_ast::get_source_file_of_node(name);
        let uses = self.uses(symbol, declaration);
        if is_here && self.is_changed_later(name, path, &uses, declaration) {
            return Found::Other;
        }
        if is_here {
            // The last assignment to the field before this place decides, as far as it certainly runs.
            for (field, value) in uses.fields.iter().rev() {
                let is_related = field.keys.iter().zip(path).all(|(one, other)| one == other);
                if !is_related || !self.is_before(field.name, name, None) {
                    continue;
                }
                let rest = path.get(field.keys.len()..).unwrap_or_default();
                return match value {
                    Some(value) if field.keys.len() <= path.len() => self.setting(*value, rest),
                    _ => Found::Other,
                };
            }
        }
        if !is_here {
            let value = Some(declaration).filter(|one| one.kind() == Kind::VariableDeclaration);
            let value = value.and_then(|variable| uses.only_value(variable.initializer()));
            return value
                .map_or(Found::Other, |value| self.within(self.anywhere(), |tracer| tracer.setting(value, path)));
        }
        let mut all = None;
        for definition in self.definitions(name, &uses, declaration) {
            if !self.spend(1) {
                return Found::Other;
            }
            let mut found = match definition {
                Definition::Declaration => self.setting_of_declaration(declaration, path),
                Definition::Write(_) => match uses.written(definition) {
                    Some(value) => self.setting(value, path),
                    None => Found::Other,
                },
            };
            // Code that asks for the setting first may refuse to connect without the check.
            if matches!(found, Found::Off(_)) && self.is_tested(name, path, definition, &uses, declaration) {
                found = Found::Other;
            }
            all = Some(all.map_or(found, |all| either(all, found)));
        }
        all.unwrap_or(Found::Other)
    }

    /// What a declaration in the same file gives to its variable.
    fn setting_of_declaration(&mut self, declaration: P<Node>, path: &[&'static str]) -> Found {
        self.nested(|tracer| match declaration.kind() {
            Kind::VariableDeclaration => {
                let is_looped = declaration.parent().and_then(|list| list.parent()).is_some_and(|statement| {
                    matches!(statement.kind(), Kind::ForOfStatement | Kind::ForInStatement | Kind::TryStatement)
                });
                let other = if is_looped { Found::Other } else { Found::Absent };
                declaration.initializer().map_or(other, |value| tracer.setting(value, path))
            }
            Kind::Parameter => tracer.setting_of_parameter(declaration, path),
            Kind::BindingElement => tracer.setting_of_element(declaration, path),
            _ => Found::Other,
        })
        .unwrap_or(Found::Other)
    }

    /// The same for `name` in `const { name = value, ...rest } = object`.
    fn setting_of_element(&mut self, element: P<Node>, path: &[&'static str]) -> Found {
        let Some(pattern) = element.parent().filter(|pattern| pattern.kind() == Kind::ObjectBindingPattern) else {
            return Found::Other;
        };
        let Some(holder) = pattern.parent() else { return Found::Other };
        if element.as_binding_element().dot_dot_dot_token().is_some() {
            let is_left_out = path.first().is_none_or(|first| is_taken(pattern, first));
            return if is_left_out { Found::Absent } else { self.setting_of_declaration(holder, path) };
        }
        let key = element.property_name_or_name().filter(|name| name.kind() != Kind::ComputedPropertyName);
        let Some(key) = key else { return Found::Other };
        let mut full = vec![key.text()];
        full.extend(path);
        match (self.setting_of_declaration(holder, &full), element.initializer()) {
            (Found::Absent, Some(default)) => self.setting(default, path),
            (found, _) => found,
        }
    }

    /// What the callers pass. One that turns the setting off is enough.
    fn setting_of_parameter(&mut self, parameter: P<Node>, path: &[&'static str]) -> Found {
        let Some(function) = parameter.parent() else { return Found::Other };
        let Some(index) = function.parameters().iter().position(|&one| one == parameter) else { return Found::Other };
        if let Some((call, scope)) = self.frame_of(function) {
            return match argument(call, index) {
                Argument::Written(value) => self.within(scope, |tracer| tracer.setting(value, path)),
                Argument::Missing => parameter.initializer().map_or(Found::Absent, |value| self.setting(value, path)),
                Argument::Unclear => Found::Other,
            };
        }
        if self.scope.calls >= MAX_CALLS {
            return Found::Other;
        }
        let scope: Scope = self.one_call_out();
        let mut all = None;
        for &call in self.callers(function).iter() {
            if !self.spend(1) {
                return Found::Other;
            }
            let found = match argument(call, index) {
                Argument::Written(value) => self.within(scope, |tracer| tracer.setting(value, path)),
                Argument::Missing => parameter.initializer().map_or(Found::Absent, |value| self.setting(value, path)),
                Argument::Unclear => Found::Other,
            };
            all = Some(all.map_or(found, |all| either(all, found)));
        }
        all.unwrap_or(Found::Other)
    }

    fn is_off(&mut self, value: P<Node>) -> Found {
        match value.kind() {
            Kind::FalseKeyword => Found::Off(value),
            Kind::Identifier if value.text() == "undefined" => Found::Absent,
            Kind::ConditionalExpression => {
                let choice = value.as_conditional_expression();
                either(self.setting(choice.when_true, &[]), self.setting(choice.when_false, &[]))
            }
            Kind::Identifier => self.setting_of_variable(value, &[]),
            Kind::PropertyAccessExpression => match self.thing(value) {
                Some(Thing::Other(inner, scope)) if inner != value => {
                    self.within(scope, |tracer| tracer.setting(inner, &[]))
                }
                _ => Found::Other,
            },
            _ => Found::Other,
        }
    }

    /// Whether the connection string that is written out decides about TLS itself, as new versions of `pg` let it.
    fn names_tls(&mut self, options: P<Node>) -> bool {
        let value = match self.thing(options) {
            Some(Thing::Other(value, _)) => core(value),
            _ => return false,
        };
        if value.kind() != Kind::ObjectLiteralExpression {
            return false;
        }
        let own = value.properties().iter().find(|property| {
            property.name().is_some_and(|name| name.kind() == Kind::Identifier && name.text() == "connectionString")
        });
        let Some(address) = own.filter(|own| own.kind() == Kind::PropertyAssignment).and_then(|own| own.initializer())
        else {
            return false;
        };
        let address = core(address);
        if address.kind() == Kind::TemplateExpression {
            let template = address.as_template_expression();
            return template
                .template_spans()
                .nodes()
                .iter()
                .any(|span| span.as_template_span().literal().text().contains("ssl"));
        }
        self.fixed_text(address).is_some_and(|text| text.contains("ssl"))
    }

    /// Whether what `made` gives is put into a variable that nothing uses.
    fn is_unused(&mut self, made: P<Node>) -> bool {
        if made.kind() != Kind::NewExpression {
            return false;
        }
        let mut node = made;
        while let Some(parent) = node.parent().filter(|&parent| bare(parent) == made) {
            node = parent;
        }
        let Some(parent) = node.parent() else { return false };
        if parent.kind() != Kind::VariableDeclaration
            || parent.name().is_none_or(|name| name.kind() != Kind::Identifier)
        {
            return false;
        }
        let Some((symbol, _)) = parent.name().and_then(|name| self.declaration(name)) else { return false };
        let uses = self.uses(symbol, parent);
        !is_exported(parent) && uses.is_unused()
    }

    /// Whether the code around a connection reads the certificate, and so can check it by itself.
    fn checks_certificate(&mut self, connection: P<Node>) -> bool {
        let mut outer = self.unit(connection);
        while let Some(function) = outer.filter(|function| function.kind() != Kind::SourceFile) {
            let next = self.unit(function);
            if next.is_none_or(|next| next.kind() == Kind::SourceFile) {
                break;
            }
            outer = next;
        }
        let Some(outer) = outer else { return false };
        if let Some(&known) = self.checking.get(&outer) {
            return known;
        }
        let (mut nodes, mut reads) = (0_usize, Vec::new());
        below(outer, &mut |node| {
            nodes = nodes.saturating_add(1);
            let name = node.name().filter(|_| node.kind() == Kind::PropertyAccessExpression);
            reads.extend(name.filter(|name| {
                matches!(
                    name.text(),
                    "getPeerCertificate" | "getPeerX509Certificate" | "authorized" | "authorizationError"
                )
            }));
            true
        });
        self.spend(nodes.checked_div(16).unwrap_or(nodes));
        let checks = reads.into_iter().any(|name| {
            self.context
                .checker
                .get_symbol_at_location_exported(name)
                .is_some_and(|symbol| crate::promises::is_from_platform(symbol, self.context.program))
        });
        self.checking.insert(outer, checks);
        checks
    }
}

/// Whether `transport` is only there for a call such as `transport.sendMail(mail)`.
fn is_sending(transport: P<Node>) -> bool {
    let method = transport.parent().filter(|&method| is_access(method) && inside(method) == Some(transport));
    let call = method.filter(|&method| matches!(key(method), "sendMail" | "verify" | "close"));
    call.and_then(|method| method.parent().filter(|call| inside(*call) == Some(method)))
        .is_some_and(|call| call.kind() == Kind::CallExpression)
}

/// Whether the statement that declares `variable` also exports it.
pub(super) fn is_exported(variable: P<Node>) -> bool {
    let statement = variable.parent().and_then(|list| list.parent());
    statement.is_some_and(|statement| tsrs_ast::has_syntactic_modifier(statement, tsrs_ast::ModifierFlags::Export))
}

/// What two ways say together: one that turns the setting off is enough.
fn either(first: Found, second: Found) -> Found {
    match (first, second) {
        (Found::Off(_), _) | (Found::Absent, Found::Absent) => first,
        (_, Found::Off(_)) => second,
        _ => Found::Other,
    }
}
