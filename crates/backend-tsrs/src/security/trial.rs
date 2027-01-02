//! Tries a check of the source on one text, to see what it answers.
//!
//! Only what always gives the same answer is tried: comparisons, methods of texts, regular expressions, paths, and
//! functions of the project that are made of these. For anything else there is no answer, and also where the code throws.
//! Nobody has to tell the two apart: in both cases it is not known that the text gets through.
//!
//! The folder that a program runs in and the one that its code is in are not known here. A character of its own stands
//! for each of them, so that `path.join(root, name).startsWith(root)` still has an answer.

use std::rc::Rc;

use tsrs_ast::{Kind, ModifierFlags, Node};
use tsrs_core::P;

use super::entry::What;
use super::inside;
use super::judge::bit;
use super::library::Thing;
use super::pattern::Pattern;
use super::trace::{Argument, Form, Input, Part, Tracer, Uses, argument, core, is_access, is_library, key};
use crate::behavior::{bare, below};

/// How deep expressions and calls can be nested in what is tried.
const DEEPEST: usize = 60;

/// Longest text and list that is worked with.
const LONGEST: usize = 1_000;

/// Most elements of a list that are tried one by one.
const ELEMENTS: usize = 64;

/// The folder that the program is started in.
const HERE: char = '\u{e000}';
/// The folder of the source file.
const MODULE: char = '\u{e001}';
/// Written before one of the two: the folder that it is in.
const ABOVE: char = '\u{e002}';
/// The name of the source file.
const FILE: char = '\u{e003}';

/// What an expression gives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Val {
    Text(String),
    Number(i64),
    Flag(bool),
    List(Vec<String>),
    Nothing,
    Null,
    /// An object, a function or a promise. Which one is not known.
    Object,
}

/// How statements end that neither throw nor do anything else that is not followed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum End {
    Next,
    Returned(Val),
}

/// One text on its way through the code.
pub(super) struct Trial {
    /// The input that is this text. None if only `bound` holds it.
    pub(super) input: Option<Rc<Input>>,
    /// Its position among the texts that are tried.
    pub(super) index: usize,
    pub(super) text: Rc<str>,
    /// Parameters and variables that hold something else in every round, and what they hold now.
    pub(super) bound: Vec<(P<Node>, Val)>,
    pub(super) depth: usize,
    /// Whether the last thing that did not come to an end threw an error.
    threw: bool,
    /// Whether the code went on although a promise failed or an answer was sent. Both can be noticed later.
    pub(super) goes_on_for_now: bool,
    /// Whether anything asked for the text. If not, the outcome is the same for every other text.
    pub(super) is_used: bool,
}

impl Trial {
    pub(super) const fn new(input: Option<Rc<Input>>, index: usize, text: Rc<str>) -> Self {
        Self { input, index, text, bound: Vec::new(), depth: 0, threw: false, goes_on_for_now: false, is_used: false }
    }
}

impl Val {
    pub(super) fn is_true(&self) -> bool {
        match self {
            Self::Text(text) => !text.is_empty(),
            Self::Number(number) => *number != 0,
            Self::Flag(flag) => *flag,
            Self::Nothing | Self::Null => false,
            Self::List(_) | Self::Object => true,
        }
    }

    /// Whether both are equal, with `===` or with `==`.
    fn equals(&self, other: &Self, is_strict: bool) -> Option<bool> {
        let is_empty = |one: &Self| matches!(one, Self::Null | Self::Nothing);
        match (self, other) {
            (Self::Text(one), Self::Text(other)) => is_same(one, other),
            (Self::Object | Self::List(_), Self::Object | Self::List(_)) => None,
            _ if std::mem::discriminant(self) == std::mem::discriminant(other) => Some(self == other),
            _ if is_strict => Some(false),
            _ if is_empty(self) || is_empty(other) => Some(is_empty(self) && is_empty(other)),
            _ => None,
        }
    }
}

impl Tracer<'_, '_> {
    /// Whether a condition holds.
    pub(super) fn holds(&mut self, condition: P<Node>, trial: &mut Trial) -> Option<bool> {
        self.tried(condition, trial).map(|value| value.is_true())
    }

    /// What `node` gives.
    pub(super) fn tried(&mut self, node: P<Node>, trial: &mut Trial) -> Option<Val> {
        if trial.depth >= DEEPEST || !self.spend(1) {
            return None;
        }
        trial.depth = trial.depth.saturating_add(1);
        let mut inner = bare(node);
        let is_awaited = inner.kind() == Kind::AwaitExpression;
        while inner.kind() == Kind::AwaitExpression {
            inner = bare(inside(inner)?);
        }
        let value = self.tried_inside(inner, is_awaited, trial);
        trial.depth = trial.depth.saturating_sub(1);
        value.filter(|value| !matches!(value, Val::Text(text) if text.len() > LONGEST))
    }

    fn tried_inside(&mut self, node: P<Node>, is_awaited: bool, trial: &mut Trial) -> Option<Val> {
        Some(match node.kind() {
            Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral => Val::Text(node.text().to_owned()),
            Kind::NumericLiteral => Val::Number(node.text().parse().ok()?),
            Kind::TrueKeyword => Val::Flag(true),
            Kind::FalseKeyword => Val::Flag(false),
            Kind::NullKeyword => Val::Null,
            Kind::TemplateExpression => {
                let template = node.as_template_expression();
                let mut whole = template.head().text().to_owned();
                for span in template.template_spans().nodes() {
                    let span = span.as_template_span();
                    whole.push_str(&written(self.tried(span.expression(), trial)?)?);
                    whole.push_str(span.literal().text());
                }
                Val::Text(whole)
            }
            Kind::PrefixUnaryExpression => {
                let operation = node.as_prefix_unary_expression();
                let value = self.tried(operation.operand(), trial)?;
                match (operation.operator(), value) {
                    (Kind::ExclamationToken, value) => Val::Flag(!value.is_true()),
                    (Kind::MinusToken, Val::Number(number)) => Val::Number(number.checked_neg()?),
                    _ => return None,
                }
            }
            Kind::TypeOfExpression => {
                let kind = match self.tried(inside_type_of(node)?, trial)? {
                    Val::Text(_) => "string",
                    Val::Number(_) => "number",
                    Val::Flag(_) => "boolean",
                    Val::Nothing => "undefined",
                    Val::Null | Val::List(_) => "object",
                    Val::Object => return None,
                };
                Val::Text(kind.to_owned())
            }
            Kind::BinaryExpression => return self.tried_operator(node, trial),
            Kind::ConditionalExpression => {
                let choice = node.as_conditional_expression();
                let branch = if self.holds(choice.condition, trial)? { choice.when_true } else { choice.when_false };
                return self.tried(branch, trial);
            }
            Kind::ArrowFunction | Kind::FunctionExpression | Kind::RegularExpressionLiteral => Val::Object,
            Kind::Identifier | Kind::PropertyAccessExpression | Kind::ElementAccessExpression => {
                let value = self.tried_name(node, trial)?;
                // What a promise holds is not known.
                return (!is_awaited || value != Val::Object).then_some(value);
            }
            Kind::CallExpression => return self.tried_call(node, is_awaited, trial),
            _ => return None,
        })
    }

    fn tried_operator(&mut self, node: P<Node>, trial: &mut Trial) -> Option<Val> {
        let operation = node.as_binary_expression();
        let operator = operation.operator_token.kind();
        if tsrs_ast::is_assignment_operator(operator) {
            return None;
        }
        let left = self.tried(operation.left, trial)?;
        let is_left = match operator {
            Kind::AmpersandAmpersandToken => !left.is_true(),
            Kind::BarBarToken => left.is_true(),
            Kind::QuestionQuestionToken => !matches!(left, Val::Null | Val::Nothing),
            _ => false,
        };
        if is_left {
            return Some(left);
        }
        let right = self.tried(operation.right(), trial)?;
        let is_strict = matches!(operator, Kind::EqualsEqualsEqualsToken | Kind::ExclamationEqualsEqualsToken);
        Some(match (operator, left, right) {
            (Kind::AmpersandAmpersandToken | Kind::BarBarToken | Kind::QuestionQuestionToken, _, right) => right,
            (Kind::EqualsEqualsToken | Kind::EqualsEqualsEqualsToken, left, right) => {
                self.suggest_same(&left, operation.left, &right, operation.right(), trial);
                Val::Flag(left.equals(&right, is_strict)?)
            }
            (Kind::ExclamationEqualsToken | Kind::ExclamationEqualsEqualsToken, left, right) => {
                self.suggest_same(&left, operation.left, &right, operation.right(), trial);
                Val::Flag(!left.equals(&right, is_strict)?)
            }
            (Kind::LessThanToken, Val::Number(left), Val::Number(right)) => Val::Flag(left < right),
            (Kind::LessThanEqualsToken, Val::Number(left), Val::Number(right)) => Val::Flag(left <= right),
            (Kind::GreaterThanToken, Val::Number(left), Val::Number(right)) => Val::Flag(left > right),
            (Kind::GreaterThanEqualsToken, Val::Number(left), Val::Number(right)) => Val::Flag(left >= right),
            (Kind::PlusToken, Val::Number(left), Val::Number(right)) => Val::Number(left.checked_add(right)?),
            (Kind::MinusToken, Val::Number(left), Val::Number(right)) => Val::Number(left.checked_sub(right)?),
            (Kind::PlusToken, left, right) => Val::Text(written(left)? + &written(right)?),
            _ => return None,
        })
    }

    /// A part of the text that has to be the same as a written one: a text with that part is worth a try.
    fn suggest_same(&mut self, left: &Val, one: P<Node>, right: &Val, other: P<Node>, trial: &mut Trial) {
        for (value, node, wanted) in [(left, one, right), (right, other, left)] {
            if let (Val::Text(value), Val::Text(wanted)) = (value, wanted)
                && value != wanted
                && bare(node).kind() != Kind::TypeOfExpression
                && !self.is_input(node, trial)
            {
                self.suggest_part(wanted);
            }
        }
    }

    /// `wanted` as the first word, or as what a name ends with.
    fn suggest_part(&mut self, wanted: &str) {
        if wanted.starts_with('.') {
            self.probes.suggest_end(wanted);
        } else {
            self.probes.suggest_start(&format!("{wanted} "));
        }
    }

    /// Whether `node` is the input itself, unchanged.
    fn is_input(&mut self, node: P<Node>, trial: &mut Trial) -> bool {
        let Some(wanted) = &trial.input else { return false };
        let place = (node, self.scope);
        let passing = if let Some(&known) = self.inputs.get(&place) {
            known
        } else {
            let value = self.wanting(Vec::new(), |tracer| tracer.value(node));
            // What an earlier check keeps out does not get here.
            let passing = match value.first().map(|shape| &shape[..]) {
                Some([Part::Outside(found)])
                    if value.len() == 1 && found.form == Form::Same && found.is_same(wanted) =>
                {
                    found.passing
                }
                _ => 0,
            };
            self.inputs.insert(place, passing);
            passing
        };
        trial.is_used |= passing != 0;
        passing & bit(trial.index) != 0
    }

    /// What a variable or a field holds.
    fn tried_name(&mut self, node: P<Node>, trial: &mut Trial) -> Option<Val> {
        if node.kind() == Kind::Identifier {
            if node.text() == "undefined" {
                return Some(Val::Nothing);
            }
            if !trial.bound.is_empty() {
                let declaration = self.declaration(node).map(|(_, declaration)| declaration);
                let bound = trial.bound.iter().rev().find(|(name, _)| Some(*name) == declaration);
                if let Some((_, value)) = bound {
                    return Some(value.clone());
                }
            }
        }
        if self.is_input(node, trial) {
            return Some(Val::Text(trial.text.to_string()));
        }
        if node.kind() == Kind::Identifier {
            let folder = match node.text() {
                "__dirname" => Some(MODULE.to_string()),
                "__filename" => Some(format!("{MODULE}/{FILE}")),
                _ => None,
            };
            if let Some(folder) = folder.filter(|_| self.is_global(node, node.text())) {
                return Some(Val::Text(folder));
            }
            return self.tried_variable(node, trial);
        }
        let name = key(node);
        let object = inside(node)?;
        if bare(object).kind() == Kind::MetaProperty {
            return match name {
                "dirname" => Some(Val::Text(MODULE.to_string())),
                "filename" => Some(Val::Text(format!("{MODULE}/{FILE}"))),
                _ => None,
            };
        }
        match self.thing(node) {
            Some(Thing::Export(export)) if export.module == "path" && export.names == ["sep"] => {
                return Some(Val::Text("/".to_owned()));
            }
            // A field that gets its value in one place. Whether it has it yet matters for a setting, but not for a text.
            Some(Thing::Other(value, scope)) if value != node => {
                return self.within(scope, |tracer| tracer.tried(value, trial)).filter(is_constant);
            }
            Some(Thing::Made { by, members, .. }) if members.is_empty() && by != node => {
                return self.within(self.anywhere(), |tracer| tracer.tried(by, trial)).filter(is_constant);
            }
            _ => {}
        }
        match (self.tried(object, trial)?, name) {
            (Val::Text(text), "length") if text.is_ascii() => Some(Val::Number(text.len().try_into().ok()?)),
            (Val::List(list), "length") => Some(Val::Number(list.len().try_into().ok()?)),
            (Val::List(list), at) => Some(element(&list, at.parse().ok()?)),
            (Val::Text(text), at) if text.is_ascii() => {
                let one = text.chars().nth(at.parse().ok()?);
                Some(one.map_or(Val::Nothing, |one| Val::Text(one.to_string())))
            }
            _ => None,
        }
    }

    fn tried_variable(&mut self, name: P<Node>, trial: &mut Trial) -> Option<Val> {
        let (symbol, declaration) = self.declaration(name)?;
        if is_library(self.context, declaration) {
            return None;
        }
        let file = tsrs_ast::get_source_file_of_node(declaration);
        let is_here = file == tsrs_ast::get_source_file_of_node(name);
        match declaration.kind() {
            Kind::VariableDeclaration => {
                let value = declaration.initializer()?;
                let uses = self.uses(symbol, declaration);
                if !uses.is_constant() {
                    return None;
                }
                let scope = if is_here { self.scope } else { self.anywhere() };
                let value = self.within(scope, |tracer| tracer.tried(value, trial))?;
                let is_kept = match &value {
                    Val::List(_) => is_only_read(&uses),
                    // Another file has other folders.
                    Val::Text(text) => is_here || !text.contains([MODULE, FILE]),
                    _ => true,
                };
                is_kept.then_some(value)
            }
            Kind::BindingElement => {
                let pattern = declaration.parent().filter(|one| one.kind() == Kind::ArrayBindingPattern)?;
                let holder = pattern.parent().filter(|one| one.kind() == Kind::VariableDeclaration)?;
                let is_plain = declaration.as_binding_element().dot_dot_dot_token().is_none()
                    && self.uses(symbol, declaration).is_constant();
                let at = pattern.elements().iter().position(|&one| one == declaration)?;
                match self.tried(holder.initializer().filter(|_| is_plain)?, trial)? {
                    Val::List(list) => match (element(&list, at), declaration.initializer()) {
                        (Val::Nothing, Some(default)) => self.tried(default, trial),
                        (value, _) => Some(value),
                    },
                    _ => None,
                }
            }
            Kind::Parameter => {
                let function = declaration.parent()?;
                if declaration.as_parameter_declaration().dot_dot_dot_token().is_some()
                    || !self.uses(symbol, declaration).is_constant()
                {
                    return None;
                }
                let index = function.parameters().iter().position(|&one| one == declaration)?;
                let (call, scope) = self.frame_of(function)?;
                match argument(call, index) {
                    Argument::Written(value) => self.within(scope, |tracer| tracer.tried(value, trial)),
                    Argument::Missing if declaration.initializer().is_none() => Some(Val::Nothing),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn tried_call(&mut self, call: P<Node>, is_awaited: bool, trial: &mut Trial) -> Option<Val> {
        if self.is_input(call, trial) {
            return Some(Val::Text(trial.text.to_string()));
        }
        let callee = core(inside(call)?);
        let arguments = call.arguments();
        if is_access(callee) {
            let object = core(inside(callee)?);
            let name = key(callee);
            if object.kind() == Kind::Identifier {
                match (object.text(), name) {
                    ("console", _) if self.is_global(object, "console") => {
                        return arguments.iter().all(|&one| is_quiet(one)).then_some(Val::Nothing);
                    }
                    ("Number", "isNaN" | "isInteger" | "isSafeInteger" | "isFinite")
                        if self.is_global(object, "Number") =>
                    {
                        // Those that are no numbers are not followed.
                        let Val::Number(_) = self.tried(*arguments.first()?, trial)? else { return None };
                        return Some(Val::Flag(name != "isNaN"));
                    }
                    ("Number", "parseInt" | "parseFloat") if self.is_global(object, "Number") => {
                        return self.tried_number(name, arguments, trial);
                    }
                    ("process", "cwd") if self.is_global(object, "process") => {
                        return Some(Val::Text(HERE.to_string()));
                    }
                    ("Array", "isArray") if self.is_global(object, "Array") => {
                        return match self.tried(*arguments.first()?, trial)? {
                            Val::Object => None,
                            value => Some(Val::Flag(matches!(value, Val::List(_)))),
                        };
                    }
                    _ => {}
                }
            }
            if name == "test" && arguments.len() == 1 && self.is_method_of_platform(callee) {
                let text = self.tried(*arguments.first()?, trial)?;
                return Some(Val::Flag(self.is_match(object, &written(text)?)?));
            }
            if matches!(name, "includes" | "has" | "some" | "every" | "find" | "indexOf")
                && let Some(elements) = self.listed(object)
            {
                return self.tried_list(name, &elements, *arguments.first()?, trial);
            }
        } else if callee.kind() == Kind::Identifier {
            match callee.text() {
                "String" if self.is_global(callee, "String") => {
                    return Some(Val::Text(written(self.tried(*arguments.first()?, trial)?)?));
                }
                "Number" | "parseInt" | "parseFloat" if self.is_global(callee, callee.text()) => {
                    return self.tried_number(callee.text(), arguments, trial);
                }
                "isNaN" if self.is_global(callee, "isNaN") => {
                    let Val::Number(_) = self.tried(*arguments.first()?, trial)? else { return None };
                    return Some(Val::Flag(false));
                }
                "Boolean" if self.is_global(callee, "Boolean") => {
                    return Some(Val::Flag(self.holds(*arguments.first()?, trial)?));
                }
                _ => {}
            }
        }
        match self.thing(callee) {
            Some(Thing::Export(export)) => {
                if export.is("url", "fileURLToPath") {
                    let address = core(*arguments.first()?);
                    let is_own = is_access(address)
                        && key(address) == "url"
                        && inside(address).is_some_and(|object| bare(object).kind() == Kind::MetaProperty);
                    return is_own.then(|| Val::Text(format!("{MODULE}/{FILE}")));
                }
                if export.module != "path" || !matches!(export.names[..], [_] | ["posix", _]) {
                    return None;
                }
                let mut texts = Vec::new();
                for &argument in arguments {
                    match self.tried(argument, trial)? {
                        Val::Text(text) => texts.push(text),
                        _ => return None,
                    }
                }
                tried_path(export.name(), &texts)
            }
            Some(Thing::Function(function, _)) => self.tried_function(function, call, is_awaited, trial),
            _ if is_access(callee) && self.is_method_of_platform(callee) => {
                match self.tried(inside(callee)?, trial)? {
                    Val::Text(text) => self.tried_method(key(callee), &text, arguments, trial),
                    Val::List(list) => {
                        let elements: Vec<Val> = list.into_iter().map(Val::Text).collect();
                        self.tried_elements(key(callee), &elements, *arguments.first()?, trial)
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The number that a text begins with, or that it is. None if there is none.
    fn tried_number(&mut self, name: &str, arguments: &[P<Node>], trial: &mut Trial) -> Option<Val> {
        let (&first, rest) = arguments.split_first()?;
        if let [base, ..] = rest
            && self.tried(*base, trial)? != Val::Number(10)
        {
            return None;
        }
        let text = match self.tried(first, trial)? {
            Val::Text(text) => text,
            number @ Val::Number(_) => return Some(number),
            _ => return None,
        };
        let text = text.trim_start();
        let digits = text.find(|one: char| !one.is_ascii_digit()).unwrap_or(text.len());
        let (number, end) = text.split_at_checked(digits)?;
        if number.is_empty() {
            self.probes.suggest_start("1");
        }
        // The rest can belong to the number, as in `1.5`, `1e5` and `0x1`.
        if name == "Number" && !end.is_empty() || end.starts_with(['.', 'e', 'E', 'x', 'X']) {
            return None;
        }
        number.parse().ok().map(Val::Number)
    }

    /// What a method of `text` gives.
    pub(super) fn tried_method(
        &mut self,
        name: &str,
        text: &str,
        arguments: &[P<Node>],
        trial: &mut Trial,
    ) -> Option<Val> {
        let is_white = |one: char| one.is_ascii_whitespace() || one == '\u{b}';
        match (name, arguments) {
            ("toString" | "valueOf" | "normalize", []) => return Some(Val::Text(text.to_owned())),
            ("trim", []) => return Some(Val::Text(text.trim_matches(is_white).to_owned())),
            ("trimStart", []) => return Some(Val::Text(text.trim_start_matches(is_white).to_owned())),
            ("trimEnd", []) => return Some(Val::Text(text.trim_end_matches(is_white).to_owned())),
            ("toLowerCase", []) if text.is_ascii() => return Some(Val::Text(text.to_ascii_lowercase())),
            ("toUpperCase", []) if text.is_ascii() => return Some(Val::Text(text.to_ascii_uppercase())),
            ("match", &[expression]) => {
                return Some(if self.is_match(expression, text)? { Val::Object } else { Val::Null });
            }
            ("split", &[separator]) if core(separator).kind() == Kind::RegularExpressionLiteral => {
                let literal = core(separator).text();
                if !matches!(literal, "/\\s+/" | "/\\s/" | "/ +/" | "/ /") || !text.is_ascii() {
                    return None;
                }
                let is_space = |one: char| one == ' ' || literal.contains('s') && is_white(one);
                let mut words: Vec<&str> = text.split(is_space).collect();
                if literal.contains('+') {
                    // Several in a row count once, but one at either end leaves an empty text there.
                    let last = words.len().saturating_sub(1);
                    let mut at = 0_usize..;
                    words.retain(|word| at.next().is_some_and(|at| !word.is_empty() || at == 0 || at == last));
                }
                return Some(Val::List(words.into_iter().map(ToOwned::to_owned).collect()));
            }
            _ => {}
        }
        let &[argument] = arguments else { return None };
        Some(match (name, self.tried(argument, trial)?) {
            ("startsWith", Val::Text(wanted)) => {
                self.probes.suggest_start(&wanted);
                Val::Flag(starts_with(text, &wanted)?)
            }
            ("endsWith", Val::Text(wanted)) => {
                self.probes.suggest_end(&wanted);
                Val::Flag(ends_with(text, &wanted)?)
            }
            ("includes", Val::Text(wanted)) => {
                self.probes.suggest_within(&wanted);
                Val::Flag(contains(text, &wanted)?)
            }
            ("indexOf", Val::Text(wanted)) if text.is_ascii() => {
                self.probes.suggest_within(&wanted);
                Val::Number(text.find(&wanted).map_or(Some(-1), |at| i64::try_from(at).ok())?)
            }
            ("split", Val::Text(separator)) if !separator.is_empty() => {
                contains(text, &separator)?;
                Val::List(text.split(&separator).map(ToOwned::to_owned).collect())
            }
            ("charAt", Val::Number(at)) if text.is_ascii() => {
                let one = usize::try_from(at).ok().and_then(|at| text.chars().nth(at));
                Val::Text(one.map_or_else(String::new, String::from))
            }
            _ => return None,
        })
    }

    /// Whether the regular expression `expression` matches in `text`.
    fn is_match(&mut self, expression: P<Node>, text: &str) -> Option<bool> {
        let mut literal = core(expression);
        if literal.kind() != Kind::RegularExpressionLiteral {
            let Some(Thing::Other(value, _)) = self.thing(literal) else { return None };
            literal = core(value);
        }
        if literal.kind() != Kind::RegularExpressionLiteral {
            return None;
        }
        self.matched(literal, text)
    }

    /// The same for the literal itself.
    pub(super) fn matched(&mut self, literal: P<Node>, text: &str) -> Option<bool> {
        self.spend(literal.text().len() >> 4);
        let pattern = Pattern::read(literal.text())?;
        let is_match = pattern.matches(text)?;
        if !is_match {
            self.probes.suggest_start(&pattern.beginning());
            self.probes.suggest_end(&pattern.ending());
        }
        Some(is_match)
    }

    /// The elements of a list or a set that is written out and never changed.
    fn listed(&mut self, list: P<Node>) -> Option<Vec<P<Node>>> {
        let mut list = core(list);
        if list.kind() == Kind::Identifier {
            let (symbol, declaration) = self.declaration(list)?;
            if declaration.kind() != Kind::VariableDeclaration || is_library(self.context, declaration) {
                return None;
            }
            let statement = declaration.parent().and_then(|list| list.parent())?;
            let is_exported = tsrs_ast::has_syntactic_modifier(statement, ModifierFlags::Export);
            let uses = self.uses(symbol, declaration);
            if is_exported || !uses.is_constant() || !is_only_read(&uses) {
                return None;
            }
            list = core(declaration.initializer()?);
        }
        if list.kind() == Kind::NewExpression {
            let class = inside(list).map(core)?;
            let &[elements] = list.arguments() else { return None };
            if !self.is_global(class, "Set") {
                return None;
            }
            list = core(elements);
        }
        let elements = (list.kind() == Kind::ArrayLiteralExpression).then(|| list.elements())?;
        let is_plain = elements.len() <= ELEMENTS
            && elements.iter().all(|one| !matches!(one.kind(), Kind::SpreadElement | Kind::OmittedExpression));
        is_plain.then(|| elements.to_vec())
    }

    /// `list.name(argument)` for a list that is written out.
    fn tried_list(&mut self, name: &str, list: &[P<Node>], argument: P<Node>, trial: &mut Trial) -> Option<Val> {
        if matches!(name, "some" | "every" | "find") {
            // One after the other, because the first that is found ends it.
            for &one in list {
                let value = self.tried(one, trial)?;
                let answer = self.tried_elements(name, std::slice::from_ref(&value), argument, trial)?;
                if !matches!(
                    (name, &answer),
                    ("every", Val::Flag(true)) | ("some", Val::Flag(false)) | ("find", Val::Nothing)
                ) {
                    return Some(answer);
                }
            }
            return self.tried_elements(name, &[], argument, trial);
        }
        let wanted = self.tried(argument, trial)?;
        let is_part = !self.is_input(argument, trial);
        let mut place = None;
        for (at, &one) in list.iter().enumerate() {
            let value = self.tried(one, trial)?;
            if value.equals(&wanted, true)? {
                place = Some(at);
                break;
            }
            // Two are enough to find out what comes after the part.
            if let Val::Text(text) = &value
                && is_part
                && at < 2
            {
                self.suggest_part(text);
            }
        }
        Some(match name {
            "indexOf" => Val::Number(place.map_or(Some(-1), |at| i64::try_from(at).ok())?),
            _ => Val::Flag(place.is_some()),
        })
    }

    /// The same for a list whose elements are known.
    fn tried_elements(&mut self, name: &str, list: &[Val], argument: P<Node>, trial: &mut Trial) -> Option<Val> {
        if list.len() > ELEMENTS {
            return None;
        }
        if name == "includes" {
            let wanted = self.tried(argument, trial)?;
            for one in list {
                if one.equals(&wanted, true)? {
                    return Some(Val::Flag(true));
                }
            }
            return Some(Val::Flag(false));
        }
        let Some(Thing::Function(function, _)) = self.thing(argument) else { return None };
        for one in list {
            let is_yes = self.answer_to(function, one.clone(), trial)?.is_true();
            match name {
                "some" if is_yes => return Some(Val::Flag(true)),
                "every" if !is_yes => return Some(Val::Flag(false)),
                "find" if is_yes => return Some(one.clone()),
                "some" | "every" | "find" => {}
                _ => return None,
            }
        }
        match name {
            "some" | "every" => Some(Val::Flag(name == "every")),
            "find" => Some(Val::Nothing),
            _ => None,
        }
    }

    /// What a function that something else calls gives for `value`.
    pub(super) fn answer_to(&mut self, function: P<Node>, value: Val, trial: &mut Trial) -> Option<Val> {
        let &[parameter] = function.parameters() else { return None };
        let is_plain = parameter.name().is_some_and(|name| name.kind() == Kind::Identifier)
            && parameter.as_parameter_declaration().dot_dot_dot_token().is_none()
            && parameter.initializer().is_none()
            && !tsrs_ast::is_async_function(function);
        if !is_plain {
            return None;
        }
        let (symbol, _) = self.declaration(parameter.name()?)?;
        if !self.uses(symbol, parameter).is_constant() {
            return None;
        }
        trial.bound.push((parameter, value));
        let answer = self.tried_body(function, trial);
        trial.bound.pop();
        answer
    }

    /// What `function` of the project gives to `call`.
    fn tried_function(&mut self, function: P<Node>, call: P<Node>, is_awaited: bool, trial: &mut Trial) -> Option<Val> {
        if function.body_data().is_some_and(|body| body.asterisk_token.is_some()) {
            return None;
        }
        let scope = self.entering(function, call)?;
        let value = self.within(scope, |tracer| tracer.tried_body(function, trial))?;
        // Without `await` it is a promise, which is true whatever it holds.
        Some(if tsrs_ast::is_async_function(function) && !is_awaited { Val::Object } else { value })
    }

    fn tried_body(&mut self, function: P<Node>, trial: &mut Trial) -> Option<Val> {
        let body = function.body()?;
        if body.kind() != Kind::Block {
            return self.tried(body, trial);
        }
        match self.run(body, trial)? {
            End::Next => Some(Val::Nothing),
            End::Returned(value) => Some(value),
        }
    }

    /// How `statement` ends. None if it throws, leaves in another way, or does something that is not followed.
    pub(super) fn run(&mut self, statement: P<Node>, trial: &mut Trial) -> Option<End> {
        if trial.depth >= DEEPEST || !self.spend(1) {
            return None;
        }
        trial.depth = trial.depth.saturating_add(1);
        let end = self.run_inside(statement, trial);
        trial.depth = trial.depth.saturating_sub(1);
        end
    }

    fn run_inside(&mut self, statement: P<Node>, trial: &mut Trial) -> Option<End> {
        match statement.kind() {
            Kind::EmptyStatement
            | Kind::FunctionDeclaration
            | Kind::InterfaceDeclaration
            | Kind::TypeAliasDeclaration => {}
            Kind::Block => {
                for &one in statement.statements() {
                    match self.run(one, trial)? {
                        End::Next => {}
                        returned @ End::Returned(_) => return Some(returned),
                    }
                }
            }
            Kind::VariableStatement => {
                let list = statement.as_variable_statement().declaration_list();
                for &declaration in list.as_variable_declaration_list().declarations().nodes() {
                    let Some(value) = declaration.initializer() else { continue };
                    if !is_quiet(value) {
                        self.tried(value, trial)?;
                    }
                }
            }
            Kind::ExpressionStatement => {
                let value = bare(inside(statement)?);
                // `isGood && allow()` is another way to write `if`.
                let is_choice = value.kind() == Kind::ConditionalExpression
                    || value.kind() == Kind::BinaryExpression
                        && matches!(
                            value.as_binary_expression().operator_token.kind(),
                            Kind::AmpersandAmpersandToken | Kind::BarBarToken | Kind::QuestionQuestionToken
                        );
                if !is_quiet(value) {
                    if is_choice {
                        return None;
                    }
                    if self.tried(value, trial).is_none() && !self.goes_on(value, trial) {
                        return None;
                    }
                }
            }
            Kind::IfStatement => {
                let choice = statement.as_if_statement();
                let (then, other) = (Some(choice.then_statement()), choice.else_statement);
                let (taken, skipped) =
                    if self.holds(choice.expression(), trial)? { (then, other) } else { (other, then) };
                // What the other texts do instead can be what decides later on, as in `if (isGood) allowed = true`.
                if skipped.is_some_and(|skipped| !self.leaves(skipped) && !has_no_effect(skipped)) {
                    return None;
                }
                if let Some(taken) = taken {
                    return self.run(taken, trial);
                }
            }
            Kind::ThrowStatement => {
                let error = bare(inside(statement)?);
                trial.threw = match error.kind() {
                    Kind::NewExpression => error.arguments().iter().all(|&one| is_quiet(one)),
                    _ => is_quiet(error),
                };
                return None;
            }
            Kind::TryStatement => {
                let whole = statement.as_try_statement();
                if whole.finally_block.is_some() {
                    return None;
                }
                trial.threw = false;
                let end = self.run(whole.try_block, trial);
                if end.is_some() || !std::mem::take(&mut trial.threw) {
                    return end;
                }
                let block = whole.catch_clause?.as_catch_clause().block;
                return if has_no_effect(block) { Some(End::Next) } else { self.run(block, trial) };
            }
            Kind::ReturnStatement => {
                let value = match inside(statement) {
                    Some(value) => self.tried(value, trial)?,
                    None => Val::Nothing,
                };
                return Some(End::Returned(value));
            }
            Kind::ForOfStatement => return self.run_loop(statement, trial),
            _ => return None,
        }
        Some(End::Next)
    }

    /// The same for a loop over a list that is known.
    fn run_loop(&mut self, statement: P<Node>, trial: &mut Trial) -> Option<End> {
        let round = statement.as_for_in_or_of_statement();
        let variable = Some(round.initializer).filter(|one| one.kind() == Kind::VariableDeclarationList)?;
        let &variable = variable.as_variable_declaration_list().declarations().nodes().first()?;
        let is_plain = variable.name().is_some_and(|name| name.kind() == Kind::Identifier);
        let elements: Vec<Val> = match self.listed(round.expression).filter(|_| is_plain) {
            Some(elements) => elements.into_iter().map(|one| self.tried(one, trial)).collect::<Option<_>>()?,
            None if is_plain => match self.tried(round.expression, trial)? {
                Val::List(list) if list.len() <= ELEMENTS => list.into_iter().map(Val::Text).collect(),
                _ => return None,
            },
            None => return None,
        };
        for value in elements {
            trial.bound.push((variable, value));
            let end = self.run(round.statement, trial);
            trial.bound.pop();
            match end? {
                End::Next => {}
                returned @ End::Returned(_) => return Some(returned),
            }
        }
        Some(End::Next)
    }
}

impl Tracer<'_, '_> {
    /// Whether the code after a statement runs next although `value` in it has no answer: a check that fails in a promise
    /// nobody waits for, or an answer to the request, which does not end the function.
    fn goes_on(&mut self, value: P<Node>, trial: &mut Trial) -> bool {
        if !self.is_left_alone(value, trial).unwrap_or(false) && !self.is_answer(value).unwrap_or(false) {
            return false;
        }
        trial.threw = false;
        trial.goes_on_for_now = true;
        true
    }

    fn is_left_alone(&mut self, value: P<Node>, trial: &mut Trial) -> Option<bool> {
        let mut call = Some(value).filter(|value| value.kind() == Kind::CallExpression)?;
        let callee = core(inside(call)?);
        if is_access(callee) && matches!(key(callee), "catch" | "then" | "finally") {
            let is_quiet = call.arguments().iter().all(|&one| {
                tsrs_ast::is_function_like(one)
                    && one.body().is_some_and(|body| {
                        if body.kind() == Kind::Block {
                            has_no_effect(body)
                        } else {
                            is_printed(body) || is_quiet(body)
                        }
                    })
            });
            call = bare(inside(callee)?);
            if !is_quiet || call.kind() != Kind::CallExpression {
                return None;
            }
        }
        let Some(Thing::Function(function, _)) = self.thing(inside(call)?) else { return None };
        let is_generator = function.body_data().is_some_and(|body| body.asterisk_token.is_some());
        if is_generator || !tsrs_ast::is_async_function(function) || !call.arguments().iter().all(|&one| is_quiet(one))
        {
            return None;
        }
        let scope = self.entering(function, call)?;
        trial.threw = false;
        let end = self.within(scope, |tracer| tracer.tried_body(function, trial));
        Some(end.is_some() || trial.threw)
    }

    /// Whether `value` only answers a request, as in `response.status(400).send("no")`.
    fn is_answer(&mut self, value: P<Node>) -> Option<bool> {
        let mut node = value;
        if node.kind() == Kind::BinaryExpression {
            let assignment = node.as_binary_expression();
            if assignment.operator_token.kind() != Kind::EqualsToken || !is_quiet(assignment.right()) {
                return None;
            }
            node = Some(bare(assignment.left)).filter(|&target| is_access(target) && key(target) == "statusCode")?;
            node = bare(inside(node)?);
        }
        while node.kind() == Kind::CallExpression && self.spend(1) {
            let callee = bare(inside(node)?);
            let is_known = is_access(callee)
                && matches!(
                    key(callee),
                    "status"
                        | "sendStatus"
                        | "send"
                        | "json"
                        | "end"
                        | "type"
                        | "set"
                        | "setHeader"
                        | "writeHead"
                        | "write"
                )
                && node.arguments().iter().all(|&one| is_quiet(one));
            if !is_known {
                return None;
            }
            node = bare(inside(callee)?);
        }
        let (_, parameter) =
            Some(node).filter(|node| node.kind() == Kind::Identifier).and_then(|name| self.declaration(name))?;
        let function = parameter.parent().filter(|_| parameter.kind() == Kind::Parameter)?;
        if function.parameters().get(1) != Some(&parameter) {
            return None;
        }
        // What the library that calls the function gives to it, and not what its type says.
        let request = self.wanting(vec!["statusCode"], |tracer| tracer.entered(function, 0))?;
        let is_request = |part: &Part| matches!(part, Part::Outside(input) if matches!(input.what, What::HttpRequest | What::ExpressRequest(_)));
        Some(
            !request.is_empty()
                && self.gets_response(function)
                && request.iter().all(|shape| matches!(&shape[..], [part] if is_request(part))),
        )
    }
}

/// `console.log(...)` and the like, of something that cannot fail.
fn is_printed(value: P<Node>) -> bool {
    value.kind() == Kind::CallExpression
        && inside(value)
            .filter(|&callee| is_access(callee))
            .and_then(inside)
            .is_some_and(|object| object.kind() == Kind::Identifier && object.text() == "console")
        && value.arguments().iter().all(|&one| is_quiet(one))
}

/// Whether a statement does nothing but print.
fn has_no_effect(statement: P<Node>) -> bool {
    match statement.kind() {
        Kind::EmptyStatement => true,
        Kind::Block => statement.statements().iter().all(|&one| has_no_effect(one)),
        Kind::ExpressionStatement => inside(statement).is_some_and(|value| is_printed(value) || is_quiet(value)),
        _ => false,
    }
}

/// Whether nothing happens when `node` is evaluated, and it cannot fail because of what an input holds.
fn is_quiet(node: P<Node>) -> bool {
    let is_loud = |node: P<Node>| match node.kind() {
        Kind::CallExpression
        | Kind::NewExpression
        | Kind::AwaitExpression
        | Kind::YieldExpression
        | Kind::DeleteExpression
        | Kind::TaggedTemplateExpression
        | Kind::ElementAccessExpression
        | Kind::PostfixUnaryExpression
        | Kind::ClassExpression => true,
        Kind::PrefixUnaryExpression => {
            matches!(node.as_prefix_unary_expression().operator(), Kind::PlusPlusToken | Kind::MinusMinusToken)
        }
        Kind::BinaryExpression => tsrs_ast::is_assignment_operator(node.as_binary_expression().operator_token.kind()),
        _ => false,
    };
    if is_loud(node) {
        return false;
    }
    if tsrs_ast::is_function_like(node) {
        return true;
    }
    let mut found = false;
    below(node, &mut |one| {
        found |= is_loud(one);
        !found && !tsrs_ast::is_function_like(one)
    });
    !found
}

fn inside_type_of(node: P<Node>) -> Option<P<Node>> {
    let mut inner = None;
    node.for_each_child(&mut |child| {
        inner = Some(child);
        true
    });
    inner
}

/// Whether the list in a variable is only looked at, so that it stays what it is at first.
fn is_only_read(uses: &Uses) -> bool {
    uses.is_unchanged()
        && uses.reads.iter().all(|read| {
            let Some(parent) = read.whole.parent() else { return false };
            if !read.keys.is_empty() {
                return parent.kind() != Kind::CallExpression || inside(parent) != Some(read.whole);
            }
            match parent.kind() {
                Kind::PropertyAccessExpression => matches!(
                    key(parent),
                    "includes"
                        | "has"
                        | "some"
                        | "every"
                        | "indexOf"
                        | "join"
                        | "at"
                        | "slice"
                        | "map"
                        | "filter"
                        | "find"
                        | "forEach"
                        | "values"
                        | "keys"
                        | "entries"
                ),
                Kind::ForOfStatement | Kind::SpreadElement | Kind::TemplateSpan => true,
                Kind::VariableDeclaration => parent.name().is_some_and(|name| name.kind() == Kind::ArrayBindingPattern),
                _ => false,
            }
        })
}

fn is_constant(value: &Val) -> bool {
    matches!(value, Val::Text(_) | Val::Number(_))
}

fn element(list: &[String], at: usize) -> Val {
    list.get(at).map_or(Val::Nothing, |text| Val::Text(text.clone()))
}

/// `value` as it is written into a text.
fn written(value: Val) -> Option<String> {
    match value {
        Val::Text(text) => Some(text),
        Val::Number(number) => Some(number.to_string()),
        Val::Flag(flag) => Some(flag.to_string()),
        _ => None,
    }
}

const fn is_mark(one: char) -> bool {
    matches!(one, HERE | MODULE | ABOVE | FILE)
}

/// Whether there is something in `text` that is not known here.
fn is_open(text: &str) -> bool {
    text.contains(is_mark)
}

/// `text` for a message.
pub(super) fn shown(text: &str) -> String {
    let mut shown = String::new();
    let mut is_last = false;
    for one in text.chars() {
        if one == '\n' {
            shown.push_str("\\n");
        } else if !is_mark(one) {
            shown.push(one);
        } else if !is_last {
            shown.push_str("<folder>");
        }
        is_last = is_mark(one);
    }
    shown
}

fn is_same(one: &str, other: &str) -> Option<bool> {
    if one == other {
        return Some(true);
    }
    // A command is in no name of a folder.
    let is_apart = one.contains("$(") != other.contains("$(");
    (is_apart || !is_open(one) && !is_open(other)).then_some(false)
}

fn starts_with(text: &str, wanted: &str) -> Option<bool> {
    let is_it = text.starts_with(wanted);
    (is_it || !is_open(text) && !is_open(wanted)).then_some(is_it)
}

fn ends_with(text: &str, wanted: &str) -> Option<bool> {
    let is_it = text.ends_with(wanted);
    let known = text.rsplit(is_mark).next().unwrap_or(text);
    (is_it || !is_open(wanted) && (!is_open(text) || known.len() >= wanted.len())).then_some(is_it)
}

fn contains(text: &str, wanted: &str) -> Option<bool> {
    if text.contains(wanted) {
        return Some(true);
    }
    // Nobody calls a folder that a program is in by a name with these.
    let is_odd = wanted.contains("..") || wanted.contains(|one| ";&|`$<>*?!\"'(){}[]#%^\n\r\0".contains(one));
    let is_known = !is_open(text) || is_odd;
    (is_known && !is_open(wanted)).then_some(false)
}

fn is_absolute(path: &str) -> bool {
    path.starts_with('/') || path.starts_with(is_mark)
}

/// A path without `.`, `..` and repeated `/`, as Node.js gives it on a system with `/`.
fn normalized(path: &str) -> String {
    let is_from_root = path.starts_with('/');
    let mut parts: Vec<String> = Vec::new();
    for part in path.split('/').filter(|part| !matches!(*part, "" | ".")) {
        if part != ".." {
            parts.push(part.to_owned());
            continue;
        }
        match parts.last_mut() {
            Some(last) if last.ends_with([HERE, MODULE]) => last.insert(0, ABOVE),
            Some(last) if last != ".." => {
                parts.pop();
            }
            None if is_from_root => {}
            _ => parts.push(part.to_owned()),
        }
    }
    let is_folder = path.ends_with('/') && !parts.is_empty();
    let whole =
        format!("{}{}{}", if is_from_root { "/" } else { "" }, parts.join("/"), if is_folder { "/" } else { "" });
    if whole.is_empty() { ".".to_owned() } else { whole }
}

fn resolved(parts: &[String]) -> String {
    let mut whole = String::new();
    for part in parts.iter().rev().filter(|part| !part.is_empty()) {
        whole = if whole.is_empty() { part.clone() } else { format!("{part}/{whole}") };
        if is_absolute(&whole) {
            break;
        }
    }
    if !is_absolute(&whole) {
        whole = format!("{HERE}/{whole}");
    }
    let whole = normalized(&whole);
    if whole.len() > 1 { whole.trim_end_matches('/').to_owned() } else { whole }
}

/// What a function of `node:path` gives.
fn tried_path(name: &str, texts: &[String]) -> Option<Val> {
    let path = texts.first();
    Some(Val::Text(match (name, texts) {
        ("isAbsolute", [path]) => return Some(Val::Flag(is_absolute(path))),
        ("normalize", [path]) => normalized(path),
        ("resolve", _) => resolved(texts),
        ("join", _) => {
            let parts: Vec<&str> = texts.iter().map(String::as_str).filter(|part| !part.is_empty()).collect();
            normalized(&parts.join("/"))
        }
        ("basename" | "extname", [path]) => {
            let last = path.trim_end_matches('/').rsplit('/').next()?;
            if is_open(last) {
                return None;
            }
            match last.rfind('.').filter(|&at| last.bytes().take(at).any(|one| one != b'.')) {
                _ if name == "basename" => last.to_owned(),
                Some(at) => last.get(at..)?.to_owned(),
                None => String::new(),
            }
        }
        ("dirname", [_]) => {
            let path = path?.trim_end_matches('/');
            match path.rsplit_once('/') {
                Some(("", _)) => "/".to_owned(),
                Some((folder, _)) => folder.trim_end_matches('/').to_owned(),
                None if path.ends_with([HERE, MODULE]) => format!("{ABOVE}{path}"),
                None => ".".to_owned(),
            }
        }
        ("relative", [from, to]) => {
            let (from, to) = (resolved(std::slice::from_ref(from)), resolved(std::slice::from_ref(to)));
            let (from, to): (Vec<&str>, Vec<&str>) = (
                from.split('/').filter(|part| !part.is_empty()).collect(),
                to.split('/').filter(|part| !part.is_empty()).collect(),
            );
            let same = from.iter().zip(&to).take_while(|(one, other)| one == other).count();
            let (up, down) = (from.get(same..)?, to.get(same..)?);
            if up.iter().chain(down).any(|part| is_open(part)) {
                return None;
            }
            up.iter().map(|_| "..").chain(down.iter().copied()).collect::<Vec<_>>().join("/")
        }
        _ => return None,
    }))
}

#[cfg(test)]
mod tests {
    use super::{Val, contains, ends_with, is_same, resolved, shown, starts_with, tried_path};

    fn path(name: &str, parts: &[&str]) -> Option<String> {
        let parts: Vec<String> = parts.iter().map(|&part| part.to_owned()).collect();
        match tried_path(name, &parts)? {
            Val::Text(text) => Some(text),
            Val::Flag(flag) => Some(flag.to_string()),
            _ => None,
        }
    }

    #[test]
    fn paths_are_those_of_node() {
        // Each line was tried with Node.js, as `path.posix`.
        let cases: [(&str, &[&str], &str); 30] = [
            ("join", &["/a", "../b"], "/b"),
            ("join", &["/a", "/b"], "/a/b"),
            ("join", &["a", "", "b/"], "a/b/"),
            ("join", &["", ""], "."),
            ("join", &["a", "../../b"], "../b"),
            ("join", &["/a", "../../.."], "/"),
            ("join", &["a", "./b/.//c"], "a/b/c"),
            ("normalize", &["/a//b/../c/."], "/a/c"),
            ("normalize", &["../a/.."], ".."),
            ("normalize", &["a/.."], "."),
            ("normalize", &[""], "."),
            ("resolve", &["/a", "b", "../c/"], "/a/c"),
            ("resolve", &["/a", "/b"], "/b"),
            ("resolve", &["/"], "/"),
            ("resolve", &["/a", ""], "/a"),
            ("basename", &["/a/b.txt"], "b.txt"),
            ("basename", &["/a/b/"], "b"),
            ("basename", &["/"], ""),
            ("extname", &["/a.d/b"], ""),
            ("extname", &["a.b.txt"], ".txt"),
            ("extname", &[".profile"], ""),
            ("extname", &["a."], "."),
            ("extname", &[".."], ""),
            ("dirname", &["/a/b"], "/a"),
            ("dirname", &["/a"], "/"),
            ("dirname", &["a"], "."),
            ("relative", &["/a/b", "/a/c/d"], "../c/d"),
            ("relative", &["/a", "/a/b"], "b"),
            ("relative", &["/a", "/a"], ""),
            ("isAbsolute", &["a/b"], "false"),
        ];
        for (name, parts, expected) in cases {
            assert_eq!(path(name, parts).as_deref(), Some(expected), "{name} {parts:?}");
        }
    }

    #[test]
    fn folders_that_are_not_known_stay_apart() {
        let here = path("resolve", &["data"]).unwrap_or_default();
        assert_eq!(shown(&here), "<folder>/data");
        assert_eq!(starts_with(&format!("{here}/x"), &here), Some(true));
        assert_eq!(starts_with(&here, "/home"), None);
        assert_eq!(ends_with(&here, "/data"), Some(true));
        assert_eq!(ends_with(&here, ".txt"), Some(false));
        assert_eq!(ends_with(&here, "a/folder/data"), None);
        assert_eq!((contains(&here, ".."), contains(&here, "etc")), (Some(false), None));
        assert_eq!((is_same(&here, "/data"), is_same(&here, "/$(id)")), (None, Some(false)));
        let above = resolved(&["\u{e001}".to_owned(), "../..".to_owned()]);
        assert_eq!(above, "\u{e002}\u{e002}\u{e001}");
        assert_eq!(path("relative", &[&here, "/etc"]), None);
        assert_eq!(path("dirname", &["\u{e001}/\u{e003}"]).as_deref(), Some("\u{e001}"));
        assert_eq!(path("basename", &["\u{e001}"]), None);
    }
}
