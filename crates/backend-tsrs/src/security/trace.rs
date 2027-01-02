//! Follows a value back to what it is made of: fixed text, input from outside, or something that is not known.
//!
//! The answer is a list of shapes, one for each way in which the value can be made. A shape is a list of parts. What is
//! too much to tell apart becomes "not known", and never disappears: the inputs in it still count for the fingerprint.

use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use tsrs_ast::{FlowFlags, FlowNode, Kind, Node, SourceFile, Symbol, SymbolFlags};
use tsrs_core::P;
use tsrs_lint::rule::RuleContext;

use super::checks::is_inside;
use super::entry::What;
use super::judge::{ALL, Answers, Look, Probes};
use super::library::Thing;
use super::names::ByName;
use super::places::{Places, Seen};
use super::project::Project;
use super::{Cause, MAX_CALLS, MAX_DEPTH, MAX_PARTS, MAX_SHAPES, MAX_STEPS, MAX_TRIES, inside};
use crate::behavior::{bare, below};
use crate::promises::{Packages, is_from_platform};

/// How often an operation is looked at again because there are more texts to try.
const ROUNDS: usize = 3;

/// A key that is not written out, as in `list[index]`.
pub(super) const ANY_KEY: &str = "[]";

/// All ways in which a value can be made. Empty if nothing ever gives it one.
pub(super) type Value = Vec<Vec<Part>>;

/// A part of a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Part {
    /// Text or another value that the source fixes.
    Fixed(Around),
    /// The result of an operation that gives a number, a boolean or one of a few texts.
    Safe,
    Unknown,
    /// Input from outside.
    Outside(Rc<Input>),
    /// A list or an object that is written out, and where its elements get their values.
    Written(P<Node>, Scope),
    /// A list that is added to, with the parts of all its elements.
    List(Rc<Vec<Part>>),
    /// An object of which only one field is known.
    With(&'static str, Rc<Value>),
    /// Inputs that are too many to follow. Nothing is claimed about them.
    Rest(Rc<BTreeSet<String>>),
}

/// What a fixed text means for the input next to it, in a command line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Around {
    Nothing,
    /// Only words, so that what follows is not in quotes.
    Words,
    /// Something else, such as a quote.
    Marks,
    /// With a comment or a text for another program in it. What follows may not be read as a command at all.
    Unread,
}

/// Input from outside.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Input {
    pub(super) what: What,
    /// What it belongs to, such as "the MCP tool `ping`".
    pub(super) owner: Rc<str>,
    /// The names that lead to it, such as `query` and `host`.
    pub(super) keys: Vec<&'static str>,
    /// Where it enters the program.
    pub(super) place: P<Node>,
    /// The calls that it is passed on by, from the operation outward.
    pub(super) calls: Vec<P<Node>>,
    /// Which of the texts that are tried get through the checks on the way, one bit each. [`ALL`] if there are none.
    pub(super) passing: u64,
    pub(super) form: Form,
}

/// What is left of the text of an input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Form {
    /// It is the text that came in, but for spaces at both ends.
    Same,
    /// The whole text is in it, perhaps in small letters.
    Held,
    /// It can be a part of the text, or the text in another form.
    Cut,
}

impl Around {
    fn of(text: &str) -> Self {
        let is_plain = |one: char| one.is_ascii_alphanumeric() || " -_./:=@,+%".contains(one);
        let is_comment = |(at, _): (usize, &str)| {
            let before = text.get(..at).and_then(|before| before.chars().next_back());
            before.is_none_or(|one| one.is_whitespace() || one == ';')
        };
        if text.is_empty() {
            Self::Nothing
        } else if text.chars().all(is_plain) {
            Self::Words
        } else if text.contains("<<") || text.ends_with('\\') || text.match_indices('#').any(is_comment) {
            Self::Unread
        } else {
            Self::Marks
        }
    }
}

impl Input {
    /// Input that nothing has looked at.
    pub(super) const fn new(what: What, owner: Rc<str>, keys: Vec<&'static str>, place: P<Node>) -> Self {
        Self { what, owner, keys, place, calls: Vec::new(), passing: ALL, form: Form::Same }
    }

    /// Whether both came in as the same text.
    pub(super) fn is_same(&self, other: &Self) -> bool {
        self.place == other.place && self.keys == other.keys && self.what == other.what && self.owner == other.owner
    }

    /// In words: "input `host` of the MCP tool `ping`".
    pub(super) fn text(&self) -> String {
        if self.keys.is_empty() {
            return format!("input of {}", self.owner);
        }
        let keys: Vec<&str> = self.keys.iter().copied().filter(|&key| key != ANY_KEY).collect();
        format!("input `{}` of {}", keys.join("."), self.owner)
    }
}

/// Where an expression is evaluated.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct Scope {
    /// The call that gives the parameters their values. Without one, they can come from every caller.
    frame: Option<usize>,
    /// How many calls the value was followed through to get here.
    pub(super) calls: u8,
    /// How many wrappers of a handler it was followed through.
    pub(super) wrappers: u8,
    /// Whether a wrapped handler is looked at. What is not known for certain then counts as a check.
    pub(super) is_careful: bool,
    /// Which part of the value is asked for, as a position in [`Tracer::wants`].
    want: usize,
    /// The place that has to be reached for the value to do harm. A check between the place that reads the value and
    /// this one counts as well. None if only those before the read are of interest.
    pub(super) goal: Option<P<Node>>,
}

/// A call that a function is looked at for.
struct Frame {
    function: P<Node>,
    call: P<Node>,
    outer: Scope,
}

/// Something that is assigned to a variable after its declaration.
#[derive(Clone, Copy, Debug)]
pub(super) struct Write {
    pub(super) target: P<Node>,
    /// The new value, if it is a value of its own. None for anything that is not followed.
    value: Option<P<Node>>,
    /// Whether the value is added to the old one, as with `+=`.
    is_added: bool,
}

/// A place that reads a variable or something in it.
#[derive(Clone, Debug)]
pub(super) struct Read {
    pub(super) name: P<Node>,
    /// The whole of `name.a.b`, and the names in it.
    pub(super) whole: P<Node>,
    pub(super) keys: Vec<&'static str>,
}

/// How a variable is used in its file.
#[derive(Debug, Default)]
pub(super) struct Uses {
    pub(super) reads: Vec<Read>,
    writes: Vec<Write>,
    /// Assignments to something in it, as in `options.host = value`.
    pub(super) fields: Vec<(Read, Option<P<Node>>)>,
    /// `list.push(value)`.
    pub(super) pushes: Vec<P<Node>>,
}

/// The values that a class assigns to its fields, with the names of the fields.
pub(super) type Fields = Rc<Vec<(&'static str, P<Node>)>>;

/// Something that a file puts into an object that it did not make itself, such as a module.
#[derive(Clone, Copy, Debug)]
pub(super) struct Patch {
    pub(super) object: P<Node>,
    /// The name that it gets there. None if it can be any.
    pub(super) name: Option<&'static str>,
    /// What is put there. None if that is not written out.
    pub(super) value: Option<P<Node>>,
    /// Whether this happens every time that the file is loaded.
    pub(super) is_certain: bool,
}

pub(super) type Patches = Rc<Vec<Patch>>;

/// A function of a library, as one file sees it: the file, the module, the names that lead to the object, its own name.
pub(super) type Place = (P<SourceFile>, &'static str, Vec<&'static str>, &'static str);

/// What gives a variable the value that a place reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Definition {
    /// Its declaration, or whoever calls the function for a parameter.
    Declaration,
    /// An assignment, by its position in [`Uses::writes`].
    Write(usize),
}

pub(super) struct Tracer<'a, 'c> {
    pub(super) project: &'a Project,
    pub(super) packages: &'a mut Packages,
    pub(super) context: &'a mut RuleContext<'c>,
    left: usize,
    depth: usize,
    pub(super) scope: Scope,
    frames: Vec<Frame>,
    known_frames: Places<(P<Node>, P<Node>, Scope), usize>,
    wants: Vec<Rc<[&'static str]>>,
    known_wants: HashMap<Rc<[&'static str]>, usize>,
    values: Places<(P<Node>, Scope), Value>,
    /// The values that are being worked out, with their level.
    active: Places<(P<Node>, Scope), usize>,
    /// The outermost of them that was needed for the one that is worked out now.
    pub(super) lowest: usize,
    /// Values that lack what such an outer one adds. They are forgotten once that one is known.
    partial: Vec<(P<Node>, Scope)>,
    names: Places<P<SourceFile>, Rc<ByName>>,
    symbols: Places<P<Node>, Option<P<Symbol>>>,
    /// For each class, what its code assigns to the fields of `this`.
    pub(super) assigned: Places<P<Node>, Fields>,
    uses: Places<P<Symbol>, Rc<Uses>>,
    /// The files that call `require`, and whether they assign to it.
    replaced: Places<P<SourceFile>, bool>,
    pub(super) patched: Places<P<SourceFile>, Patches>,
    /// Where a file first replaces a function of a library for certain.
    pub(super) replacements: HashMap<Place, Option<P<Node>>>,
    pub(super) callers: Places<P<Node>, Rc<Vec<P<Node>>>>,
    pub(super) things: Places<(P<Node>, Scope), Option<Thing>>,
    /// What the checks at some place said to the texts that were tried there.
    pub(super) answers: Places<(Vec<Look>, Scope), Vec<Answers>>,
    /// Where the input that is tried now stands unchanged, and for which texts, one bit each.
    pub(super) inputs: Places<(P<Node>, Scope), u64>,
    /// All handlers of Express, once they are asked for.
    pub(super) routes: Option<Rc<Vec<super::routes::Registration>>>,
    pub(super) looking: Seen<(P<Node>, usize, Option<usize>)>,
    /// The functions around connections, and whether they read a certificate.
    pub(super) checking: Places<P<Node>, bool>,
    pub(super) probes: Probes,
    /// How many steps are left for trying checks. They come on top of the others, so that no file takes too many
    /// because of them. Without any, a check is not known to be weak.
    pub(super) tries: usize,
}

pub(super) fn unknown() -> Value {
    vec![vec![Part::Unknown]]
}

pub(super) fn safe() -> Value {
    vec![vec![Part::Safe]]
}

fn fixed(text: &str) -> Value {
    vec![vec![Part::Fixed(Around::of(text))]]
}

/// `node` without parentheses, assertions and `await`: none of them changes the text of a value.
pub(super) fn core(node: P<Node>) -> P<Node> {
    let mut node = bare(node);
    while node.kind() == Kind::AwaitExpression
        && let Some(inner) = inside(node)
    {
        node = bare(inner);
    }
    node
}

/// The name in `object.name` or `object["name"]`.
pub(super) fn key(access: P<Node>) -> &'static str {
    match access.kind() {
        Kind::PropertyAccessExpression => access.name().map_or(ANY_KEY, |name| name.text()),
        Kind::ElementAccessExpression => {
            let index = bare(access.as_element_access_expression().argument_expression);
            let is_written = matches!(
                index.kind(),
                Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral | Kind::NumericLiteral
            );
            if is_written { index.text() } else { ANY_KEY }
        }
        _ => ANY_KEY,
    }
}

pub(super) fn is_access(node: P<Node>) -> bool {
    matches!(node.kind(), Kind::PropertyAccessExpression | Kind::ElementAccessExpression)
}

/// Whether `node` is only written around `inner`.
fn is_wrapper(node: P<Node>) -> bool {
    matches!(
        node.kind(),
        Kind::ParenthesizedExpression
            | Kind::AsExpression
            | Kind::SatisfiesExpression
            | Kind::NonNullExpression
            | Kind::TypeAssertionExpression
    )
}

/// The longest `name.a.b` that starts with `name`, without a method that is called on it.
pub(super) fn read(name: P<Node>) -> Read {
    let mut read = Read { name, whole: name, keys: Vec::new() };
    let mut outer = name;
    while let Some(parent) = outer.parent() {
        if is_wrapper(parent) {
            outer = parent;
            continue;
        }
        let is_called = |node: P<Node>| {
            let mut node = node;
            while let Some(parent) = node.parent().filter(|&parent| is_wrapper(parent)) {
                node = parent;
            }
            node.parent().is_some_and(|call| call.kind() == Kind::CallExpression && inside(call) == Some(node))
        };
        if !is_access(parent) || inside(parent) != Some(outer) || is_called(parent) {
            break;
        }
        read.keys.push(key(parent));
        outer = parent;
        read.whole = parent;
    }
    read
}

/// What `function` returns. Empty if it only returns nothing.
pub(super) fn returned(function: P<Node>) -> Vec<P<Node>> {
    let Some(body) = function.body() else { return Vec::new() };
    if body.kind() != Kind::Block {
        return vec![body];
    }
    let mut found = Vec::new();
    below(body, &mut |node| {
        if node.kind() == Kind::ReturnStatement {
            found.extend(inside(node));
        }
        !tsrs_ast::is_function_like(node) && !tsrs_ast::is_class_like(node)
    });
    found
}

impl<'a, 'c> Tracer<'a, 'c> {
    pub(super) fn new(project: &'a Project, packages: &'a mut Packages, context: &'a mut RuleContext<'c>) -> Self {
        Self {
            project,
            packages,
            context,
            left: MAX_STEPS,
            depth: 0,
            scope: Scope::default(),
            frames: Vec::new(),
            known_frames: Places::default(),
            wants: vec![Rc::default()],
            known_wants: HashMap::new(),
            values: Places::default(),
            active: Places::default(),
            lowest: usize::MAX,
            partial: Vec::new(),
            names: Places::default(),
            symbols: Places::default(),
            assigned: Places::default(),
            uses: Places::default(),
            replaced: Places::default(),
            patched: Places::default(),
            replacements: HashMap::new(),
            callers: Places::default(),
            things: Places::default(),
            answers: Places::default(),
            inputs: Places::default(),
            routes: None,
            looking: Seen::default(),
            checking: Places::default(),
            probes: Probes::new(),
            tries: MAX_TRIES,
        }
    }

    /// Runs `work`, which tries checks, with the steps that there are for that. If they are not enough, the checks count as
    /// not known, and there are none left for others. Everything else goes on with the steps that it had.
    pub(super) fn trying<T>(&mut self, work: impl FnOnce(&mut Self) -> T) -> T {
        let before = self.left;
        let given = before.min(self.tries);
        self.left = given;
        let result = work(self);
        if self.is_spent() {
            self.tries = 0;
            // What was learned at the end may lack something.
            self.values.clear();
            self.names.clear();
            self.assigned.clear();
            self.uses.clear();
            self.replaced.clear();
            self.callers.clear();
            self.things.clear();
            self.checking.clear();
        } else {
            self.tries = self.tries.saturating_sub(given.saturating_sub(self.left));
        }
        self.left = before;
        result
    }

    /// Does `work` again as long as it finds more texts to try, a few times at most.
    pub(super) fn settled<T>(&mut self, work: impl Fn(&mut Self) -> T) -> T {
        let mut result = None;
        for _ in 0..ROUNDS {
            let known = self.probes.len();
            result = Some(work(self));
            if self.probes.len() == known {
                break;
            }
            self.values.clear();
            self.answers.values_mut().flatten().for_each(|one| one.keep(known));
        }
        result.unwrap_or_else(|| work(self))
    }

    /// Counts `steps`. False once there are none left.
    pub(super) fn spend(&mut self, steps: usize) -> bool {
        self.left = self.left.saturating_sub(steps);
        self.left > 0
    }

    pub(super) fn is_spent(&self) -> bool {
        self.left == 0
    }

    /// Runs `work` one level deeper. Too deep counts as out of budget, because the answer would not be complete.
    pub(super) fn nested<T>(&mut self, work: impl FnOnce(&mut Self) -> T) -> Option<T> {
        if self.depth >= MAX_DEPTH {
            self.left = 0;
        }
        if !self.spend(1) {
            return None;
        }
        self.depth = self.depth.saturating_add(1);
        let result = work(self);
        self.depth = self.depth.saturating_sub(1);
        Some(result)
    }

    /// Runs `work` in another scope.
    pub(super) fn within<T>(&mut self, scope: Scope, work: impl FnOnce(&mut Self) -> T) -> T {
        let before = std::mem::replace(&mut self.scope, scope);
        let result = work(self);
        self.scope = before;
        result
    }

    /// Runs `work` for the part of a value that `keys` lead to.
    pub(super) fn wanting<T>(&mut self, keys: Vec<&'static str>, work: impl FnOnce(&mut Self) -> T) -> T {
        let want = match self.known_wants.get(&keys[..]) {
            // The first one is for the whole value.
            _ if keys.is_empty() => 0,
            Some(&known) => known,
            None => {
                let (keys, next) = (Rc::<[_]>::from(keys), self.wants.len());
                self.wants.push(Rc::clone(&keys));
                self.known_wants.insert(keys, next);
                next
            }
        };
        self.within(Scope { want, ..self.scope }, work)
    }

    pub(super) fn wanted(&self) -> Rc<[&'static str]> {
        self.wants.get(self.scope.want).cloned().unwrap_or_default()
    }

    /// Either of two values.
    pub(super) fn either(&mut self, mut first: Value, second: Value) -> Value {
        self.spend(second.len());
        for shape in second {
            if !first.contains(&shape) {
                first.push(shape);
            }
        }
        fold(first)
    }

    /// One text after the other.
    fn joined(&mut self, first: Value, second: Value) -> Value {
        if first.is_empty() || second.is_empty() {
            return if first.is_empty() { second } else { first };
        }
        self.spend(first.len().saturating_mul(second.len()));
        let mut all = Vec::new();
        for start in &first {
            for end in &second {
                let mut shape = start.clone();
                for part in end {
                    add(&mut shape, part.clone());
                }
                if !all.contains(&shape) {
                    all.push(shape);
                }
            }
        }
        fold(all)
    }

    /// What `node` is made of.
    pub(super) fn value(&mut self, node: P<Node>) -> Value {
        let node = core(node);
        let place = (node, self.scope);
        if let Some(known) = self.values.get(&place) {
            let known = known.clone();
            self.spend(known.len().saturating_add(1));
            return known;
        }
        // A value that is made from itself, in a loop, adds nothing to what it is made from at first.
        if let Some(&level) = self.active.get(&place) {
            self.lowest = self.lowest.min(level);
            return Vec::new();
        }
        let (level, first) = (self.active.len(), self.partial.len());
        self.active.insert(place, level);
        let lowest = std::mem::replace(&mut self.lowest, usize::MAX);
        let value = self.nested(|tracer| tracer.evaluate(node)).unwrap_or_else(unknown);
        let value = fold(value.into_iter().map(limited).collect());
        self.active.remove(&place);
        if self.lowest < level {
            self.partial.push(place);
        } else {
            for place in self.partial.split_off(first) {
                self.values.remove(&place);
            }
            self.lowest = usize::MAX;
        }
        self.lowest = self.lowest.min(lowest);
        self.values.insert(place, value.clone());
        value
    }

    /// The same where only text matters, and not what is in an object.
    fn text(&mut self, node: P<Node>) -> Value {
        self.wanting(Vec::new(), |tracer| tracer.value(node))
    }

    fn evaluate(&mut self, node: P<Node>) -> Value {
        match node.kind() {
            Kind::StringLiteral
            | Kind::NoSubstitutionTemplateLiteral
            | Kind::NumericLiteral
            | Kind::BigIntLiteral
            | Kind::RegularExpressionLiteral => fixed(node.text()),
            Kind::TrueKeyword | Kind::FalseKeyword | Kind::NullKeyword => fixed("true"),
            Kind::TemplateExpression => {
                let template = node.as_template_expression();
                let mut whole = fixed(template.head().text());
                for span in template.template_spans().nodes() {
                    let span = span.as_template_span();
                    let part = self.text(span.expression());
                    whole = self.joined(whole, part);
                    whole = self.joined(whole, fixed(span.literal().text()));
                }
                whole
            }
            Kind::BinaryExpression => self.binary(node),
            Kind::ConditionalExpression => {
                let choice = node.as_conditional_expression();
                let (first, second) = (self.value(choice.when_true), self.value(choice.when_false));
                self.either(first, second)
            }
            Kind::PrefixUnaryExpression
            | Kind::PostfixUnaryExpression
            | Kind::TypeOfExpression
            | Kind::VoidExpression
            | Kind::DeleteExpression => safe(),
            Kind::Identifier | Kind::PropertyAccessExpression | Kind::ElementAccessExpression => self.place(node),
            Kind::ArrayLiteralExpression | Kind::ObjectLiteralExpression => vec![vec![Part::Written(node, self.scope)]],
            Kind::CallExpression => self.call(node),
            Kind::NewExpression => self.construction(node),
            _ => unknown(),
        }
    }

    fn binary(&mut self, node: P<Node>) -> Value {
        let operation = node.as_binary_expression();
        match operation.operator_token.kind() {
            Kind::PlusToken => {
                // Long sums are nested on the left, too deep to go down one by one.
                let (mut operands, mut left) = (vec![operation.right()], bare(operation.left));
                while left.kind() == Kind::BinaryExpression
                    && left.as_binary_expression().operator_token.kind() == Kind::PlusToken
                    && self.spend(1)
                {
                    operands.push(left.as_binary_expression().right());
                    left = bare(left.as_binary_expression().left);
                }
                let mut whole = self.text(left);
                for operand in operands.into_iter().rev() {
                    if self.is_spent() {
                        break;
                    }
                    let part = self.text(operand);
                    whole = self.joined(whole, part);
                }
                whole
            }
            Kind::BarBarToken | Kind::QuestionQuestionToken => {
                let (first, second) = (self.value(operation.left), self.value(operation.right()));
                self.either(first, second)
            }
            Kind::AmpersandAmpersandToken | Kind::CommaToken | Kind::EqualsToken => self.value(operation.right()),
            kind if tsrs_ast::is_assignment_operator(kind) => unknown(),
            // Arithmetic and comparisons.
            _ => safe(),
        }
    }

    /// The value of a name, or of what is in an object.
    fn place(&mut self, node: P<Node>) -> Value {
        let (mut root, mut keys) = (node, Vec::new());
        while is_access(root) && self.spend(1) {
            keys.push(key(root));
            let Some(object) = inside(root) else { return unknown() };
            root = core(object);
        }
        keys.reverse();
        let mut want = keys.clone();
        want.extend_from_slice(&self.wanted());
        if root.kind() == Kind::ThisKeyword {
            return match self.thing(node) {
                Some(Thing::Other(value, scope)) if value != node => {
                    let scope = Scope { want: self.scope.want, ..scope };
                    self.within(scope, |tracer| tracer.value(value))
                }
                _ => unknown(),
            };
        }
        let mut value = self.wanting(want, |tracer| {
            if root.kind() == Kind::Identifier { tracer.variable(root) } else { tracer.value(root) }
        });
        for key in keys {
            value = self.member(value, key);
        }
        value
    }

    /// What is under `key` in an object or a list.
    pub(super) fn member(&mut self, value: Value, key: &'static str) -> Value {
        let mut all = Vec::new();
        for shape in value {
            let found = match &shape[..] {
                _ if key == "length" => safe(),
                [Part::Outside(input)] => self.input_member(input, key),
                [Part::Written(node, scope)] => self.written_member(*node, *scope, key),
                [Part::With(field, value)] if *field == key => value.as_ref().clone(),
                [Part::List(parts)] => {
                    // Which element it is may not matter, if all of them are the same.
                    if parts.iter().all(|part| matches!(part, Part::Outside(_))) { each(parts) } else { unknown() }
                }
                _ => unknown(),
            };
            all = self.either(all, found);
        }
        all
    }

    fn written_member(&mut self, node: P<Node>, scope: Scope, key: &'static str) -> Value {
        let rest = self.wants.get(scope.want).and_then(|want| want.split_first());
        let rest = rest.filter(|&(first, _)| *first == key).map_or_else(Vec::new, |(_, rest)| rest.to_vec());
        if node.kind() == Kind::ArrayLiteralExpression {
            let element = key.parse().ok().and_then(|index: usize| {
                let before = node.elements().get(..=index)?;
                let is_plain = before.iter().all(|element| element.kind() != Kind::SpreadElement);
                before.last().copied().filter(|_| is_plain)
            });
            return element.map_or_else(unknown, |element| {
                self.within(scope, |tracer| tracer.wanting(rest, |tracer| tracer.value(element)))
            });
        }
        for &property in node.properties().iter().rev() {
            if !self.spend(1) {
                return unknown();
            }
            if property.kind() == Kind::SpreadAssignment {
                let Some(source) = inside(property) else { return unknown() };
                let inner = self.within(scope, |tracer| tracer.value(source));
                let found = self.member(inner, key);
                if !found.is_empty() {
                    return found;
                }
                continue;
            }
            let Some(name) = property.name() else { return unknown() };
            if name.kind() == Kind::ComputedPropertyName {
                return unknown();
            }
            if name.text() != key {
                continue;
            }
            return self.within(scope, |tracer| {
                tracer.wanting(rest, |tracer| match property.kind() {
                    Kind::PropertyAssignment => {
                        property.initializer().map_or_else(unknown, |value| tracer.value(value))
                    }
                    Kind::ShorthandPropertyAssignment => tracer.variable(name),
                    _ => unknown(),
                })
            });
        }
        Vec::new()
    }

    /// The parts of all elements of a list, as one shape.
    fn elements(&mut self, value: Value) -> Vec<Part> {
        let mut all = Vec::new();
        for part in value.into_iter().flatten() {
            match part {
                Part::Written(list, scope) if list.kind() == Kind::ArrayLiteralExpression => {
                    for &element in list.elements() {
                        if !self.spend(1) {
                            return vec![Part::Unknown];
                        }
                        let inner = inside(element).filter(|_| element.kind() == Kind::SpreadElement);
                        let value = self.within(scope, |tracer| tracer.value(inner.unwrap_or(element)));
                        let parts =
                            if inner.is_some() { self.elements(value) } else { value.into_iter().flatten().collect() };
                        for part in parts {
                            add(&mut all, part);
                        }
                    }
                }
                Part::List(parts) => parts.iter().cloned().for_each(|part| add(&mut all, part)),
                Part::Outside(input) => {
                    let found = self.input_member(&input, ANY_KEY);
                    found.into_iter().flatten().for_each(|part| add(&mut all, part));
                }
                other @ Part::Rest(_) => add(&mut all, other),
                _ => add(&mut all, Part::Unknown),
            }
        }
        all
    }

    /// Any element of a list, as a loop over it sees it.
    pub(super) fn element(&mut self, list: Value) -> Value {
        let parts = self.elements(list);
        fold(each(&parts))
    }

    /// What the variable `name` holds where it is read there.
    fn variable(&mut self, name: P<Node>) -> Value {
        if name.text() == "undefined" {
            return Vec::new();
        }
        let Some((symbol, declaration)) = self.declaration(name) else { return unknown() };
        let is_here = |node| tsrs_ast::get_source_file_of_node(node) == tsrs_ast::get_source_file_of_node(name);
        if !is_here(declaration) {
            // A constant of another file. Nothing from outside is known when a file is loaded.
            let is_constant = declaration.kind() == Kind::VariableDeclaration && tsrs_ast::is_var_const(declaration);
            return match if is_constant { declaration.initializer() } else { None } {
                Some(value) if !is_library(self.context, declaration) => {
                    self.within(self.anywhere(), |tracer| tracer.value(value))
                }
                _ => unknown(),
            };
        }
        // From here on, this place is what a check has to come before.
        if self.scope.goal.is_some_and(|goal| is_inside(name, goal)) {
            let scope = Scope { goal: Some(name), ..self.scope };
            return self.within(scope, |tracer| tracer.variable_here(name, symbol, declaration));
        }
        self.variable_here(name, symbol, declaration)
    }

    fn variable_here(&mut self, name: P<Node>, symbol: P<Symbol>, declaration: P<Node>) -> Value {
        let uses = self.uses(symbol, declaration);
        let keys = self.wanted();
        if self.is_changed_later(name, &keys, &uses, declaration) {
            return unknown();
        }
        let (mut whole, mut added) = (Vec::new(), Vec::new());
        let (mut open, mut done) = (vec![name], Seen::default());
        while let Some(place) = open.pop() {
            let definitions = self.definitions(place, &uses, declaration);
            let looks = self.looks_before(place, &keys, &definitions, &uses, declaration);
            if looks.as_ref().is_none_or(|looks| !looks.is_empty()) {
                let value = self.looked_at(&looks.unwrap_or_default(), &keys, &definitions, &uses, declaration);
                whole = self.either(whole, value);
                continue;
            }
            for definition in definitions {
                if !done.insert(definition) || !self.spend(1) {
                    continue;
                }
                let value = match definition {
                    Definition::Declaration => self.declared(declaration),
                    Definition::Write(index) => match uses.writes.get(index) {
                        Some(&Write { target, value: Some(value), is_added: true }) => {
                            open.push(target);
                            added.push(value);
                            continue;
                        }
                        Some(&Write { value: Some(value), .. }) => self.value(value),
                        _ => unknown(),
                    },
                };
                whole = self.either(whole, value);
            }
        }
        // What is added may be added on some ways only, and more than once. Where it stands does not matter to a shell.
        for value in added.into_iter().rev() {
            let parts = self.text(value).into_iter().flatten().collect();
            let end = fold(vec![limited(parts)]);
            whole = self.joined(whole, end);
        }
        self.changed(name, whole, &keys, &uses)
    }

    /// What gets through `looks`, for a variable with one of `definitions`. Not known if there are none, which stands for
    /// too many.
    fn looked_at(
        &mut self,
        looks: &[Look],
        keys: &[&'static str],
        definitions: &[Definition],
        uses: &Uses,
        declaration: P<Node>,
    ) -> Value {
        let mut whole = Vec::new();
        for &definition in definitions {
            let value = match definition {
                Definition::Declaration => self.declared(declaration),
                Definition::Write(_) => match uses.written(definition) {
                    Some(value) => self.value(value),
                    None => unknown(),
                },
            };
            whole = self.either(whole, value);
        }
        if looks.is_empty() { unknown() } else { self.judged(whole, keys, looks) }
    }

    /// `value` with what is assigned to its fields or added to it as a list, before it is read as `name`.
    fn changed(&mut self, name: P<Node>, value: Value, keys: &[&'static str], uses: &Uses) -> Value {
        let mut value = value;
        let pushes: Vec<P<Node>> =
            uses.pushes.iter().copied().filter(|&push| self.is_before(push, name, None)).collect();
        if !pushes.is_empty() {
            let mut parts = self.elements(value);
            for argument in pushes.iter().flat_map(|push| push.arguments()) {
                let inner = inside(*argument).filter(|_| argument.kind() == Kind::SpreadElement);
                let added = self.text(inner.unwrap_or(*argument));
                let added = if inner.is_some() { self.elements(added) } else { added.into_iter().flatten().collect() };
                for part in added {
                    add(&mut parts, part);
                }
            }
            value = vec![vec![Part::List(Rc::new(limited(parts)))]];
        }
        for (field, assigned) in &uses.fields {
            let is_related = field.keys.iter().zip(keys).all(|(one, other)| one == other || *one == ANY_KEY);
            if !is_related || !self.is_before(field.name, name, None) {
                continue;
            }
            // Only one field of what is asked for, or a field of a field.
            if field.keys.len() != 1 || keys.is_empty() || field.keys == [ANY_KEY] {
                return unknown();
            }
            value = match (assigned, field.keys.first()) {
                (Some(assigned), Some(&key)) => {
                    let rest = keys.get(1..).unwrap_or_default().to_vec();
                    let new = self.wanting(rest, |tracer| tracer.value(*assigned));
                    let old = if is_certain(field.name, name) { Vec::new() } else { self.member(value, key) };
                    let known = self.either(old, new);
                    vec![vec![Part::With(key, Rc::new(known))]]
                }
                _ => return unknown(),
            };
        }
        value
    }

    /// What a declaration gives to its variable.
    fn declared(&mut self, declaration: P<Node>) -> Value {
        match declaration.kind() {
            Kind::VariableDeclaration => {
                if let Some(value) = declaration.initializer() {
                    return self.value(value);
                }
                match declaration.parent().and_then(|list| list.parent()) {
                    Some(statement) if statement.kind() == Kind::ForOfStatement => self.looped(statement),
                    Some(statement) if statement.kind() == Kind::ForInStatement => unknown(),
                    Some(clause) if clause.kind() == Kind::CatchClause => unknown(),
                    _ if declaration.parent().is_some_and(|parent| parent.kind() == Kind::CatchClause) => unknown(),
                    _ => Vec::new(),
                }
            }
            Kind::Parameter => self.parameter(declaration),
            Kind::BindingElement => self.taken_out(declaration),
            _ => unknown(),
        }
    }

    fn looped(&mut self, statement: P<Node>) -> Value {
        let list = statement.as_for_in_or_of_statement().expression;
        let list = self.wanting(Vec::new(), |tracer| tracer.value(list));
        self.element(list)
    }

    /// The value of `name` in `const { name } = object`.
    fn taken_out(&mut self, element: P<Node>) -> Value {
        let Some(pattern) = element.parent() else { return unknown() };
        let Some(holder) = pattern.parent() else { return unknown() };
        let is_rest = element.as_binding_element().dot_dot_dot_token().is_some();
        let key = if pattern.kind() == Kind::ArrayBindingPattern {
            let position = pattern.elements().iter().position(|&one| one == element);
            position.and_then(|at| ["0", "1", "2", "3"].get(at)).copied().unwrap_or(ANY_KEY)
        } else {
            match element.property_name_or_name() {
                Some(name) if name.kind() != Kind::ComputedPropertyName => name.text(),
                _ => return unknown(),
            }
        };
        let mut want = if is_rest { Vec::new() } else { vec![key] };
        want.extend_from_slice(&self.wanted());
        let object = self.wanting(want, |tracer| tracer.declared(holder));
        let value = if is_rest {
            // The rest of an input is input, without what the pattern takes out. Of anything else, and of the rest as a
            // whole, it is not followed what is left.
            let is_input = object.iter().all(|shape| matches!(&shape[..], [Part::Outside(_)]));
            match self.wanted().first() {
                Some(first) if is_taken(pattern, first) => Vec::new(),
                Some(_) if is_input => object,
                _ => unknown(),
            }
        } else {
            self.member(object, key)
        };
        match element.initializer() {
            Some(other) => {
                let other = self.value(other);
                self.either(value, other)
            }
            None => value,
        }
    }

    /// The value of a parameter: from the call that is looked at, from a library that calls the function, or from every
    /// caller in the project.
    fn parameter(&mut self, parameter: P<Node>) -> Value {
        let Some(function) = parameter.parent().filter(|&parent| tsrs_ast::is_function_like(parent)) else {
            return unknown();
        };
        let Some(index) = function.parameters().iter().position(|&one| one == parameter) else { return unknown() };
        if parameter.as_parameter_declaration().dot_dot_dot_token().is_some() {
            return self.further(function, index);
        }
        let default = parameter.initializer();
        if let Some((call, scope)) = self.frame_of(function) {
            return self.within(scope, |tracer| tracer.given(argument(call, index), default));
        }
        let mut value = self.entered(function, index).unwrap_or_default();
        let is_followed = self.scope.calls < MAX_CALLS;
        let callers = self.callers(function);
        for &call in callers.iter() {
            if !self.spend(1) || !is_followed {
                return self.either(value, unknown());
            }
            if self.is_in_wrapper(call) {
                continue;
            }
            let scope = Scope { goal: self.scope.goal.map(|_| call), ..self.one_call_out() };
            let mut given = self.within(scope, |tracer| tracer.given(argument(call, index), default));
            for part in given.iter_mut().flatten() {
                pass(part, call);
            }
            value = self.either(value, given);
        }
        if value.is_empty() { unknown() } else { value }
    }

    /// The list that `...parameter` holds: all arguments from `index` on.
    fn further(&mut self, function: P<Node>, index: usize) -> Value {
        let calls: Vec<(P<Node>, Scope)> = match self.frame_of(function) {
            Some(call) => vec![call],
            None if self.scope.calls < MAX_CALLS => {
                let goal = self.scope.goal;
                let scope = self.one_call_out();
                let within = |call| (call, Scope { goal: goal.map(|_| call), ..scope });
                self.callers(function).iter().map(|&call| within(call)).collect()
            }
            None => Vec::new(),
        };
        let mut all = Vec::new();
        for (call, scope) in calls {
            let mut parts = Vec::new();
            for &argument in call.arguments().iter().skip(index) {
                if !self.spend(1) || argument.kind() == Kind::SpreadElement {
                    return unknown();
                }
                for mut part in self.within(scope, |tracer| tracer.text(argument)).into_iter().flatten() {
                    if scope.frame.is_none() {
                        pass(&mut part, call);
                    }
                    add(&mut parts, part);
                }
            }
            all = self.either(all, vec![vec![Part::List(Rc::new(parts))]]);
        }
        if all.is_empty() { unknown() } else { all }
    }

    fn given(&mut self, argument: Argument, default: Option<P<Node>>) -> Value {
        match (argument, default) {
            (Argument::Written(value), _) | (Argument::Missing, Some(value)) => self.value(value),
            (Argument::Missing, None) => Vec::new(),
            (Argument::Unclear, _) => unknown(),
        }
    }

    /// What `function` of the project returns to `call`.
    pub(super) fn result(&mut self, function: P<Node>, call: P<Node>) -> Value {
        let is_generator = function.body_data().is_some_and(|body| body.asterisk_token.is_some());
        let Some(scope) = self.entering(function, call).filter(|_| !is_generator) else { return unknown() };
        let mut all = Vec::new();
        for value in returned(function) {
            let scope = Scope { goal: self.scope.goal.map(|_| value), ..scope };
            let value = self.within(scope, |tracer| tracer.value(value));
            all = self.either(all, value);
        }
        if all.is_empty() { unknown() } else { all }
    }

    /// The scope in which `function` runs for `call`. None after too many calls.
    pub(super) fn entering(&mut self, function: P<Node>, call: P<Node>) -> Option<Scope> {
        if self.scope.calls >= MAX_CALLS {
            return None;
        }
        Some(Scope { calls: self.scope.calls.saturating_add(1), ..self.framed(function, call) })
    }

    /// The scope in which what `wrapper` makes for `call` runs.
    pub(super) fn entering_wrapper(&mut self, wrapper: P<Node>, call: P<Node>) -> Scope {
        Scope { wrappers: self.scope.wrappers.saturating_add(1), is_careful: true, ..self.framed(wrapper, call) }
    }

    fn framed(&mut self, function: P<Node>, call: P<Node>) -> Scope {
        let outer = self.scope;
        let frame = *self.known_frames.entry((function, call, outer)).or_insert_with(|| {
            self.frames.push(Frame { function, call, outer });
            self.frames.len().saturating_sub(1)
        });
        Scope { frame: Some(frame), goal: None, ..outer }
    }

    /// Which call gives the parameters their values.
    pub(super) fn frame(&self) -> Option<usize> {
        self.scope.frame
    }

    /// The scope of the caller, if `function` is looked at for one call.
    pub(super) fn frame_of(&self, function: P<Node>) -> Option<(P<Node>, Scope)> {
        let mut frame = self.scope.frame.and_then(|frame| self.frames.get(frame));
        while let Some(found) = frame {
            if found.function == function {
                let goal = self.scope.goal.and(found.outer.goal);
                return Some((found.call, Scope { frame: found.outer.frame, goal, ..self.scope }));
            }
            frame = found.outer.frame.and_then(|frame| self.frames.get(frame));
        }
        None
    }

    /// The same place, where the value as a whole is asked for.
    pub(super) fn unwanted(&self) -> Scope {
        Scope { want: 0, goal: None, ..self.scope }
    }

    /// The place of any caller.
    pub(super) fn one_call_out(&self) -> Scope {
        Scope { frame: None, calls: self.scope.calls.saturating_add(1), goal: None, ..self.scope }
    }

    /// The same place, for a value that does harm once `goal` is reached, or for one that is of interest right here.
    pub(super) fn aiming_at(&self, goal: Option<P<Node>>) -> Scope {
        Scope { goal, ..self.scope }
    }

    /// Any call, for a handler that is wrapped.
    pub(super) fn carefully(&self) -> Scope {
        Scope { is_careful: true, ..self.anywhere() }
    }

    /// Forgets the call that is looked at.
    pub(super) fn anywhere(&self) -> Scope {
        Scope { frame: None, goal: None, ..self.scope }
    }

    /// The variable or function that `name` stands for, and its declaration. A name that is imported from another file of
    /// the project stands for what that file declares.
    pub(super) fn declaration(&mut self, name: P<Node>) -> Option<(P<Symbol>, P<Node>)> {
        self.spend(1);
        let mut symbol = self.symbol(name)?;
        if symbol.flags().intersects(SymbolFlags::Alias) {
            symbol = self.context.checker.get_aliased_symbol(symbol);
        }
        Some((symbol, symbol.value_declaration()?))
    }

    /// What `name` stands for in its file.
    pub(super) fn symbol(&mut self, name: P<Node>) -> Option<P<Symbol>> {
        if name.kind() != Kind::Identifier {
            return None;
        }
        // The compiler goes through all scopes around the name each time.
        if let Some(&known) = self.symbols.get(&name) {
            return known;
        }
        let found = self.context.checker.get_symbol_at_location_exported(name).and_then(|symbol| {
            // `{ host }` as a property: the variable, not the property.
            let shorthand = name.parent().filter(|parent| parent.kind() == Kind::ShorthandPropertyAssignment);
            match shorthand {
                Some(property) => self.context.checker.get_shorthand_assignment_value_symbol(Some(property)),
                None => Some(symbol),
            }
        });
        self.symbols.insert(name, found);
        found
    }

    /// Whether `value` is the global called `name`.
    pub(super) fn is_global(&mut self, value: P<Node>, name: &str) -> bool {
        value.kind() == Kind::Identifier
            && value.text() == name
            && self.symbol(value).is_some_and(|symbol| is_from_platform(symbol, self.context.program))
    }

    /// The function that `node` is in, or its file. Every eight levels up are a step.
    pub(super) fn unit(&mut self, node: P<Node>) -> Option<P<Node>> {
        let mut levels = 0_usize;
        let mut outer = node.parent();
        while let Some(one) = outer {
            levels = levels.saturating_add(1);
            if tsrs_ast::is_function_like(one) || one.kind() == Kind::SourceFile {
                break;
            }
            outer = one.parent();
        }
        self.spend(levels.div_ceil(8));
        outer
    }

    /// Whether the file of `callee` puts another function in the place of `require`.
    pub(super) fn is_require_replaced(&mut self, callee: P<Node>) -> bool {
        let Some(file) = tsrs_ast::get_source_file_of_node(callee) else { return false };
        if let Some(&known) = self.replaced.get(&file) {
            return known;
        }
        let symbol = self.symbol(callee);
        let names = self.names_in(file);
        let is_replaced = names.get("require").any(|name| {
            self.spend(1);
            name.text() == "require" && tsrs_ast::is_assignment_target(name) && self.symbol(name) == symbol
        });
        self.replaced.insert(file, is_replaced);
        is_replaced
    }

    /// The names in a file that can stand for a variable, by their text.
    pub(super) fn names_in(&mut self, file: P<SourceFile>) -> Rc<ByName> {
        if let Some(known) = self.names.get(&file) {
            return Rc::clone(known);
        }
        // About one name in 32 bytes, so that the list rarely has to grow.
        let mut names = ByName::with_capacity(file.text().len() >> 5);
        let mut nodes = 0_usize;
        below(file.as_node(), &mut |node| {
            nodes = nodes.saturating_add(1);
            if node.kind() == Kind::Identifier {
                if !is_property(node) {
                    names.add(node.text(), node);
                }
                return false;
            }
            !tsrs_ast::is_type_node(node)
        });
        // Reading a node is much less work than any other step.
        self.spend(nodes.checked_div(16).unwrap_or(nodes));
        let names = Rc::new(names.sorted());
        self.names.insert(file, Rc::clone(&names));
        names
    }

    /// How a variable is used in the file that declares it.
    pub(super) fn uses(&mut self, symbol: P<Symbol>, declaration: P<Node>) -> Rc<Uses> {
        if let Some(known) = self.uses.get(&symbol) {
            return Rc::clone(known);
        }
        let mut uses = Uses::default();
        let own = declaration.name();
        let file = tsrs_ast::get_source_file_of_node(declaration);
        if let (Some(file), Some(own)) = (file, own.filter(|own| own.kind() == Kind::Identifier)) {
            let names = self.names_in(file);
            for name in names.get(own.text()).filter(|name| name.text() == own.text()) {
                if !self.spend(1) {
                    break;
                }
                if name != own && self.symbol(name) == Some(symbol) {
                    uses.add(name);
                }
            }
        }
        let uses = Rc::new(uses);
        self.uses.insert(symbol, Rc::clone(&uses));
        uses
    }

    /// Whether `place` is in a function that is handed on, and what it reads changes further down. When that function
    /// runs decides which value it sees, and nobody can tell from the source.
    pub(super) fn is_changed_later(
        &mut self,
        place: P<Node>,
        keys: &[&'static str],
        uses: &Uses,
        declaration: P<Node>,
    ) -> bool {
        let home = self.unit(declaration);
        let (mut outer, mut is_handed_on) = (place, false);
        while let Some(function) = self.unit(outer).filter(|&unit| Some(unit) != home) {
            if function.kind() == Kind::SourceFile || !self.spend(1) {
                return false;
            }
            is_handed_on |= !self.runs_at_once(function);
            outer = function;
        }
        if !is_handed_on {
            return false;
        }
        let is_same = |field: &Read| field.keys.iter().zip(keys).all(|(one, other)| one == other || *one == ANY_KEY);
        let fields = uses.fields.iter().filter(|(field, _)| is_same(field)).map(|(field, _)| field.name);
        let changes: Vec<P<Node>> =
            uses.writes.iter().map(|write| write.target).chain(uses.pushes.iter().copied()).chain(fields).collect();
        let end = outer.end().source_offset();
        changes.into_iter().any(|change| change.pos().source_offset() >= end && self.unit(change) == home)
    }

    /// Whether `function` runs where it is written, before anything that follows it: it is called there, it makes a
    /// promise, or a list calls it for its elements.
    pub(super) fn runs_at_once(&mut self, function: P<Node>) -> bool {
        let mut node = function;
        while let Some(parent) = node.parent().filter(|&parent| bare(parent) == function) {
            node = parent;
        }
        let Some(call) =
            node.parent().filter(|_| matches!(function.kind(), Kind::ArrowFunction | Kind::FunctionExpression))
        else {
            return false;
        };
        let Some(callee) = inside(call) else { return false };
        match call.kind() {
            Kind::NewExpression => callee != node && self.is_global(callee, "Promise"),
            Kind::CallExpression if callee == node => true,
            Kind::CallExpression => {
                is_access(callee)
                    && matches!(
                        key(callee),
                        "forEach" | "map" | "flatMap" | "filter" | "some" | "every" | "find" | "reduce"
                    )
                    && self.is_method_of_platform(callee)
            }
            _ => false,
        }
    }

    /// What can give the variable the value that `place` reads, in the order of the source.
    pub(super) fn definitions(&mut self, place: P<Node>, uses: &Uses, declaration: P<Node>) -> Vec<Definition> {
        if uses.writes.is_empty() {
            return vec![Definition::Declaration];
        }
        let home = self.unit(declaration);
        let mut place = place;
        while let Some(function) = self.unit(place).filter(|&unit| Some(unit) != home) {
            if !self.runs_at_once(function) {
                break;
            }
            place = function;
        }
        let here = self.unit(place);
        let is_local = home == here;
        let all = || {
            let writes = (0..uses.writes.len()).map(Definition::Write);
            std::iter::once(Definition::Declaration).chain(writes).collect()
        };
        // When functions run is not known, except for one in which everything happens.
        let Some(flow) = place.flow_node().filter(|_| is_local) else { return all() };
        if uses.writes.iter().any(|write| self.unit(write.target) != here) {
            return all();
        }
        let (mut open, mut seen): (Vec<P<FlowNode>>, Seen<P<FlowNode>>) = (vec![flow], Seen::default());
        let mut found = Seen::default();
        while let Some(flow) = open.pop() {
            if !seen.insert(flow) {
                continue;
            }
            if !self.spend(1) {
                return all();
            }
            let flags = flow.flags();
            if flags.intersects(FlowFlags::Start) {
                found.insert(Definition::Declaration);
            } else if flags.intersects(FlowFlags::Label) {
                let mut next = flow.antecedents();
                while let Some(list) = next {
                    open.push(list.flow);
                    next = list.next.get();
                }
            } else {
                let assigned = flow.node().filter(|_| flags.intersects(FlowFlags::Assignment));
                if assigned == Some(declaration) {
                    found.insert(Definition::Declaration);
                } else if let Some(index) =
                    assigned.and_then(|node| uses.writes.iter().position(|write| write.target == node))
                {
                    self.spend(index);
                    found.insert(Definition::Write(index));
                } else {
                    open.extend(flow.antecedent());
                }
            }
        }
        // In the order of the source, and not in that of a hash.
        let everything: Vec<Definition> = all();
        everything.into_iter().filter(|one| found.contains(one)).collect()
    }
}

impl Uses {
    pub(super) fn is_unused(&self) -> bool {
        self.reads.is_empty() && self.writes.is_empty() && self.fields.is_empty() && self.pushes.is_empty()
    }

    /// Whether the variable keeps the value of its declaration.
    pub(super) const fn is_constant(&self) -> bool {
        self.writes.is_empty()
    }

    /// Whether nothing is assigned to what is in it, or added to it as a list.
    pub(super) const fn is_unchanged(&self) -> bool {
        self.fields.is_empty() && self.pushes.is_empty()
    }

    /// The value that an assignment gives, if it is followed and replaces the old one.
    pub(super) fn written(&self, definition: Definition) -> Option<P<Node>> {
        let Definition::Write(index) = definition else { return None };
        self.writes.get(index).filter(|write| !write.is_added).and_then(|write| write.value)
    }

    /// The only value that the variable gets, if `initial` is the one of its declaration.
    pub(super) fn only_value(&self, initial: Option<P<Node>>) -> Option<P<Node>> {
        match (initial, &self.writes[..]) {
            (Some(value), []) | (None, &[Write { value: Some(value), is_added: false, .. }]) => Some(value),
            _ => None,
        }
    }

    fn add(&mut self, name: P<Node>) {
        let read = read(name);
        let Some(parent) = read.whole.parent() else { return };
        if parent.kind() == Kind::DeleteExpression && !read.keys.is_empty() {
            self.fields.push((read, None));
            return;
        }
        if tsrs_ast::is_assignment_target(read.whole) {
            let (value, is_added) = match parent.kind() {
                Kind::BinaryExpression if parent.as_binary_expression().left == read.whole => {
                    let assignment = parent.as_binary_expression();
                    match assignment.operator_token.kind() {
                        Kind::EqualsToken => (Some(assignment.right()), false),
                        Kind::PlusEqualsToken => (Some(assignment.right()), true),
                        _ => (None, false),
                    }
                }
                _ => (None, false),
            };
            if read.keys.is_empty() {
                self.writes.push(Write { target: name, value, is_added });
            } else {
                self.fields.push((read, value.filter(|_| !is_added)));
            }
            return;
        }
        if read.keys.is_empty()
            && parent.kind() == Kind::PropertyAccessExpression
            && matches!(key(parent), "push" | "unshift")
            && let Some(call) = parent.parent().filter(|call| call.kind() == Kind::CallExpression)
        {
            self.pushes.push(call);
            return;
        }
        self.reads.push(read);
    }
}

/// Whether `name` is that of a property, as in `object.name` and `{ name: value }`.
fn is_property(name: P<Node>) -> bool {
    name.parent().is_some_and(|parent| {
        (is_access(parent) || parent.kind() == Kind::PropertyAssignment) && parent.name() == Some(name)
    })
}

/// Whether `pattern` takes `key` out of an object, so that `...rest` in it has no such field.
pub(super) fn is_taken(pattern: P<Node>, key: &str) -> bool {
    pattern.kind() == Kind::ObjectBindingPattern
        && pattern.elements().iter().any(|element| {
            element.kind() == Kind::BindingElement
                && element.as_binding_element().dot_dot_dot_token().is_none()
                && element
                    .property_name_or_name()
                    .is_some_and(|name| name.kind() != Kind::ComputedPropertyName && name.text() == key)
        })
}

/// Whether what happens at `earlier` happens on every way to `later`, as far as blocks show it.
fn is_certain(earlier: P<Node>, later: P<Node>) -> bool {
    let mut node = earlier;
    while let Some(parent) = node.parent() {
        if matches!(parent.kind(), Kind::Block | Kind::SourceFile | Kind::ModuleBlock) {
            let mut other = Some(later);
            while let Some(one) = other {
                if one == parent {
                    return true;
                }
                other = one.parent();
            }
            return false;
        }
        if !matches!(parent.kind(), Kind::ExpressionStatement | Kind::BinaryExpression)
            && !is_access(parent)
            && !is_wrapper(parent)
        {
            return false;
        }
        node = parent;
    }
    false
}

pub(super) fn is_library(context: &RuleContext<'_>, node: P<Node>) -> bool {
    tsrs_ast::get_source_file_of_node(node)
        .is_none_or(|file| file.is_declaration_file() || crate::session::is_installed(context.program, file))
}

/// What a call gives to a parameter.
#[derive(Clone, Copy)]
pub(super) enum Argument {
    Written(P<Node>),
    Missing,
    Unclear,
}

pub(super) fn argument(call: P<Node>, index: usize) -> Argument {
    let arguments = call.arguments();
    let before = arguments.get(..=index).unwrap_or(arguments);
    if before.iter().any(|one| one.kind() == Kind::SpreadElement) {
        return Argument::Unclear;
    }
    arguments.get(index).map_or(Argument::Missing, |&argument| Argument::Written(argument))
}

/// `value` as text in another form than before.
pub(super) fn formed(value: Value, form: Form) -> Value {
    fn change(part: &mut Part, form: Form) {
        match part {
            Part::Outside(input) if input.form == Form::Same || form == Form::Cut => Rc::make_mut(input).form = form,
            Part::List(parts) => Rc::make_mut(parts).iter_mut().for_each(|part| change(part, form)),
            _ => {}
        }
    }
    let mut value = value;
    value.iter_mut().flatten().for_each(|part| change(part, form));
    value
}

/// Notes that an input goes through `call`.
pub(super) fn pass(part: &mut Part, call: P<Node>) {
    match part {
        Part::Outside(input) => {
            let input = Rc::make_mut(input);
            if !input.calls.contains(&call) {
                input.calls.push(call);
            }
        }
        Part::List(parts) => Rc::make_mut(parts).iter_mut().for_each(|part| pass(part, call)),
        _ => {}
    }
}

/// Each of `parts` as a value of its own.
fn each(parts: &[Part]) -> Value {
    let mut all: Value = Vec::new();
    for part in parts {
        let shape = vec![part.clone()];
        if !all.contains(&shape) {
            all.push(shape);
        }
    }
    all
}

/// Adds a part, unless it says nothing new.
pub(super) fn add(shape: &mut Vec<Part>, part: Part) {
    let is_known = match &part {
        Part::Safe => shape.last() == Some(&part),
        _ => shape.contains(&part),
    };
    if !is_known {
        shape.push(part);
        if shape.len() > MAX_PARTS {
            let end = shape.split_off(MAX_PARTS.saturating_sub(1));
            shape.push(rest(&end));
        }
    }
}

fn limited(parts: Vec<Part>) -> Vec<Part> {
    let mut shape = Vec::new();
    for part in parts {
        add(&mut shape, part);
    }
    shape
}

/// What stands for parts that are too many.
fn rest(parts: &[Part]) -> Part {
    let mut inputs = BTreeSet::new();
    collect(parts, &mut inputs);
    if inputs.is_empty() { Part::Unknown } else { Part::Rest(Rc::new(inputs)) }
}

fn collect(parts: &[Part], inputs: &mut BTreeSet<String>) {
    for part in parts {
        match part {
            Part::Outside(input) => {
                inputs.insert(input.text());
            }
            Part::Rest(more) => inputs.extend(more.iter().cloned()),
            Part::List(parts) => collect(parts, inputs),
            _ => {}
        }
    }
}

/// `value` with no more shapes than allowed. Those with input stay first; the rest becomes one that is not known.
fn fold(mut value: Value) -> Value {
    if value.len() > MAX_SHAPES {
        value.sort_by_key(|shape| !shape.iter().any(|part| matches!(part, Part::Outside(_) | Part::List(_))));
        let end: Vec<Part> = value.split_off(MAX_SHAPES.saturating_sub(1)).into_iter().flatten().collect();
        value.push(vec![rest(&end)]);
    }
    value
}

/// All inputs in `value`, each once, in the order in which they were found.
pub(super) fn inputs(value: &[Vec<Part>]) -> (Vec<Rc<Input>>, BTreeSet<String>) {
    fn visit(parts: &[Part], found: &mut Vec<Rc<Input>>, more: &mut BTreeSet<String>) {
        for part in parts {
            match part {
                Part::Outside(input) if !found.contains(input) => found.push(Rc::clone(input)),
                Part::Rest(texts) => more.extend(texts.iter().cloned()),
                Part::List(parts) => visit(parts, found, more),
                _ => {}
            }
        }
    }
    let (mut found, mut more) = (Vec::new(), BTreeSet::new());
    for shape in value {
        visit(shape, &mut found, &mut more);
    }
    (found, more)
}

impl Cause {
    pub(super) fn of(input: &Input) -> Self {
        Self { what: input.text(), place: input.place }
    }
}

#[cfg(test)]
mod tests {
    use super::Around;

    #[test]
    fn a_text_says_how_a_shell_reads_what_follows() {
        for (text, expected) in [
            ("", Around::Nothing),
            ("git log --format=%h ", Around::Words),
            ("echo '", Around::Marks),
            ("cd /a && ls ", Around::Marks),
            ("curl https://host/#", Around::Marks),
            ("cat <<'END'\n", Around::Unread),
            ("ls # for ", Around::Unread),
            ("# ", Around::Unread),
            ("echo \\", Around::Unread),
        ] {
            assert_eq!(Around::of(text), expected, "{text}");
        }
    }
}
