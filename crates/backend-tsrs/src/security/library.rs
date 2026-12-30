//! Finds out what a name stands for: a function of a library, an object that a library made, or something of the project.
//!
//! The answer comes from the code that makes or imports the thing and never from its type. A parameter of type
//! `McpServer` is a server only if somebody passes one.

use std::rc::Rc;

use tsrs_ast::{Kind, ModifierFlags, Node, SourceFile, Symbol, SymbolFlags};
use tsrs_core::P;

use super::checks::is_inside;
use super::project::last_name;
use super::trace::{
    ANY_KEY, Argument, Fields, Patches, Scope, Tracer, argument, core, is_access, is_library, key, returned,
};
use super::{MAX_CALLS, inside};
use crate::behavior::{bare, below};

/// Something that a library exports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Export {
    /// The package, or the module of Node.js without `node:`.
    pub(super) module: &'static str,
    /// The first number of the version. None for Node.js.
    pub(super) major: Option<u32>,
    /// The names that lead to it. Empty for the module as a whole.
    pub(super) names: Vec<&'static str>,
}

impl Export {
    pub(super) fn is(&self, module: &str, name: &str) -> bool {
        self.module == module && self.names == [name]
    }

    /// The last of the names, or `default` for the module as a whole: `require("express")` is what it exports.
    pub(super) fn name(&self) -> &'static str {
        self.names.last().copied().unwrap_or("default")
    }

    pub(super) fn has_major(&self, versions: std::ops::RangeInclusive<u32>) -> bool {
        self.major.is_some_and(|major| versions.contains(&major))
    }
}

/// What a name or an expression stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Thing {
    Export(Export),
    /// What a function or a class of a library gives, and the members that lead to a part of it.
    Made {
        export: Export,
        by: P<Node>,
        members: Vec<&'static str>,
    },
    /// A function of the project.
    Function(P<Node>),
    /// A class of the project.
    Class(P<Node>),
    /// An object of a class of the project.
    Instance(P<Node>),
    /// All that a file of the project exports, by the name that it is imported as.
    Module,
    /// Any other expression.
    Other(P<Node>, Scope),
}

impl Tracer<'_, '_> {
    pub(super) fn thing(&mut self, value: P<Node>) -> Option<Thing> {
        let value = core(value);
        let scope = self.unwanted();
        if let Some(known) = self.things.get(&(value, scope)) {
            let known = known.clone();
            self.spend(1);
            return known;
        }
        // While it is looked up it is not known, so that a circle ends.
        self.things.insert((value, scope), None);
        let found = self.within(scope, |tracer| tracer.nested(|tracer| tracer.find(value))).flatten();
        self.things.insert((value, scope), found.clone());
        found
    }

    fn find(&mut self, value: P<Node>) -> Option<Thing> {
        match value.kind() {
            Kind::Identifier => self.named(value),
            Kind::PropertyAccessExpression | Kind::ElementAccessExpression => {
                let object = inside(value)?;
                match self.thing(object)? {
                    Thing::Module => {
                        let (_, declaration) = self.declaration(value.name()?)?;
                        self.thing_of(declaration)
                    }
                    // Such as a pattern, whose `exec` runs no command. There is no need to look for what else uses it.
                    Thing::Other(other, _) if other.kind() != Kind::ObjectLiteralExpression => None,
                    holder => {
                        let name = key(value);
                        // Somebody may have put another function in its place.
                        if self.is_replaced(object, name) {
                            return None;
                        }
                        self.part(holder, name)
                    }
                }
            }
            Kind::ThisKeyword => {
                let holder = tsrs_ast::get_this_container(value, false, false);
                holder.parent().filter(|&class| tsrs_ast::is_class_like(class)).map(Thing::Instance)
            }
            Kind::ArrowFunction | Kind::FunctionExpression => Some(Thing::Function(value)),
            Kind::ClassExpression => Some(Thing::Class(value)),
            Kind::NewExpression => match self.thing(inside(value)?)? {
                Thing::Export(export) => Some(Thing::Made { export, by: value, members: Vec::new() }),
                Thing::Class(class) => Some(Thing::Instance(class)),
                _ => None,
            },
            Kind::CallExpression => self.found_by_call(value),
            _ => Some(Thing::Other(value, self.scope)),
        }
    }

    /// What a call gives, if it is certain from the code.
    fn found_by_call(&mut self, call: P<Node>) -> Option<Thing> {
        let callee = core(inside(call)?);
        let is_import = callee.kind() == Kind::ImportKeyword;
        if is_import || self.is_require(callee) {
            let module = call.arguments().first().copied().filter(|&name| tsrs_ast::is_string_literal_like(name))?;
            return self.module(module);
        }
        match self.thing(callee) {
            // `createRequire(import.meta.url)("node:https")`.
            Some(Thing::Made { export, by, members }) if export.is("module", "createRequire") && members.is_empty() => {
                let module =
                    call.arguments().first().copied().filter(|&name| tsrs_ast::is_string_literal_like(name))?;
                let found = self.module(module)?;
                // From another place, the same name can lead to another package, but never to another module of Node.js.
                let is_node = matches!(&found, Thing::Export(export) if export.major.is_none());
                (is_node || by.arguments().first().is_some_and(|&place| is_this_file(core(place)))).then_some(found)
            }
            Some(Thing::Export(export)) => {
                if export.is("util", "promisify") {
                    return self.thing(*call.arguments().first()?);
                }
                Some(Thing::Made { export, by: call, members: Vec::new() })
            }
            Some(Thing::Function(function)) => {
                let values = returned(function);
                let [value] = values[..] else { return Some(Thing::Other(call, self.scope)) };
                let Some(scope) = self.entering(function, call) else { return Some(Thing::Other(call, self.scope)) };
                match self.within(scope, |tracer| tracer.thing(value)) {
                    None | Some(Thing::Other(..)) => Some(Thing::Other(call, self.scope)),
                    known => known,
                }
            }
            _ => Some(Thing::Other(call, self.scope)),
        }
    }

    /// Whether `callee` is the `require` that Node.js gives to a file, and not a function that the project calls so.
    fn is_require(&mut self, callee: P<Node>) -> bool {
        if callee.kind() != Kind::Identifier || callee.text() != "require" {
            return false;
        }
        // Without the types of Node.js nothing declares it. In JavaScript, the compiler then has a symbol for it that is
        // used only if the name is not declared anywhere.
        let is_own = |symbol: P<Symbol>| symbol.name() == "require" && symbol.declarations().is_empty();
        let is_known = self.is_global(callee, "require") || self.symbol(callee).is_some_and(is_own);
        is_known && !self.is_require_replaced(callee)
    }

    /// What the variable, function, class or import `name` stands for.
    fn named(&mut self, name: P<Node>) -> Option<Thing> {
        let symbol = self.symbol(name)?;
        if symbol.flags().intersects(SymbolFlags::Alias) {
            let import = symbol.declarations().first().copied()?;
            if matches!(import.kind(), Kind::VariableDeclaration | Kind::BindingElement) {
                // A second declaration can give it another value.
                return if symbol.declarations().len() == 1 { self.required(import, name) } else { None };
            }
            return self.imported(import, name);
        }
        let declaration = symbol
            .declarations()
            .iter()
            .copied()
            .find(|declaration| declaration.kind() == Kind::FunctionDeclaration && declaration.body().is_some())
            .or_else(|| symbol.value_declaration())?;
        self.thing_of(declaration)
    }

    /// What `const name = require("library")` or `const { name } = require("library")` gives in JavaScript, where the
    /// compiler takes both for an import. Only libraries: what another file of the project exports is not followed.
    fn required(&mut self, declaration: P<Node>, name: P<Node>) -> Option<Thing> {
        let variable = match declaration.kind() {
            Kind::BindingElement => declaration.parent()?.parent()?,
            _ => declaration,
        };
        // The name is known in the whole function, also outside of the block that a `const` or `let` is for.
        let is_visible = !tsrs_ast::is_block_or_catch_scoped(variable)
            || tsrs_ast::get_enclosing_block_scope_container(variable).is_some_and(|block| is_inside(name, block));
        let is_library = is_visible && matches!(self.thing(variable.initializer()?), Some(Thing::Export(_)));
        if is_library { self.thing_of(declaration) } else { None }
    }

    /// What an import gives.
    fn imported(&mut self, import: P<Node>, name: P<Node>) -> Option<Thing> {
        let (module, part) = match import.kind() {
            Kind::ImportEqualsDeclaration => {
                let reference = import.as_import_equals_declaration().module_reference;
                let module = inside(reference).filter(|_| reference.kind() == Kind::ExternalModuleReference)?;
                (module, None)
            }
            Kind::NamespaceImport => (specifier_of(import)?, None),
            Kind::ImportClause => (specifier_of(import)?, Some("default")),
            Kind::ImportSpecifier => (specifier_of(import)?, Some(import.property_name_or_name()?.text())),
            _ => return None,
        };
        match self.module(module)? {
            Thing::Module => {
                if part.is_none() {
                    return Some(Thing::Module);
                }
                // What the file exports can come from a library itself.
                let symbol = self.symbol(name)?;
                let target = self.context.checker.get_aliased_symbol(symbol);
                let declaration = target.value_declaration().or_else(|| target.declarations().first().copied())?;
                if is_library(self.context, declaration) {
                    return self.declared_in_library(declaration, target.name());
                }
                self.within(self.anywhere(), |tracer| tracer.thing_of(declaration))
            }
            holder => match part {
                Some(part) => self.part(holder, part),
                None => Some(holder),
            },
        }
    }

    /// The module that `specifier` loads.
    fn module(&mut self, specifier: P<Node>) -> Option<Thing> {
        let file = tsrs_ast::get_source_file_of_node(specifier)?;
        let written = specifier.text();
        let resolved = self.context.program.get_resolved_module_from_module_specifier(file, specifier);
        let found = resolved.map_or("", |module| module.resolved_file_name);
        if found.is_empty() || found.contains("/node_modules/") {
            // Node.js itself, which is described and not resolved. It goes before a package of the same name.
            let module = written.strip_prefix("node:").unwrap_or(written);
            let is_builtin = matches!(
                module,
                "child_process" | "http" | "https" | "module" | "util" | "path" | "url" | "querystring" | "process"
            );
            if is_builtin || found.is_empty() {
                return is_builtin.then(|| Thing::Export(Export { module, major: None, names: Vec::new() }));
            }
        }
        let Some((module, major)) = self.packages.library(found, self.context.program) else {
            return (!found.contains("/node_modules/")).then_some(Thing::Module);
        };
        if is_only_named_like_node(module) {
            return None;
        }
        Some(Thing::Export(Export { module, major: Some(major), names: Vec::new() }))
    }

    /// For something that a file of the project exports again.
    fn declared_in_library(&mut self, declaration: P<Node>, name: &'static str) -> Option<Thing> {
        let mut outer = declaration.parent();
        while let Some(node) = outer.filter(|_| self.spend(1)) {
            if node.kind() == Kind::ModuleDeclaration
                && let Some(module) = node.name().filter(|name| name.kind() == Kind::StringLiteral)
            {
                let module = module.text().strip_prefix("node:").unwrap_or(module.text());
                return Some(Thing::Export(Export { module, major: None, names: vec![name] }));
            }
            outer = node.parent();
        }
        let file = tsrs_ast::get_source_file_of_node(declaration)?;
        let library = self.packages.library(file.get().file_name(), self.context.program);
        let (module, major) = library.filter(|&(module, _)| !is_only_named_like_node(module))?;
        Some(Thing::Export(Export { module, major: Some(major), names: vec![name] }))
    }

    /// What a declaration of the project stands for.
    fn thing_of(&mut self, declaration: P<Node>) -> Option<Thing> {
        if is_library(self.context, declaration) {
            return None;
        }
        match declaration.kind() {
            Kind::FunctionDeclaration | Kind::MethodDeclaration => {
                declaration.body().map(|_| Thing::Function(declaration))
            }
            Kind::ClassDeclaration => Some(Thing::Class(declaration)),
            Kind::ExportAssignment => self.thing(inside(declaration)?),
            Kind::VariableDeclaration => {
                let value = self.only_value(declaration)?;
                self.thing(value)
            }
            Kind::BindingElement => {
                let pattern = declaration.parent().filter(|one| one.kind() == Kind::ObjectBindingPattern)?;
                if declaration.initializer().is_some() || declaration.as_binding_element().dot_dot_dot_token().is_some()
                {
                    return None;
                }
                let name = declaration.property_name_or_name().filter(|name| name.kind() == Kind::Identifier)?;
                let outer = pattern.parent()?;
                if !tsrs_ast::is_part_of_parameter_declaration(declaration) && !self.keeps_its_value(declaration) {
                    return None;
                }
                let holder = self.thing_of(outer)?;
                self.part(holder, name.text())
            }
            Kind::Parameter => self.passed(declaration),
            Kind::PropertyAssignment => self.thing(declaration.initializer()?),
            _ => None,
        }
    }

    /// The only value that a variable ever gets.
    fn only_value(&mut self, variable: P<Node>) -> Option<P<Node>> {
        let name = variable.name()?;
        // For `let { name } = value`, each name has to keep its value by itself.
        if tsrs_ast::is_var_const(variable) || name.kind() != Kind::Identifier {
            return variable.initializer();
        }
        // The variable itself. For `let name = require("library")` in JavaScript, its declaration is the library.
        let symbol = self.symbol(name)?;
        if self.is_declared_again(variable) {
            return None;
        }
        self.uses(symbol, variable).only_value(variable.initializer())
    }

    /// Whether nothing else is assigned to the variable of `declaration`, which has a value.
    fn keeps_its_value(&mut self, declaration: P<Node>) -> bool {
        let Some(name) = declaration.name().filter(|name| name.kind() == Kind::Identifier) else { return true };
        if tsrs_ast::is_var_const(declaration) {
            return true;
        }
        let Some(symbol) = self.symbol(name) else { return false };
        !self.is_declared_again(declaration) && self.uses(symbol, declaration).is_constant()
    }

    /// Whether a second `var` in the same function declares the name again, and so can give it another value.
    fn is_declared_again(&mut self, declaration: P<Node>) -> bool {
        let Some(own) = declaration.name().filter(|_| !tsrs_ast::is_block_or_catch_scoped(declaration)) else {
            return false;
        };
        let Some(file) = tsrs_ast::get_source_file_of_node(declaration) else { return false };
        let home = self.unit(declaration);
        let names = self.names_in(file);
        names.get(own.text()).any(|name| {
            name != own
                && name.text() == own.text()
                && name.parent().is_some_and(|other| {
                    matches!(other.kind(), Kind::VariableDeclaration | Kind::BindingElement)
                        && other.name() == Some(name)
                        && !tsrs_ast::is_block_or_catch_scoped(other)
                        && self.unit(other) == home
                })
        })
    }

    /// What callers pass for a parameter. One of them is enough: the code then runs with it.
    fn passed(&mut self, parameter: P<Node>) -> Option<Thing> {
        let function = parameter.parent()?;
        let index = function.parameters().iter().position(|&one| one == parameter)?;
        if let Some((call, scope)) = self.frame_of(function) {
            let Argument::Written(value) = argument(call, index) else { return None };
            return self.within(scope, |tracer| tracer.thing(value));
        }
        if self.scope.calls >= MAX_CALLS {
            return None;
        }
        let scope = self.one_call_out();
        for &call in self.callers(function).iter() {
            if !self.spend(1) {
                return None;
            }
            let Argument::Written(value) = argument(call, index) else { continue };
            let found = self.within(scope, |tracer| tracer.thing(value));
            if found.is_some() {
                return found;
            }
        }
        self.injected(parameter, function)
    }

    /// The object that Nest passes to a constructor. It is made from the class that the type names, unless the project
    /// provides something else for it.
    fn injected(&mut self, parameter: P<Node>, constructor: P<Node>) -> Option<Thing> {
        let is_nest = |tracer: &mut Self, class: P<Node>, names: &[&str]| {
            class.decorators().into_iter().any(|decorator| {
                tracer
                    .decorator(decorator)
                    .is_some_and(|(export, _)| export.module == "@nestjs/common" && names.contains(&export.name()))
            })
        };
        let class = constructor.parent().filter(|_| constructor.kind() == Kind::Constructor)?;
        if !is_nest(self, class, &["Controller", "Injectable"]) {
            return None;
        }
        let written = parameter.type_node().filter(|written| written.kind() == Kind::TypeReference)?;
        let name = written.as_type_reference_node().type_name;
        let (_, service) = self.declaration(name)?;
        // `@Inject(Service) service: Service` says the same twice. Any other decorator can bring something else.
        match parameter.decorators()[..] {
            [] => {}
            [decorator] => {
                let (export, call) = self.decorator(decorator)?;
                let token = call?.arguments().first().copied()?;
                let is_same = export.is("@nestjs/common", "Inject")
                    && token.kind() == Kind::Identifier
                    && self.declaration(token).is_some_and(|(_, token)| token == service);
                if !is_same {
                    return None;
                }
            }
            _ => return None,
        }
        let is_own = service.kind() == Kind::ClassDeclaration && !is_library(self.context, service);
        let is_plain = is_own
            && is_nest(self, service, &["Injectable"])
            && service.name().is_some_and(|name| !self.project.index().is_replaceable(name.text()));
        is_plain.then_some(Thing::Instance(service))
    }

    /// The library function that a decorator calls, and its call.
    pub(super) fn decorator(&mut self, decorator: P<Node>) -> Option<(Export, Option<P<Node>>)> {
        let value = bare(inside(decorator)?);
        let (name, call) =
            if value.kind() == Kind::CallExpression { (inside(value)?, Some(value)) } else { (value, None) };
        match self.within(self.anywhere(), |tracer| tracer.thing(name))? {
            Thing::Export(export) => Some((export, call)),
            _ => None,
        }
    }

    /// What `name` is in `holder`.
    pub(super) fn part(&mut self, holder: Thing, name: &'static str) -> Option<Thing> {
        match holder {
            Thing::Export(mut export) => {
                // The default export of a module of Node.js is the module.
                if !(export.major.is_none() && name == "default" && export.names.is_empty()) {
                    export.names.push(name);
                }
                Some(Thing::Export(export))
            }
            Thing::Made { export, by, mut members } => {
                members.push(name);
                Some(Thing::Made { export, by, members })
            }
            Thing::Instance(class) => self.field(class, name),
            Thing::Other(value, scope) if value.kind() == Kind::ObjectLiteralExpression => {
                let variable = value.parent().filter(|parent| parent.kind() == Kind::VariableDeclaration);
                if variable.and_then(|variable| variable.name()).is_some_and(|own| self.is_replaced(own, name)) {
                    return None;
                }
                let property = value.properties().iter().rev().copied().find(|property| {
                    property.name().is_some_and(|own| own.kind() != Kind::ComputedPropertyName && own.text() == name)
                })?;
                self.within(scope, |tracer| match property.kind() {
                    Kind::PropertyAssignment => tracer.thing(property.initializer()?),
                    Kind::ShorthandPropertyAssignment => tracer.named(property.name()?),
                    Kind::MethodDeclaration => Some(Thing::Function(property)),
                    _ => None,
                })
            }
            _ => None,
        }
    }

    /// What the code of `class` assigns to the fields of `this`.
    fn assigned_in(&mut self, class: P<Node>) -> Fields {
        if let Some(known) = self.assigned.get(&class) {
            return Rc::clone(known);
        }
        let (mut nodes, mut assigned) = (0_usize, Vec::new());
        below(class, &mut |node| {
            nodes = nodes.saturating_add(1);
            if node.kind() == Kind::BinaryExpression {
                let assignment = node.as_binary_expression();
                let target = bare(assignment.left);
                let is_this =
                    is_access(target) && inside(target).is_some_and(|object| bare(object).kind() == Kind::ThisKeyword);
                if is_this && tsrs_ast::is_assignment_operator(assignment.operator_token.kind()) {
                    assigned.push((key(target), assignment.right()));
                }
            }
            true
        });
        self.spend(nodes.checked_div(16).unwrap_or(nodes));
        let assigned = Rc::new(assigned);
        self.assigned.insert(class, Rc::clone(&assigned));
        assigned
    }

    /// The field or method `name` of an object of `class`, if only one place gives it a value.
    fn field(&mut self, class: P<Node>, name: &'static str) -> Option<Thing> {
        let mut values = Vec::new();
        for &member in class.members() {
            self.spend(1);
            match member.kind() {
                Kind::Constructor => {
                    let own = member.parameters().iter().copied().find(|&parameter| {
                        tsrs_ast::has_syntactic_modifier(parameter, ModifierFlags::ParameterPropertyModifier)
                            && parameter.name().is_some_and(|one| one.kind() == Kind::Identifier && one.text() == name)
                    });
                    values.extend(own);
                }
                _ if member.name().is_none_or(|one| one.kind() == Kind::ComputedPropertyName || one.text() != name) => {
                }
                Kind::MethodDeclaration if member.body().is_some() => values.push(member),
                Kind::PropertyDeclaration => values.extend(member.initializer()),
                Kind::GetAccessor | Kind::SetAccessor => return None,
                _ => {}
            }
        }
        let assigned = self.assigned_in(class);
        values.extend(assigned.iter().filter(|(field, _)| *field == name).map(|&(_, value)| value));
        match values[..] {
            [] => {
                let base = inside(tsrs_ast::get_class_extends_heritage_element(class)?)?;
                match self.within(self.anywhere(), |tracer| tracer.thing(base))? {
                    Thing::Class(base) if base != class => self.nested(|tracer| tracer.field(base, name)).flatten(),
                    Thing::Export(export) => Some(Thing::Made { export, by: class, members: vec![name] }),
                    _ => None,
                }
            }
            [value] if value.kind() == Kind::MethodDeclaration => {
                // An object of a class that extends this one can have another method.
                let class = class.name()?.text();
                (!self.project.index().is_replaceable(class)).then_some(Thing::Function(value))
            }
            [value] if value.kind() == Kind::Parameter => self.passed(value),
            [value] => {
                // The value is written in a method or a constructor, whose parameters come from its own callers.
                self.within(self.anywhere(), |tracer| tracer.thing(value))
            }
            _ => None,
        }
    }

    /// Whether the code assigns to `name` in the module or the object that `object` stands for.
    fn is_replaced(&mut self, object: P<Node>, name: &str) -> bool {
        let object = core(object);
        let Some((symbol, _)) = Some(object)
            .filter(|object| object.kind() == Kind::Identifier)
            .and_then(|object| self.symbol(object))
            .and_then(|symbol| Some((symbol, symbol.declarations().first().copied()?)))
        else {
            return false;
        };
        let Some(declaration) = symbol.declarations().first().copied() else { return false };
        self.uses(symbol, declaration).fields.iter().any(|(field, _)| field.keys.first() == Some(&name))
    }

    /// Whether the file puts another function in the place of the one that `operation` calls, by an assignment or with
    /// `Object.assign`, also under another name of the module. Asked only before something is reported. What another
    /// file does is not looked at: nobody knows whether it runs first, and it must not hide what is wrong here.
    pub(super) fn is_patched(&mut self, operation: P<Node>) -> bool {
        let Some(callee) = inside(operation).map(core) else { return false };
        let Some(Thing::Export(export)) = self.thing(callee) else { return false };
        let Some((&own, path)) = export.names.split_last() else { return false };
        let Some(file) = tsrs_ast::get_source_file_of_node(operation) else { return false };
        // What was taken out of the module before stays what it was.
        let taken = Some(callee).filter(|callee| callee.kind() == Kind::Identifier).and_then(|name| {
            let place = self.symbol(name)?.declarations().first().copied()?;
            match place.kind() {
                Kind::ImportSpecifier => Some(file.as_node()),
                Kind::VariableDeclaration if place.initializer().is_none() => None,
                Kind::VariableDeclaration | Kind::BindingElement => {
                    Some(place).filter(|&place| self.unit(place).is_some_and(|unit| unit.kind() == Kind::SourceFile))
                }
                _ => None,
            }
        });
        self.patches(file).iter().any(|&(object, name)| {
            name.is_none_or(|name| name == own)
                && taken.is_none_or(|taken| object.pos().source_offset() < taken.pos().source_offset())
                && matches!(self.thing(object), Some(Thing::Export(holder)) if holder.module == export.module && holder.names == path)
        })
    }

    /// The objects in which a file replaces something, and its name. None if it can be anything, as with `Object.assign`.
    /// `object[name] = value` proves nothing: it can also put the function back.
    fn patches(&mut self, file: P<SourceFile>) -> Patches {
        if let Some(known) = self.patched.get(&file) {
            return Rc::clone(known);
        }
        let (mut nodes, mut found, mut calls) = (0_usize, Vec::new(), Vec::new());
        below(file.as_node(), &mut |node| {
            nodes = nodes.saturating_add(1);
            if node.kind() == Kind::BinaryExpression {
                let assignment = node.as_binary_expression();
                let target = bare(assignment.left);
                let is_written = is_access(target) && key(target) != ANY_KEY;
                if is_written && tsrs_ast::is_assignment_operator(assignment.operator_token.kind()) {
                    found.extend(inside(target).map(|object| (object, Some(key(target)))));
                }
            } else if node.kind() == Kind::CallExpression
                && let Some(callee) = inside(node).map(core).filter(|&callee| is_access(callee))
                && let Some(&object) = node.arguments().first()
            {
                let name = node.arguments().get(1).filter(|&&name| tsrs_ast::is_string_literal_like(name));
                match key(callee) {
                    "assign" | "defineProperties" => calls.push((callee, object, None)),
                    "defineProperty" | "set" => calls.push((callee, object, name.map(|name| name.text()))),
                    _ => {}
                }
            }
            true
        });
        self.spend(nodes.checked_div(16).unwrap_or(nodes));
        for (callee, object, name) in calls {
            let is_known = inside(callee)
                .map(core)
                .is_some_and(|owner| self.is_global(owner, "Object") || self.is_global(owner, "Reflect"));
            if is_known {
                found.push((object, name));
            }
        }
        let found = Rc::new(found);
        self.patched.insert(file, Rc::clone(&found));
        found
    }

    /// All calls of a function in the project that are certain, in the order of the source.
    pub(super) fn callers(&mut self, function: P<Node>) -> Rc<Vec<P<Node>>> {
        if let Some(known) = self.callers.get(&function) {
            return Rc::clone(known);
        }
        // While they are looked for there are none, so that a circle ends.
        self.callers.insert(function, Rc::default());
        let is_constructor = function.kind() == Kind::Constructor;
        let mut found = Vec::new();
        for name in self.names_of(function) {
            let index = self.project.index();
            for call in index.calls(name) {
                if !self.spend(1) {
                    break;
                }
                let Some(callee) = inside(call) else { continue };
                if is_constructor != (call.kind() == Kind::NewExpression) || last_name(callee).is_none() {
                    continue;
                }
                let is_it = match self.within(Scope::default(), |tracer| tracer.thing(callee)) {
                    Some(Thing::Function(other)) => other == function,
                    Some(Thing::Class(class)) => is_constructor && function.parent() == Some(class),
                    _ => false,
                };
                if is_it && !found.contains(&call) {
                    found.push(call);
                }
            }
        }
        let found = Rc::new(found);
        self.callers.insert(function, Rc::clone(&found));
        found
    }

    /// The names under which a function can be used, its own first.
    pub(super) fn names_of(&mut self, function: P<Node>) -> Vec<&'static str> {
        let holder = match function.kind() {
            Kind::Constructor => function.parent(),
            Kind::ArrowFunction | Kind::FunctionExpression => {
                let mut outer = function.parent();
                while let Some(node) = outer.filter(|&node| bare(node) == function) {
                    outer = node.parent();
                }
                outer
            }
            _ => Some(function),
        };
        let Some(holder) = holder else { return Vec::new() };
        let is_named = matches!(
            holder.kind(),
            Kind::FunctionDeclaration
                | Kind::MethodDeclaration
                | Kind::VariableDeclaration
                | Kind::PropertyDeclaration
                | Kind::PropertyAssignment
                | Kind::ClassDeclaration
        );
        let own =
            holder.name().filter(|name| is_named && matches!(name.kind(), Kind::Identifier | Kind::PrivateIdentifier));
        let mut names: Vec<&'static str> = own.map(|name| name.text()).into_iter().collect();
        let index = self.project.index();
        let is_default =
            holder.kind() == Kind::ExportAssignment || tsrs_ast::has_syntactic_modifier(holder, ModifierFlags::Default);
        for name in names.clone().into_iter().chain(is_default.then_some("default")) {
            names.extend(index.aliases(name));
        }
        let mut seen = std::collections::HashSet::new();
        names.retain(|&name| seen.insert(name));
        names
    }

    /// Whether `node` is in the function `outer`, at any depth.
    pub(super) fn is_in(&mut self, node: P<Node>, outer: P<Node>) -> bool {
        let mut here = self.unit(node);
        while let Some(function) = here.filter(|_| self.spend(1)) {
            if function == outer {
                return true;
            }
            here = if function.kind() == Kind::SourceFile { None } else { self.unit(function) };
        }
        false
    }
}

/// `import.meta.url`, `__filename` or `__dirname`.
fn is_this_file(place: P<Node>) -> bool {
    match place.kind() {
        Kind::PropertyAccessExpression => key(place) == "url" && inside(place).is_some_and(tsrs_ast::is_import_meta),
        Kind::Identifier => matches!(place.text(), "__filename" | "__dirname"),
        _ => false,
    }
}

/// Whether an installed package has the name of a module of Node.js that starts commands or connects. `child_process/`
/// loads such a package, and `child_process` never does.
fn is_only_named_like_node(package: &str) -> bool {
    matches!(package, "child_process" | "http" | "https" | "module" | "process")
}

/// The name of the module in the import that `part` belongs to.
fn specifier_of(part: P<Node>) -> Option<P<Node>> {
    let mut node = part;
    while node.kind() != Kind::ImportDeclaration {
        node = node.parent()?;
    }
    node.module_specifier()
}
