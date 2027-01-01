//! Finds out which functions of installed packages return the promises that a finding is about.
//!
//! This only names functions, and the options they are called with. Whether one of them may be left alone is decided by
//! the policy. Where anything is unclear the answer is "unknown", and the finding stands.
//!
//! Two things are never taken on trust. A type does not show who made a value: any object can be declared as a type of
//! the library, so a value is followed back to the call or `new` that made it. And a type does not show what an object
//! holds, so options count only where they are written out in the call. Both look at the code as it is written, a few
//! steps deep; there is no analysis of what values flow where.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

use kest_core::LibraryFunction;
use tsrs_ast::{Kind, Node, Symbol, SymbolFlags};
use tsrs_checker::{ObjectFlags, SignatureKind, Type, TypeFlags};
use tsrs_compiler::Program;
use tsrs_core::P;
use tsrs_core::json::{self, Value};
use tsrs_lint::protocol::Diagnostic;
use tsrs_lint::rule::{RuleContext, trim_node_range};
use tsrs_lint::utils;

use crate::gaps;
use crate::session::is_installed;

const NODE_MODULES: &str = "/node_modules/";

/// How many names, members and calls a value is followed through to find out what made it. Real code needs about five.
const MAX_STEPS: u8 = 16;

/// An installed package.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Package {
    name: String,
    version: String,
}

/// The packages looked up so far, by directory. Absent if a directory holds no package under its own name. Copies share
/// what they know: the answer is the same whoever asks first.
#[derive(Clone, Default)]
pub(crate) struct Packages(Arc<Mutex<BTreeMap<String, Option<Package>>>>);

impl Packages {
    /// The functions that return every promise `diagnostic` is about, which was reported while a rule visited `node`.
    /// Empty if one of the promises comes from anywhere else, or if the finding is about more than a promise nobody
    /// waits for.
    pub(crate) fn origin(
        &mut self,
        diagnostic: &Diagnostic,
        node: P<Node>,
        context: &mut RuleContext<'_>,
    ) -> Vec<LibraryFunction> {
        let mut found = BTreeSet::new();
        let all = if context.rule_name == "no-floating-promises" {
            gaps::discarded(node).is_some_and(|value| self.discarded(value, context, &mut found))
        } else if diagnostic.message.id.starts_with("voidReturn") {
            callback(diagnostic, node, context).is_some_and(|callback| self.returned(callback, context, &mut found))
        } else {
            // Such as a promise as a condition, which is a mistake whoever returned it.
            false
        };
        if all { found.into_iter().collect() } else { Vec::new() }
    }

    /// The functions that return every promise lost when nobody looks at what `callback` returns. Empty if one of them is
    /// unknown.
    pub(crate) fn origin_of_callback(
        &mut self,
        callback: P<Node>,
        context: &mut RuleContext<'_>,
    ) -> Vec<LibraryFunction> {
        let mut found = BTreeSet::new();
        if self.returned(callback, context, &mut found) { found.into_iter().collect() } else { Vec::new() }
    }

    /// The functions that return every promise lost when `value` is discarded. Empty if one of them is unknown.
    pub(crate) fn origin_of_value(&mut self, value: P<Node>, context: &mut RuleContext<'_>) -> Vec<LibraryFunction> {
        let mut found = BTreeSet::new();
        if self.discarded(value, context, &mut found) { found.into_iter().collect() } else { Vec::new() }
    }

    /// Adds the functions whose promises get lost when `value` is discarded. False if one of them is unknown.
    fn discarded(
        &mut self,
        value: P<Node>,
        context: &mut RuleContext<'_>,
        found: &mut BTreeSet<LibraryFunction>,
    ) -> bool {
        let value = tsrs_ast::skip_parentheses(value);
        // Both sides, although the rule reports the first: accepting that one must not hide the other.
        let parts = match value.kind() {
            Kind::VoidExpression => value.expression().map(|inner| (inner, None)),
            Kind::ConditionalExpression => {
                let condition = value.as_conditional_expression();
                Some((condition.when_true, Some(condition.when_false)))
            }
            Kind::BinaryExpression
                if tsrs_ast::is_comma_expression(value)
                    || tsrs_ast::is_logical_or_coalescing_binary_expression(value) =>
            {
                let binary = value.as_binary_expression();
                Some((binary.left, Some(binary.right())))
            }
            _ => None,
        };
        if let Some((first, second)) = parts {
            return self.discarded(first, context, found)
                && second.is_none_or(|second| self.discarded(second, context, found));
        }
        let value_type = context.checker.get_type_at_location(value);
        if !can_hold_promise(value, value_type, context) {
            return true;
        }
        if value.kind() != Kind::CallExpression {
            return false;
        }
        let Some(options) = options(value, context) else { return false };
        let function = self.function(value.as_call_expression().expression, context);
        function.map(|function| found.insert(LibraryFunction { options, ..function })).is_some()
    }

    /// Adds the functions whose promises get lost when nobody looks at what `callback` returns. False if one of them
    /// is unknown, or if the callback does more than return them.
    fn returned(
        &mut self,
        callback: P<Node>,
        context: &mut RuleContext<'_>,
        found: &mut BTreeSet<LibraryFunction>,
    ) -> bool {
        let callback = tsrs_ast::skip_parentheses(callback);
        if callback.kind() != Kind::ArrowFunction {
            // Whoever calls it chooses the arguments, so it must not take any.
            return takes_nothing(callback, context)
                && self.function(callback, context).map(|function| found.insert(function)).is_some();
        }
        // An `async` function makes a promise of its own, which also fails when anything else in it does.
        match callback.body() {
            Some(body) if body.kind() != Kind::Block && !tsrs_ast::is_async_function(callback) => {
                self.discarded(body, context, found)
            }
            _ => false,
        }
    }

    /// The installed function that `value` is.
    fn function(&mut self, value: P<Node>, context: &mut RuleContext<'_>) -> Option<LibraryFunction> {
        let value = tsrs_ast::skip_parentheses(value);
        let symbol = symbol_of(value, context)?;
        let value_type = context.checker.get_type_at_location(value);
        let declared = match self.declared(symbol, context.program) {
            Some(function) => function,
            None => self.obtained(symbol, value_type, context)?,
        };
        if !self.is_made_by_package(value, MAX_STEPS, context) {
            return None;
        }
        // A type can take the name of a member from a package and give it another function.
        self.is_implemented_by_package(value_type, context).then_some(declared)
    }

    /// For a local constant: the installed function it holds. It must come straight out of an object, as in
    /// `const { refetch } = useQuery()`, or out of a function of the package that declares its type, as in
    /// `const navigate = useNavigate()`.
    ///
    /// The type alone is not enough: any function can be assigned to a variable of type `NavigateFunction`, or passed
    /// through a generic function that returns what it was given.
    fn obtained(
        &mut self,
        constant: P<Symbol>,
        constant_type: P<Type>,
        context: &mut RuleContext<'_>,
    ) -> Option<LibraryFunction> {
        let declaration = constant.value_declaration()?;
        if !tsrs_ast::is_var_const(declaration) {
            return None;
        }
        match declaration.kind() {
            Kind::BindingElement => {
                let (property, _) = taken_out(declaration, context)?;
                self.declared(property, context.program)
            }
            Kind::VariableDeclaration => {
                let call = tsrs_ast::skip_parentheses(declaration.initializer()?);
                if call.kind() != Kind::CallExpression {
                    return None;
                }
                let callee = tsrs_ast::skip_parentheses(call.as_call_expression().expression);
                let source = symbol_of(callee, context).and_then(|callee| self.declared(callee, context.program))?;
                let named = name_of(constant_type)?;
                let callee_type = context.checker.get_type_at_location(callee);
                for &signature in context.checker.get_signatures_of_type(callee_type, SignatureKind::Call) {
                    if name_of(context.checker.get_return_type_of_signature(signature)) != Some(named) {
                        return None;
                    }
                }
                self.declared(named, context.program)
                    .filter(|named| (&named.package, &named.version) == (&source.package, &source.version))
            }
            _ => None,
        }
    }

    /// The name and package of `symbol`. None if any part of it is declared elsewhere: the project can add to the
    /// types of a package, and a union can have the same member from several places.
    fn declared(&mut self, symbol: P<Symbol>, program: &'static Program) -> Option<LibraryFunction> {
        let mut all = symbol.declarations().iter().map(|&declaration| {
            let Package { name: package, version } = self.package(declaration, program)?;
            Some(LibraryFunction { package, version, function: qualified_name(declaration)?, options: Vec::new() })
        });
        let first = all.next()??;
        all.all(|other| other.as_ref() == Some(&first)).then_some(first)
    }

    /// Whether `value` comes out of an installed package, judged by the code that makes it and never by its type. It
    /// does if it is exported by the package, or the result of a call or `new` of something that is, also through
    /// constants, members and simple functions of the project.
    fn is_made_by_package(&mut self, value: P<Node>, steps: u8, context: &mut RuleContext<'_>) -> bool {
        let Some(steps) = steps.checked_sub(1) else { return false };
        let value = tsrs_ast::skip_parentheses(value);
        match value.kind() {
            Kind::Identifier | Kind::PropertyAccessExpression => {
                let Some(symbol) = symbol_of(value, context) else { return false };
                if !self.is_in_package(symbol, context.program) {
                    return self.is_constant_from_package(symbol, steps, context);
                }
                value.kind() == Kind::Identifier
                    || (is_own_member(symbol, context)
                        && value.expression().is_some_and(|object| self.is_made_by_package(object, steps, context)))
            }
            Kind::NewExpression => value.expression().is_some_and(|class| {
                let class = tsrs_ast::skip_parentheses(class);
                let declaration = symbol_of(class, context).and_then(|symbol| symbol.value_declaration());
                declaration.is_some_and(|declaration| declaration.kind() == Kind::ClassDeclaration)
                    && self.is_made_by_package(class, steps, context)
            }),
            Kind::CallExpression => {
                let callee = tsrs_ast::skip_parentheses(value.as_call_expression().expression);
                if self.is_made_by_package(callee, steps, context) {
                    return returns_its_own(callee, context) && !could_return_argument(value, context);
                }
                symbol_of(callee, context)
                    .and_then(returned_by_project)
                    .is_some_and(|returned| self.is_made_by_package(returned, steps, context))
            }
            _ => false,
        }
    }

    /// The same for the value that a constant of the project holds. Anything but a `const` could be replaced.
    fn is_constant_from_package(&mut self, constant: P<Symbol>, steps: u8, context: &mut RuleContext<'_>) -> bool {
        let Some(declaration) = constant.value_declaration().filter(|&it| tsrs_ast::is_var_const(it)) else {
            return false;
        };
        match declaration.kind() {
            Kind::VariableDeclaration => {
                declaration.initializer().is_some_and(|value| self.is_made_by_package(value, steps, context))
            }
            Kind::BindingElement => taken_out(declaration, context).is_some_and(|(property, object)| {
                self.is_in_package(property, context.program)
                    && is_own_member(property, context)
                    && self.is_made_by_package(object, steps, context)
            }),
            _ => false,
        }
    }

    /// Whether every declaration of `symbol` is in an installed package.
    fn is_in_package(&mut self, symbol: P<Symbol>, program: &'static Program) -> bool {
        let declarations = symbol.declarations();
        !declarations.is_empty() && declarations.iter().all(|&one| self.package(one, program).is_some())
    }

    /// Whether everything that can be called through a value of type `function` is declared in installed packages.
    fn is_implemented_by_package(&mut self, function: P<Type>, context: &mut RuleContext<'_>) -> bool {
        let function = context.checker.get_apparent_type(function);
        let mut any = false;
        for &part in utils::union_type_parts(&function) {
            for &signature in context.checker.get_signatures_of_type(part, SignatureKind::Call) {
                any = true;
                let declaration = signature.declaration();
                if declaration.and_then(|declaration| self.package(declaration, context.program)).is_none() {
                    return false;
                }
            }
        }
        any
    }

    /// The installed package that `declaration` is in.
    fn package(&mut self, declaration: P<Node>, program: &'static Program) -> Option<Package> {
        let file = tsrs_ast::get_source_file_of_node(declaration).filter(|&file| is_installed(program, file))?;
        let (directory, name) = package_directory(file.file_name())?;
        self.package_at(directory, name, program)
    }

    /// The package called `name` in `directory`.
    fn package_at(&self, directory: &str, name: &str, program: &'static Program) -> Option<Package> {
        // Nothing can fail while the lock is held, so what is in it is complete.
        if let Some(known) = self.0.lock().unwrap_or_else(PoisonError::into_inner).get(directory) {
            return known.clone();
        }
        let manifest = program.host().fs().read_file(&format!("{directory}/package.json"));
        let package = manifest.and_then(|manifest| read_manifest(&manifest)).filter(|package| package.name == name);
        let mut known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        known.insert(directory.to_owned(), package.clone());
        package
    }

    /// The name and the major version of the package that runs where `file` is used. For a file of `@types`, that is the
    /// package it describes.
    pub(crate) fn library(&mut self, file: &'static str, program: &'static Program) -> Option<(&'static str, u32)> {
        let (directory, name) = package_directory(file)?;
        let major = |package: &Package| package.version.split('.').next()?.parse().ok();
        let described = name.strip_prefix("@types/");
        if let Some(described) = described
            && let Some(folder) = directory.strip_suffix(name)
            && let Some(package) = self.package_at(&format!("{folder}{described}"), described, program)
        {
            return Some((described, major(&package)?));
        }
        // Types have the major version of what they describe.
        let package = self.package_at(directory, name, program)?;
        Some((described.unwrap_or(name), major(&package)?))
    }
}

/// For `const { name } = object`: the property and the object. None for anything less direct, such as a default value,
/// which could be any function.
fn taken_out(element: P<Node>, context: &mut RuleContext<'_>) -> Option<(P<Symbol>, P<Node>)> {
    let pattern = element.parent().filter(|pattern| pattern.kind() == Kind::ObjectBindingPattern)?;
    let variable = pattern.parent().filter(|parent| parent.kind() == Kind::VariableDeclaration)?;
    if element.as_binding_element().dot_dot_dot_token().is_some() || element.initializer().is_some() {
        return None;
    }
    let name = element.property_name_or_name().filter(|name| name.kind() == Kind::Identifier)?;
    let object = context.checker.get_type_at_location(pattern);
    let property = context.checker.get_property_of_type(object, name.text())?;
    Some((property, variable.initializer()?))
}

/// What a function of the project always returns: its only expression, or the only `return` after nothing but variables.
fn returned_by_project(function: P<Symbol>) -> Option<P<Node>> {
    let &[declaration] = function.declarations() else { return None };
    let function = match declaration.kind() {
        Kind::FunctionDeclaration => declaration,
        Kind::VariableDeclaration if tsrs_ast::is_var_const(declaration) => {
            let value = tsrs_ast::skip_parentheses(declaration.initializer()?);
            Some(value).filter(|value| matches!(value.kind(), Kind::ArrowFunction | Kind::FunctionExpression))?
        }
        _ => return None,
    };
    let body = function.body()?;
    if body.kind() != Kind::Block {
        return Some(body);
    }
    let (last, before) = body.statements().split_last()?;
    let is_simple = before.iter().all(|statement| statement.kind() == Kind::VariableStatement);
    last.expression().filter(|_| is_simple && last.kind() == Kind::ReturnStatement)
}

/// Whether every signature of `function`, which is declared in a package, returns something of the package's own.
fn returns_its_own(function: P<Node>, context: &mut RuleContext<'_>) -> bool {
    let function = context.checker.get_type_at_location(function);
    let signatures = context.checker.get_signatures_of_type(function, SignatureKind::Call);
    !signatures.is_empty()
        && signatures.iter().all(|signature| signature.declaration().is_some_and(|one| is_own_type(one, context)))
}

/// Whether `call` could return what it was given. React Query's `useQueryClient(client)` does.
fn could_return_argument(call: P<Node>, context: &mut RuleContext<'_>) -> bool {
    let result = context.checker.get_type_at_location(call);
    call.arguments().iter().any(|&argument| {
        let given = context.checker.get_type_at_location(argument);
        argument.kind() == Kind::SpreadElement || context.checker.is_type_assignable_to_exported(given, result)
    })
}

/// Whether a member that a package declares holds something of the package's own. `ref.current` does not.
fn is_own_member(member: P<Symbol>, context: &mut RuleContext<'_>) -> bool {
    member.declarations().iter().all(|&declaration| match declaration.kind() {
        Kind::PropertySignature | Kind::PropertyDeclaration | Kind::GetAccessor | Kind::VariableDeclaration => {
            is_own_type(declaration, context)
        }
        _ => true,
    })
}

/// Whether the type written in `declaration` leaves nothing to its user. A type parameter, or a type computed from one,
/// can stand for an object of the project: `same<T>(value: T): T` and `freeze<T>(value: T): Readonly<T>` return it.
fn is_own_type(declaration: P<Node>, context: &mut RuleContext<'_>) -> bool {
    fn is_own(part: P<Type>) -> bool {
        if part.flags().intersects(TypeFlags::UnionOrIntersection) {
            return part.types().iter().all(|&part| is_own(part));
        }
        !part.flags().intersects(TypeFlags::Instantiable | TypeFlags::AnyOrUnknown)
            && !part.object_flags().intersects(ObjectFlags::Mapped)
    }
    declaration.type_node().is_some_and(|written| is_own(context.checker.get_type_from_type_node_exported(written)))
}

/// The names of the options that `call` sets. None if its arguments could hold anything else that changes what it does.
///
/// Text and numbers are taken as data, unless the function expects one of a few fixed values. Options have to be
/// written out, because a type does not list everything an object holds.
fn options(call: P<Node>, context: &mut RuleContext<'_>) -> Option<Vec<String>> {
    let mut names = BTreeSet::new();
    for (index, &argument) in call.arguments().iter().enumerate() {
        let argument = tsrs_ast::skip_parentheses(argument);
        if argument.kind() == Kind::ObjectLiteralExpression {
            for property in argument.properties() {
                if !matches!(property.kind(), Kind::PropertyAssignment | Kind::ShorthandPropertyAssignment) {
                    return None;
                }
                names.insert(plain_name(*property)?.to_owned());
            }
        } else if argument.kind() == Kind::SpreadElement || !is_data(argument, call, index, context) {
            return None;
        }
    }
    Some(names.into_iter().collect())
}

/// Whether an argument is text, a number or nothing, where the function accepts any text or number.
fn is_data(argument: P<Node>, call: P<Node>, index: usize, context: &mut RuleContext<'_>) -> bool {
    const DATA: TypeFlags = TypeFlags::StringLike
        .union(TypeFlags::Number)
        .union(TypeFlags::NumberLiteral)
        .union(TypeFlags::BigIntLike)
        .union(TypeFlags::Nullable);
    const CHOICE: TypeFlags =
        TypeFlags::StringOrNumberLiteral.union(TypeFlags::BigIntLiteral).union(TypeFlags::EnumLike);
    let given = context.checker.get_type_at_location(argument);
    let expected = context.checker.get_contextual_type_for_argument_at_index_exported(call, index);
    utils::union_type_parts(&given).iter().all(|part| part.flags().intersects(DATA))
        && !utils::union_type_parts(&expected).iter().any(|part| part.flags().intersects(CHOICE))
}

/// Whether no signature of `function` has a parameter.
fn takes_nothing(function: P<Node>, context: &mut RuleContext<'_>) -> bool {
    let function = context.checker.get_type_at_location(function);
    let function = context.checker.get_apparent_type(function);
    utils::union_type_parts(&function).iter().all(|&part| {
        let signatures = context.checker.get_signatures_of_type(part, SignatureKind::Call);
        signatures.iter().all(|signature| signature.declaration().is_some_and(|one| one.parameters().is_empty()))
    })
}

/// The callback that `diagnostic` is about, among those that `node` passes on.
fn callback(diagnostic: &Diagnostic, node: P<Node>, context: &RuleContext<'_>) -> Option<P<Node>> {
    let one;
    let candidates: &[P<Node>] = match node.kind() {
        Kind::CallExpression | Kind::NewExpression => node.arguments(),
        kind => {
            one = match kind {
                Kind::JsxAttribute => node.initializer()?.expression()?,
                Kind::PropertyAssignment | Kind::VariableDeclaration => node.initializer()?,
                Kind::ShorthandPropertyAssignment => node.name()?,
                Kind::ReturnStatement => node.expression()?,
                Kind::BinaryExpression => node.as_binary_expression().right(),
                _ => return None,
            };
            std::slice::from_ref(&one)
        }
    };
    let reported = diagnostic.range.as_ref()?;
    // The rule marks a part of the callback, such as its arrow. Callbacks beside each other do not overlap.
    candidates.iter().copied().find(|&candidate| {
        let range = trim_node_range(context.source_file, candidate);
        range.pos <= reported.pos && reported.end <= range.end
    })
}

/// Whether the rule for discarded promises could report something in a value of this type. An array is assumed to hold
/// promises.
fn can_hold_promise(value: P<Node>, value_type: P<Type>, context: &mut RuleContext<'_>) -> bool {
    if utils::is_thenable_type(context.checker, value, value_type) {
        return true;
    }
    utils::union_type_parts(&value_type).iter().any(|&part| {
        let part = context.checker.get_apparent_type(part);
        context.checker.is_array_type(part) || tsrs_checker::is_tuple_type_exported(part)
    })
}

/// The alias, interface or class that a type goes by.
fn name_of(named: P<Type>) -> Option<P<Symbol>> {
    named.alias().and_then(|alias| alias.symbol()).or_else(|| named.symbol())
}

/// What a name or `object.name` refers to.
pub(crate) fn symbol_of(value: P<Node>, context: &mut RuleContext<'_>) -> Option<P<Symbol>> {
    let name = if value.kind() == Kind::PropertyAccessExpression { value.name()? } else { value };
    if name.kind() != Kind::Identifier {
        return None;
    }
    let mut symbol = context.checker.get_symbol_at_location_exported(name)?;
    // `{ refetch }` as a property of an object: the constant, not the property.
    if let Some(property) =
        symbol.value_declaration().filter(|declaration| declaration.kind() == Kind::ShorthandPropertyAssignment)
        && property.name() == Some(name)
    {
        symbol = context.checker.get_shorthand_assignment_value_symbol(Some(property))?;
    }
    if symbol.flags().intersects(SymbolFlags::Alias) {
        symbol = context.checker.get_aliased_symbol(symbol);
    }
    Some(symbol)
}

/// Whether `symbol` belongs to the language, the browser or Node.js.
pub(crate) fn is_from_platform(symbol: P<Symbol>, program: &'static Program) -> bool {
    let declarations = symbol.declarations();
    !declarations.is_empty()
        && declarations.iter().all(|&declaration| {
            tsrs_ast::get_source_file_of_node(declaration).is_some_and(|file| {
                program.is_source_file_default_library(file.path())
                    || package_directory(file.file_name()).is_some_and(|(_, name)| name == "@types/node")
            })
        })
}

/// The name of `declaration`, behind the names of the declarations around it: `Client.refetch` for a method. None if
/// one of them has no plain name, or if it describes what the caller of a function passes in.
fn qualified_name(declaration: P<Node>) -> Option<String> {
    let mut names = vec![plain_name(declaration)?];
    let mut next = declaration.parent();
    while let Some(node) = next {
        match node.kind() {
            // `declare module "name"` only repeats which package this is.
            Kind::SourceFile => break,
            Kind::ModuleDeclaration if node.name().is_some_and(|name| name.kind() == Kind::StringLiteral) => break,
            Kind::Parameter | Kind::TypeParameter => return None,
            Kind::ClassDeclaration
            | Kind::InterfaceDeclaration
            | Kind::TypeAliasDeclaration
            | Kind::ModuleDeclaration
            | Kind::PropertyDeclaration
            | Kind::PropertySignature
            | Kind::VariableDeclaration
            | Kind::FunctionDeclaration
            | Kind::MethodDeclaration
            | Kind::MethodSignature => names.push(plain_name(node)?),
            _ => {}
        }
        next = node.parent();
    }
    names.reverse();
    Some(names.join("."))
}

fn plain_name(declaration: P<Node>) -> Option<&'static str> {
    declaration.name().filter(|name| name.kind() == Kind::Identifier).map(|name| name.text())
}

/// The directory of the package that holds `file`, and the name that the directory gives it.
pub(crate) fn package_directory(file: &str) -> Option<(&str, &str)> {
    let start = file.rfind(NODE_MODULES)?.checked_add(NODE_MODULES.len())?;
    let inside = file.get(start..)?;
    let mut parts = inside.split('/');
    let first = parts.next()?;
    let length = if first.starts_with('@') {
        first.len().checked_add(parts.next()?.len())?.checked_add(1)?
    } else {
        first.len()
    };
    // A file directly in `node_modules` belongs to no package.
    parts.next()?;
    Some((file.get(..start.checked_add(length)?)?, inside.get(..length)?))
}

fn read_manifest(text: &str) -> Option<Package> {
    let Ok(Value::Object(manifest)) = json::unmarshal(text) else { return None };
    let field = |name: &str| match manifest.get(name) {
        Some(Value::String(value)) if !value.is_empty() => Some(value.clone()),
        _ => None,
    };
    Some(Package { name: field("name")?, version: field("version")? })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_belongs_to_the_innermost_package() {
        for (file, expected) in [
            ("/p/node_modules/a/index.d.ts", Some(("/p/node_modules/a", "a"))),
            ("/p/node_modules/@s/a/dist/index.d.ts", Some(("/p/node_modules/@s/a", "@s/a"))),
            (
                "/p/node_modules/.pnpm/a@1/node_modules/a/b/index.d.ts",
                Some(("/p/node_modules/.pnpm/a@1/node_modules/a", "a")),
            ),
            ("/p/node_modules/index.d.ts", None),
            ("/p/node_modules/@s/index.d.ts", None),
            ("/p/src/index.ts", None),
        ] {
            assert_eq!(package_directory(file), expected, "{file}");
        }
    }

    #[test]
    fn a_package_needs_a_name_and_a_version() {
        let package = Package { name: "a".into(), version: "1.2.3".into() };
        assert_eq!(read_manifest(r#"{ "name": "a", "version": "1.2.3" }"#), Some(package));
        for text in [
            "",
            "[]",
            "{",
            r#"{ "name": "a" }"#,
            r#"{ "name": 1, "version": "1" }"#,
            r#"{ "name": "", "version": "1" }"#,
        ] {
            assert_eq!(read_manifest(text), None, "{text}");
        }
    }
}
