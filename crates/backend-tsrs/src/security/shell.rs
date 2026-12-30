//! SEC001: input from outside in a command line that a shell reads.
//!
//! A shell reads the text of `exec`, all of `spawn` and `execFile` with the `shell` option, and the script after `-c` of
//! a shell that is started by name. Any other argument reaches the program as it is, so it cannot start a command.

use std::rc::Rc;

use kest_core::{FindingKind, Role};
use tsrs_ast::{Kind, Node};
use tsrs_core::P;

use super::judge::ALL;
use super::library::Thing;
use super::project::COMMANDS;
use super::trace::{Form, Input, Part, Tracer, Value, core, inputs};
use super::{Cause, Danger, inside};

/// Most inputs that one message names.
const NAMED: usize = 3;

/// How an option is set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Setting {
    On,
    Off,
    Unclear,
}

impl Tracer<'_, '_> {
    /// Looks at one call. None unless it starts a shell with input from outside in its command line.
    pub(super) fn shell(&mut self, call: P<Node>) -> Option<Danger> {
        self.settled(|tracer| tracer.shell_with(call))?;
        // The checks before the command line was built let the input through. Others can stand between that and the call.
        let scope = self.aiming_at(Some(call));
        self.settled(|tracer| tracer.within(scope, |tracer| tracer.shell_with(call)))
    }

    fn shell_with(&mut self, call: P<Node>) -> Option<Danger> {
        let callee = core(inside(call)?);
        let Some(Thing::Export(export)) = self.thing(callee) else { return None };
        let name = export.name();
        if export.module != "child_process" || export.names.len() != 1 || !COMMANDS.contains(&name) {
            return None;
        }
        let arguments = call.arguments();
        let &command = arguments.first().filter(|first| first.kind() != Kind::SpreadElement)?;
        if matches!(name, "exec" | "execSync") {
            let value = self.value(command);
            // `exec(command, callback)` has no options.
            let is_known = arguments
                .get(1)
                .is_none_or(|&options| tsrs_ast::is_function_like(core(options)) || self.is_known_shell(options));
            return self.danger(name, command, &value, is_known);
        }
        let second = arguments.get(1).copied().map(core);
        let options = match second {
            // `spawn(command, options)`.
            Some(second) if second.kind() == Kind::ObjectLiteralExpression => Some(second),
            _ => arguments.get(2).copied(),
        };
        let list = second.filter(|second| second.kind() != Kind::ObjectLiteralExpression);
        if options.is_some_and(|options| self.uses_shell(options) == Setting::On) {
            // Node.js joins the command and its arguments with spaces, without quotes.
            let mut value = self.value(command);
            let mut place = command;
            if let Some(list) = list {
                let arguments = self.value(list);
                let arguments = self.element(arguments);
                if inputs(&value).0.is_empty() {
                    place = list;
                }
                value.extend(arguments);
            }
            let is_known = options.is_some_and(|options| self.is_known_shell(options));
            return self.danger(name, place, &value, is_known);
        }
        let (script, is_known) = self.script(command, list?)?;
        let value = self.value(script);
        self.danger(name, script, &value, is_known)
    }

    /// Whether `options` leave the shell to Node.js, or name one for which it was tried what gets through a check.
    fn is_known_shell(&mut self, options: P<Node>) -> bool {
        let options = match self.thing(options) {
            Some(Thing::Other(value, _)) => core(value),
            _ => return false,
        };
        options.kind() == Kind::ObjectLiteralExpression
            && options.properties().iter().all(|&property| {
                let Some(name) = property.name().filter(|name| name.kind() != Kind::ComputedPropertyName) else {
                    return false;
                };
                if name.text() != "shell" {
                    return true;
                }
                // Only some kinds of properties have a value. Asking a `{ shell }` for it panics.
                let shell = match property.kind() {
                    Kind::PropertyAssignment => property.initializer(),
                    Kind::ShorthandPropertyAssignment => Some(name),
                    _ => None,
                };
                let Some(shell) = shell else { return false };
                core(shell).kind() == Kind::TrueKeyword
                    || self.fixed_text(shell).is_some_and(|shell| is_posix(&program(shell)))
            })
    }

    /// The script in `spawn("sh", ["-c", script])`, and whether the shell is one of those of a POSIX system.
    fn script(&mut self, command: P<Node>, list: P<Node>) -> Option<(P<Node>, bool)> {
        let program = program(self.fixed_text(command)?);
        let option: fn(&str) -> bool = match program.as_str() {
            name if is_posix(name) => |one| one.starts_with('-') && !one.starts_with("--") && one.ends_with('c'),
            "cmd" => |one| one.eq_ignore_ascii_case("/c") || one.eq_ignore_ascii_case("/k"),
            "powershell" | "pwsh" => |one| ["-c", "-command"].iter().any(|command| one.eq_ignore_ascii_case(command)),
            _ => return None,
        };
        let list = match self.thing(list) {
            Some(Thing::Other(value, _)) => core(value),
            _ => return None,
        };
        if list.kind() != Kind::ArrayLiteralExpression {
            return None;
        }
        let mut elements = list.elements().iter().copied();
        while let Some(element) = elements.next().filter(|_| self.spend(1)) {
            let text = self.fixed_text(element)?;
            if option(text) {
                // What follows the script are its parameters. A shell does not read them as commands.
                let script = elements.next().filter(|script| script.kind() != Kind::SpreadElement)?;
                return Some((script, is_posix(&program)));
            }
            // The first thing that is no option is a file.
            if !text.starts_with(['-', '/']) {
                return None;
            }
        }
        None
    }

    /// The text of a literal, also through a constant.
    pub(super) fn fixed_text(&mut self, value: P<Node>) -> Option<&'static str> {
        let value = match core(value) {
            value if tsrs_ast::is_string_literal_like(value) => value,
            value => match self.thing(value)? {
                Thing::Other(value, _) => value,
                _ => return None,
            },
        };
        tsrs_ast::is_string_literal_like(value).then(|| value.text())
    }

    /// Whether these options start a shell: `shell` is `true` or the name of one.
    fn uses_shell(&mut self, options: P<Node>) -> Setting {
        let options = match core(options) {
            options if options.kind() == Kind::ObjectLiteralExpression => options,
            options => match self.thing(options) {
                Some(Thing::Other(value, _)) => core(value),
                _ => return Setting::Unclear,
            },
        };
        if options.kind() != Kind::ObjectLiteralExpression {
            return Setting::Unclear;
        }
        for &property in options.properties().iter().rev() {
            if !self.spend(1) {
                return Setting::Unclear;
            }
            if property.kind() == Kind::SpreadAssignment {
                let inner = inside(property).and_then(|source| self.nested(|tracer| tracer.uses_shell(source)));
                match inner {
                    Some(Setting::Off) => continue,
                    other => return other.unwrap_or(Setting::Unclear),
                }
            }
            let Some(name) = property.name().filter(|name| name.kind() != Kind::ComputedPropertyName) else {
                return Setting::Unclear;
            };
            if name.text() != "shell" {
                continue;
            }
            let value = match property.kind() {
                Kind::PropertyAssignment => property.initializer(),
                Kind::ShorthandPropertyAssignment => Some(name),
                _ => None,
            };
            return value.map_or(Setting::Unclear, |value| self.is_on(value));
        }
        Setting::Off
    }

    fn is_on(&mut self, value: P<Node>) -> Setting {
        let value = match core(value) {
            value if value.kind() == Kind::Identifier => match self.thing(value) {
                Some(Thing::Other(value, _)) => core(value),
                _ => return Setting::Unclear,
            },
            value => value,
        };
        match value.kind() {
            Kind::TrueKeyword => Setting::On,
            Kind::FalseKeyword => Setting::Off,
            Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral => {
                if value.text().is_empty() {
                    Setting::Off
                } else {
                    Setting::On
                }
            }
            Kind::ConditionalExpression => {
                // On one of the ways a shell is started.
                let choice = value.as_conditional_expression();
                let both = [self.is_on(choice.when_true), self.is_on(choice.when_false)];
                if both.contains(&Setting::On) { Setting::On } else { Setting::Unclear }
            }
            _ => Setting::Unclear,
        }
    }

    /// The finding for a command line, if there is input in it that can be any text, or a text with a command in it that
    /// gets through all checks. The second was tried for some shells only.
    fn danger(&mut self, name: &str, place: P<Node>, command: &Value, is_known_shell: bool) -> Option<Danger> {
        let (found, more) = inputs(command);
        let mut through = None;
        let found: Vec<Rc<Input>> = found
            .into_iter()
            .filter(|input| {
                let passing = self.passing(input);
                if passing == ALL {
                    return true;
                }
                let holds = |shape: &&Vec<Part>| inputs(std::slice::from_ref(*shape)).0.contains(input);
                let running =
                    command.iter().filter(holds).fold(0, |all, shape| all | self.probes.that_run(shape, input));
                let passing = passing & running;
                let is_weak = passing != 0 && is_known_shell && input.form != Form::Cut;
                if is_weak && through.is_none() {
                    through = self.probes.example(passing);
                }
                is_weak
            })
            .collect();
        if found.is_empty() || self.is_spent() {
            return None;
        }
        let mut texts: Vec<String> = Vec::new();
        let mut related = Vec::new();
        let mut causes: Vec<Cause> = Vec::new();
        for input in &found {
            let text = input.text();
            if !texts.contains(&text) {
                texts.push(text);
            }
            let cause = Cause::of(input);
            if !causes.contains(&cause) {
                causes.push(cause);
            }
            related.push((Role::ComesFromHere, input.place));
            related.extend(input.calls.iter().map(|&call| (Role::PassesHere, call)));
        }
        // Those that were too many to follow count as well: a new one among them is a new violation.
        causes.extend(more.into_iter().map(|what| Cause { what, place }));
        let left = texts.len().saturating_sub(NAMED);
        texts.truncate(NAMED);
        let mut what = texts.join(", ");
        if left > 0 {
            what = format!("{what} and {left} more");
        }
        let verb = if texts.len() > 1 { "become" } else { "becomes" };
        let mut message = format!("{what} {verb} part of a shell command that `{name}` runs");
        if let Some(text) = through {
            message = format!("{message}; the checks before it let `{text}` through");
        }
        Some(Danger { kind: FindingKind::ShellInjection, place, message, related, causes })
    }
}

/// The name of a program without its folder.
fn program(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_ascii_lowercase();
    name.strip_suffix(".exe").map(ToOwned::to_owned).unwrap_or(name)
}

fn is_posix(shell: &str) -> bool {
    matches!(shell, "sh" | "bash" | "zsh" | "dash" | "ksh")
}
