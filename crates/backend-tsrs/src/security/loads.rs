//! Which files a source loads by a path that is written out, other than with `import`: with `require`, with what
//! `createRequire` made, and as a worker.
//!
//! As for the rules, a name proves nothing. A parameter that is called `require` loads no file, and a class `Worker` of
//! the project starts none. Which file a path leads to, and whether something checks it, is asked in `session.rs`.

use tsrs_ast::{Kind, Node, NodeFlags, SymbolFlags};
use tsrs_core::{P, tspath};

use super::inside;
use super::library::{Thing, is_this_file};
use super::project::last_name;
use super::trace::{Tracer, core, is_access, is_library, key};

/// How many names for one thing are followed.
const MAX_NAMES: usize = 8;

/// A file that is loaded by a path.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Load {
    /// The file that the path starts from.
    pub(crate) from: &'static str,
    /// The path, as `require` takes it.
    pub(crate) name: String,
}

/// Whether `node` could load a file, judged by its form alone.
pub(crate) fn may_load(node: P<Node>) -> bool {
    match node.kind() {
        Kind::CallExpression => node.arguments().first().is_some_and(|&path| local_path(path).is_some()),
        Kind::NewExpression => {
            let first = node.arguments().first().map(|&first| core(first).kind());
            matches!(first, Some(Kind::NewExpression | Kind::Identifier)) || address(node).is_some()
        }
        _ => false,
    }
}

/// The text of `path` if it is written out and leads to a file and not to a package: `./a`, `/a` or the `#a` of a
/// `package.json`.
fn local_path(path: P<Node>) -> Option<&'static str> {
    let path = core(path);
    let text = Some(path).filter(|&path| tsrs_ast::is_string_literal_like(path))?.text();
    (tspath::is_external_module_name_relative(text) || text.starts_with('#')).then_some(text)
}

/// The text in `new URL("text", base)`, and the base if it can be `import.meta.url`, perhaps by another name.
fn address(value: P<Node>) -> Option<(&'static str, P<Node>)> {
    if value.kind() != Kind::NewExpression {
        return None;
    }
    let &[path, base, ..] = value.arguments() else { return None };
    let (path, base) = (core(path), core(base));
    let may_be_here = base.kind() == Kind::Identifier || is_this_address(base);
    (may_be_here && tsrs_ast::is_string_literal_like(path)).then(|| (path.text(), base))
}

/// `import.meta.url`.
fn is_this_address(base: P<Node>) -> bool {
    is_access(base) && is_this_file(base)
}

/// `import.meta.url`, `import.meta.filename` or `__filename`, from which `createRequire` looks for files. Not `__dirname`:
/// that is taken for a file, so the path would start one directory further up.
fn is_base(base: P<Node>) -> bool {
    match base.kind() {
        Kind::Identifier => base.text() == "__filename",
        _ => is_this_address(base) || key(base) == "filename" && inside(base).is_some_and(tsrs_ast::is_import_meta),
    }
}

/// The path that the address `text` leads to from the file that it is relative to. None if it leads elsewhere.
fn path_of(text: &str) -> Option<String> {
    // What `URL` leaves out before it reads the rest.
    let text = text.trim_matches(|one: char| one <= ' ').replace(['\t', '\n', '\r'], "");
    let path = text.split(['?', '#']).next()?.replace('\\', "/");
    // `https:` or `data:`, or from the root of a server or a disk.
    if path.is_empty() || path.starts_with('/') || path.split('/').next()?.contains(':') {
        return None;
    }
    let mut decoded = Vec::with_capacity(path.len());
    let mut bytes = path.bytes();
    while let Some(byte) = bytes.next() {
        let mut ahead = bytes.clone();
        let mut digit = || ahead.next().and_then(|byte| char::from(byte).to_digit(16));
        let code = if byte == b'%' { digit().zip(digit()) } else { None };
        match code.and_then(|(high, low)| u8::try_from(high << 4 | low).ok()) {
            Some(code) => {
                decoded.push(code);
                bytes = ahead;
            }
            None => decoded.push(byte),
        }
    }
    String::from_utf8(decoded).ok().map(|path| format!("./{path}"))
}

fn file_of(node: P<Node>) -> Option<&'static str> {
    Some(tsrs_ast::get_source_file_of_node(node)?.get().file_name())
}

impl Tracer<'_, '_> {
    /// What the nodes in `loading` load. Incomplete if the steps run out, which the caller asks for.
    pub(super) fn loads(&mut self, loading: &[P<Node>]) -> Vec<Load> {
        // Without an address in the file, a variable holds one only if it is imported. Then the class has to have its name.
        let has_address = loading.iter().any(|&node| address(node).is_some());
        let mut loads = Vec::new();
        for &node in loading {
            if !self.spend(1) {
                break;
            }
            let load = if node.kind() == Kind::CallExpression {
                self.required_file(node)
            } else if has_address || inside(node).and_then(last_name) == Some("Worker") {
                self.worker(node)
            } else {
                None
            };
            loads.extend(load);
        }
        loads
    }

    /// `require("./file")`.
    fn required_file(&mut self, call: P<Node>) -> Option<Load> {
        let name = local_path(*call.arguments().first()?)?;
        let callee = self.behind(inside(call)?);
        // Whether the file assigns something else to `require` does not matter here. `require = require`, or a wrapper that
        // passes the path on, would otherwise hide what runs.
        if self.is_native(callee, "require") {
            return Some(Load { from: file_of(callee)?, name: name.to_owned() });
        }
        let Thing::Made { export, by, members } = self.thing(callee)? else { return None };
        let is_loader = export.module == "module"
            && matches!(export.names[..], ["createRequire"] | ["Module", "createRequire"])
            && members.is_empty();
        // Something else can also be made by a class, which has no arguments.
        if !is_loader || by.kind() != Kind::CallExpression {
            return None;
        }
        let base = self.behind(*by.arguments().first()?);
        if is_base(base) { Some(Load { from: file_of(base)?, name: name.to_owned() }) } else { None }
    }

    /// `new Worker(new URL("file", import.meta.url))`.
    fn worker(&mut self, operation: P<Node>) -> Option<Load> {
        let place = self.behind(*operation.arguments().first()?);
        let (text, base) = address(place)?;
        let (name, base) = (path_of(text)?, self.behind(base));
        let is_worker = is_this_address(base)
            && self.is_class(inside(operation)?, "worker_threads", "Worker")
            && self.is_class(inside(place)?, "url", "URL");
        if is_worker { Some(Load { from: file_of(base)?, name }) } else { None }
    }

    /// Whether `class` is the global called `name`, or what `module` of Node.js exports under that name.
    fn is_class(&mut self, class: P<Node>, module: &str, name: &str) -> bool {
        let class = self.behind(class);
        let is_global = if is_access(class) && key(class) == name {
            // `globalThis.Worker`.
            let owner = inside(class).map(core);
            owner.is_some_and(|owner| ["globalThis", "self", "window"].iter().any(|own| self.is_native(owner, own)))
        } else {
            self.is_native(class, name)
        };
        is_global || matches!(self.thing(class), Some(Thing::Export(export)) if export.is(module, name))
    }

    /// Whether `value` is the `name` that the program finds when it runs: nothing gives it a value, and at most a
    /// declaration says that there is one. That can be one of the project, as in `declare const require: Load`.
    fn is_native(&mut self, value: P<Node>, name: &str) -> bool {
        value.kind() == Kind::Identifier
            && value.text() == name
            && self.symbol(value).is_some_and(|symbol| {
                !symbol.flags().intersects(SymbolFlags::Alias)
                    && symbol.declarations().iter().all(|one| one.flags().intersects(NodeFlags::Ambient))
            })
    }

    /// The value of the constant `value`, also if that is another constant. Anything else stands for itself.
    fn behind(&mut self, value: P<Node>) -> P<Node> {
        let mut value = core(value);
        for _ in 0..MAX_NAMES {
            let variable = self.declaration(value).map(|(_, variable)| variable);
            let Some(next) = variable
                .filter(|&one| one.kind() == Kind::VariableDeclaration && !is_library(self.context, one))
                .filter(|one| one.name().is_some_and(|name| name.kind() == Kind::Identifier))
                .and_then(|one| self.only_value(one))
            else {
                break;
            };
            value = core(next);
        }
        value
    }
}

#[cfg(test)]
mod tests {
    use super::path_of;

    #[test]
    fn an_address_is_read_as_a_url() {
        for (address, path) in [
            ("./w.js", Some("././w.js")),
            ("w.js", Some("./w.js")),
            ("../lib/w.js?worker#a/b", Some("./../lib/w.js")),
            (" ..\\lib\\w.js\n", Some("./../lib/w.js")),
            ("%2e%2E/%C3%A4%20w%2ejs", Some("./../ä w.js")),
            ("100%.js", Some("./100%.js")),
            ("%4", Some("./%4")),
            ("%+f", Some("./%+f")),
            ("./a:b.js", Some("././a:b.js")),
            ("%ff.js", None),
            ("", None),
            ("?a", None),
            ("/w.js", None),
            ("\\w.js", None),
            ("//host/w.js", None),
            ("https://host/w.js", None),
            ("data:text/javascript,1", None),
            ("C:\\w.js", None),
        ] {
            assert_eq!(path_of(address).as_deref(), path, "{address}");
        }
    }
}
