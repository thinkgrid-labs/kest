//! What the rules know about the project before they look at one file: whether there is anything to look for, and who
//! calls what.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use tsrs_ast::{Kind, Node, SourceFile};
use tsrs_core::P;

use super::inside;
use super::names::ByName;
use crate::behavior::{bare, below};
use crate::promises::Packages;

/// The functions of `child_process` that can start a shell.
pub(super) const COMMANDS: [&str; 6] = ["exec", "execSync", "spawn", "spawnSync", "execFile", "execFileSync"];

/// The functions that make a connection. What is made with `new` is looked at whatever its name.
const CONNECTIONS: [&str; 3] = ["request", "get", "createTransport"];

/// The setting that turns the check of certificates off, and the variable that does it for the whole process.
pub(super) const SETTING: &str = "rejectUnauthorized";
pub(super) const VARIABLE: &str = "NODE_TLS_REJECT_UNAUTHORIZED";

/// The files of a project, and what can be said about them at a glance.
pub(crate) struct Project {
    files: Vec<P<SourceFile>>,
    /// The names under which a function that starts a command can be called. Empty if no file mentions `child_process`.
    commands: HashSet<&'static str>,
    /// The names under which a function that connects can be called. Empty if no file mentions the setting. The
    /// connection can be made in another file than that.
    connections: HashSet<&'static str>,
    index: OnceLock<Index>,
    /// Shared by all files, so that no manifest is read for each of them.
    pub(crate) packages: Packages,
}

/// Calls by name. Only syntax: what a name stands for is looked up where it matters.
#[derive(Default)]
pub(super) struct Index {
    /// `f()`, `a.f()` and `new f()`, by `f`.
    calls: ByName,
    /// Calls that `f` or `a.f` is handed to, by `f`.
    handed: ByName,
    /// Other names that a name is imported or exported under. The name of a default export is `default`.
    aliases: HashMap<&'static str, Vec<&'static str>>,
    /// Names of the classes that others extend.
    extended: HashSet<&'static str>,
    /// Texts of the names that follow `provide:`, which replace a class by something else.
    provided: HashSet<&'static str>,
}

/// The last name in `f`, `a.f` or `a.b.f`.
pub(super) fn last_name(value: P<Node>) -> Option<&'static str> {
    let value = bare(value);
    let name = match value.kind() {
        Kind::Identifier => value,
        Kind::PropertyAccessExpression => value.name()?,
        _ => return None,
    };
    matches!(name.kind(), Kind::Identifier | Kind::PrivateIdentifier).then(|| name.text())
}

impl Index {
    fn of(files: &[P<SourceFile>]) -> Self {
        let mut index = Self::default();
        for file in files {
            below(file.as_node(), &mut |node| {
                index.add(node);
                holds_code(node)
            });
        }
        index.calls = index.calls.sorted();
        index.handed = index.handed.sorted();
        index
    }

    fn add(&mut self, node: P<Node>) {
        match node.kind() {
            Kind::CallExpression | Kind::NewExpression => {
                if let Some(name) = inside(node).and_then(last_name) {
                    self.calls.add(name, node);
                }
                for name in node.arguments().iter().filter_map(|&argument| last_name(argument)) {
                    self.handed.add(name, node);
                }
            }
            Kind::ImportSpecifier | Kind::ExportSpecifier => {
                if let (Some(from), Some(to)) = (node.property_name(), node.name())
                    && from.kind() == Kind::Identifier
                    && to.kind() == Kind::Identifier
                {
                    self.aliases.entry(from.text()).or_default().push(to.text());
                }
            }
            Kind::ImportClause => {
                if let Some(name) = node.name() {
                    self.aliases.entry("default").or_default().push(name.text());
                }
            }
            Kind::ClassDeclaration | Kind::ClassExpression => {
                let base = tsrs_ast::get_class_extends_heritage_element(node).and_then(inside);
                self.extended.extend(base.and_then(last_name));
            }
            Kind::PropertyAssignment if node.name().is_some_and(|name| is_named(name, "provide")) => {
                self.provided.extend(node.initializer().and_then(last_name));
            }
            _ => {}
        }
    }

    pub(super) fn calls(&self, name: &str) -> impl Iterator<Item = P<Node>> {
        self.calls.get(name).filter(move |&call| inside(call).and_then(last_name) == Some(name))
    }

    /// Also calls whose argument only has a similar name.
    pub(super) fn handed(&self, name: &str) -> impl Iterator<Item = P<Node>> {
        self.handed.get(name)
    }

    pub(super) fn aliases(&self, name: &str) -> &[&'static str] {
        self.aliases.get(name).map_or(&[], Vec::as_slice)
    }

    /// Whether something else can take the place of an object of the class with this name.
    pub(super) fn is_replaceable(&self, class: &str) -> bool {
        self.extended.contains(class) || self.provided.contains(class)
    }
}

pub(super) fn is_named(name: P<Node>, text: &str) -> bool {
    matches!(name.kind(), Kind::Identifier | Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral)
        && name.text() == text
}

impl Project {
    /// Looks through the text of `files` once.
    pub(crate) fn new(files: &[P<SourceFile>]) -> Self {
        let mentions = |text: &str| files.iter().any(|file| file.text().contains(text));
        let (mut commands, mut connections) = (HashSet::new(), HashSet::new());
        if mentions("child_process") {
            commands.extend(COMMANDS);
            add_names(files, &["child_process"], &mut commands);
        }
        if mentions(SETTING) {
            connections.extend(CONNECTIONS);
            add_names(files, &["https", "nodemailer"], &mut connections);
        }
        Self { files: files.to_vec(), commands, connections, index: OnceLock::new(), packages: Packages::default() }
    }

    /// Reads all files once, the first time that somebody asks.
    pub(super) fn index(&self) -> &Index {
        self.index.get_or_init(|| Index::of(&self.files))
    }

    /// What to look for in `file`.
    pub(crate) fn names(&self, file: P<SourceFile>) -> Names<'_> {
        let has_variable = file.text().contains(VARIABLE);
        Names { commands: &self.commands, connections: &self.connections, has_variable }
    }
}

/// Adds the names under which `file` imports or exports a function that is already known.
fn rename(file: P<SourceFile>, commands: &mut HashSet<&'static str>) {
    for &statement in file.as_node().statements() {
        if matches!(statement.kind(), Kind::ImportDeclaration | Kind::ExportDeclaration) {
            below(statement, &mut |node| {
                commands.extend(renamed(node, commands));
                true
            });
        }
    }
}

/// Adds the other names that the functions in `names` get, in the files that mention one of `modules` and where a file
/// imports them from there.
fn add_names(files: &[P<SourceFile>], modules: &[&str], names: &mut HashSet<&'static str>) {
    for file in files.iter().filter(|file| modules.iter().any(|module| file.text().contains(module))) {
        let mut givers = Vec::new();
        below(file.as_node(), &mut |node| {
            if gives_a_name(node) {
                givers.push(node);
            }
            holds_code(node)
        });
        // Twice, because a name can be used above the place that gives it.
        for _ in 0..2 {
            for &giver in &givers {
                names.extend(renamed(giver, names));
            }
        }
    }
    for file in files {
        rename(*file, names);
    }
}

/// Whether there can be calls or names of functions in `node`. A type has none, except the one after `extends`. Half of
/// all nodes are names, which have nothing in them.
fn holds_code(node: P<Node>) -> bool {
    node.kind() != Kind::Identifier
        && (!tsrs_ast::is_type_node(node) || node.kind() == Kind::ExpressionWithTypeArguments)
}

/// Whether [`renamed`] can say anything about `node`.
fn gives_a_name(node: P<Node>) -> bool {
    match node.kind() {
        Kind::ImportSpecifier
        | Kind::ExportSpecifier
        | Kind::BindingElement
        | Kind::VariableDeclaration
        | Kind::PropertyDeclaration
        | Kind::PropertyAssignment => true,
        Kind::BinaryExpression => tsrs_ast::is_assignment_operator(node.as_binary_expression().operator_token.kind()),
        _ => false,
    }
}

/// The new name if `node` gives one to a function that is known, such as `const run = promisify(exec)`.
fn renamed(node: P<Node>, commands: &HashSet<&'static str>) -> Option<&'static str> {
    let is_command = |value: P<Node>| last_name(value).is_some_and(|name| commands.contains(name));
    let (name, value) = match node.kind() {
        Kind::ImportSpecifier | Kind::ExportSpecifier | Kind::BindingElement => {
            let from = node.property_name().filter(|from| from.kind() == Kind::Identifier)?;
            (node.name()?, commands.contains(from.text()).then_some(from)?)
        }
        Kind::VariableDeclaration | Kind::PropertyDeclaration | Kind::PropertyAssignment => {
            (node.name()?, bare(node.initializer()?))
        }
        Kind::BinaryExpression => {
            let assignment = node.as_binary_expression();
            let name = last_name(assignment.left)?;
            let value = bare(assignment.right());
            let is_known = is_command(value) || value.kind() == Kind::CallExpression && promisified(value, &is_command);
            return is_known.then_some(name);
        }
        _ => return None,
    };
    let is_known = is_command(value) || value.kind() == Kind::CallExpression && promisified(value, &is_command);
    (is_known && matches!(name.kind(), Kind::Identifier | Kind::PrivateIdentifier)).then(|| name.text())
}

fn promisified(call: P<Node>, is_command: &impl Fn(P<Node>) -> bool) -> bool {
    call.arguments().first().is_some_and(|&first| is_command(first))
}

/// The names that make a node worth a look.
pub(crate) struct Names<'a> {
    commands: &'a HashSet<&'static str>,
    connections: &'a HashSet<&'static str>,
    has_variable: bool,
}

impl Names<'_> {
    /// Whether `node` could be an operation that the rules are about, judged by its name alone.
    pub(crate) fn may_be_operation(&self, node: P<Node>) -> bool {
        match node.kind() {
            Kind::CallExpression => {
                let name = inside(node).and_then(last_name);
                name.is_some_and(|name| self.commands.contains(name) || self.connections.contains(name))
            }
            Kind::NewExpression => !self.connections.is_empty() && !node.arguments().is_empty(),
            Kind::BinaryExpression => {
                self.has_variable && node.as_binary_expression().operator_token.kind() == Kind::EqualsToken
            }
            _ => false,
        }
    }
}
