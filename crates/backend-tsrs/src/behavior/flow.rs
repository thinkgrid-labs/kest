//! One walk through a function, in the order in which it runs.
//!
//! A promise in a followed variable is open from the place where it starts until something takes it: `await`, a handler,
//! or any code it is handed to. The walk carries the open promises along every way through the function, and notes where
//! the function waits, leaves or puts another value into the variable while a promise is still open. No graph is built.
//! Ways that meet again are joined, so the work grows with the size of the function and not with the number of ways.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use kest_core::Role;
use tsrs_ast::{FunctionFlags, Kind, Node};
use tsrs_checker::{Type, TypeFlags};
use tsrs_core::P;
use tsrs_lint::utils;

use super::conditions::{Facts, Known, Literal, Parts, Subject, Subjects};
use super::outcome::{Fate, Outcomes, bare, member};
use super::{Names, Span, Variable, inside, span};
use crate::promises::symbol_of;

/// How deep statements and expressions can be nested.
const MAX_DEPTH: usize = 10_000;

/// How many operators a remembered condition can have.
const MAX_CONDITION: u8 = 16;

/// A promise that starts at one place of the function.
pub(super) struct Started {
    /// Its variable, by position in the list of variables.
    pub(super) variable: usize,
    /// The name that it is stored under, there.
    pub(super) place: P<Node>,
    /// The expression that makes it.
    pub(super) made: P<Node>,
    /// Where it gets lost, and how. A place can be listed twice.
    pub(super) losses: Vec<(Role, Span)>,
}

/// One way through the function, up to some place. Joined ways count as one.
#[derive(Clone, Default)]
struct Way {
    facts: Facts,
    /// The promises that are open, by number, each with what is known wherever it is open.
    open: Vec<(usize, Facts)>,
}

/// None if no way leads to a place.
type Reached = Option<Way>;

/// What happens to the value of an expression.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Use {
    /// Something takes it, and with it the duty to handle its failure.
    Taken,
    /// Something looks at it. That handles nothing.
    Read,
    /// Nothing does. The rule for discarded promises reports that.
    Discarded,
}

/// What `break` and `continue` lead out of.
struct Target {
    label: Option<&'static str>,
    whole: Span,
    /// The body of a loop. Absent for anything else.
    body: Option<Span>,
    breaks: Reached,
    continues: Reached,
}

/// A `try` around the current place.
struct Try {
    /// Whether its `catch` is still ahead.
    catches: bool,
    block: Span,
    finally: Option<Span>,
    /// Promises that got a handler inside. An error after that place leaves them handled. One can be listed twice.
    settled: Vec<usize>,
    /// What `throw` statements inside lead to.
    thrown: Reached,
}

struct Loop {
    node: P<Node>,
    condition: Option<P<Node>>,
    incrementor: Option<P<Node>>,
    body: P<Node>,
    /// What a `for ... of` goes through.
    list: Option<P<Node>>,
    /// Waits for each element.
    is_async: bool,
    /// Runs its body before it looks at its condition.
    is_do: bool,
}

/// The walk through one function.
pub(super) struct Walk<'w, 'a, 'c> {
    outcomes: &'w mut Outcomes<'a, 'c>,
    names: &'w Names,
    variables: &'w [Variable],
    /// The function, as `names` tells functions apart.
    unit: P<Node>,
    /// Whether `yield` lets others run.
    yields: bool,
    subjects: Subjects,
    /// The subject of each condition seen, because loops look at conditions again.
    subject_of: HashMap<P<Node>, Option<Subject>>,
    pub(super) started: Vec<Started>,
    /// The promise that each expression starts, by position in `started`.
    numbers: HashMap<P<Node>, usize>,
    /// Each variable with each promise that starts in it, in order.
    started_in: Vec<(usize, usize)>,
    /// The other variables that a promise is also stored in.
    shared: HashMap<usize, Vec<usize>>,
    targets: Vec<Target>,
    tries: Vec<Try>,
    /// Promises that a loop leaves open for its next round.
    carried: HashMap<P<Node>, Rc<Vec<(usize, Facts)>>>,
    /// While a loop is looked at ahead of time: how many targets and tries are outside of it. Nothing is reported, and
    /// nothing is led there.
    ahead: Option<(usize, usize)>,
    depth: usize,
}

fn join(a: Reached, b: Reached) -> Reached {
    let (a, b) = match (a, b) {
        (Some(a), Some(b)) => (a, b),
        (one, None) | (None, one) => return one,
    };
    let facts = a.facts.or(&b.facts);
    let mut open = Vec::with_capacity(a.open.len().max(b.open.len()));
    let (mut left, mut right) = (a.open.into_iter().peekable(), b.open.into_iter().peekable());
    loop {
        let next = match (left.peek(), right.peek()) {
            (Some((a, _)), Some((b, _))) if a == b => {
                left.next().zip(right.next()).map(|((number, a), (_, b))| (number, a.or(&b)))
            }
            (Some((a, _)), Some((b, _))) if b < a => right.next(),
            (Some(_), _) => left.next(),
            (None, _) => right.next(),
        };
        let Some(next) = next else { break };
        open.push(next);
    }
    Some(Way { facts, open })
}

impl Way {
    /// This way, if `subject` is as `known` says. None if that cannot be.
    fn learn(mut self, subject: Subject, known: &Known) -> Reached {
        let before = self.facts.clone();
        self.facts = before.learn(subject, known)?;
        let after = self.facts.clone();
        self.open.retain_mut(|(_, facts)| {
            if facts.is_same(&before) {
                *facts = after.clone();
                return true;
            }
            facts.learn(subject, known).map(|learned| *facts = learned).is_some()
        });
        Some(self)
    }

    fn forget(&mut self, changes: &dyn Fn(Subject) -> bool) {
        let before = self.facts.clone();
        self.facts = before.without(changes);
        for (_, facts) in &mut self.open {
            *facts = if facts.is_same(&before) { self.facts.clone() } else { facts.without(changes) };
        }
    }
}

impl<'w, 'a, 'c> Walk<'w, 'a, 'c> {
    pub(super) fn new(
        outcomes: &'w mut Outcomes<'a, 'c>,
        names: &'w Names,
        variables: &'w [Variable],
        unit: P<Node>,
    ) -> Self {
        let flags = tsrs_ast::get_function_flags(Some(unit));
        Self {
            outcomes,
            names,
            variables,
            unit,
            yields: flags.contains(FunctionFlags::AsyncGenerator),
            subjects: Subjects::default(),
            subject_of: HashMap::new(),
            started: Vec::new(),
            numbers: HashMap::new(),
            started_in: Vec::new(),
            shared: HashMap::new(),
            targets: Vec::new(),
            tries: Vec::new(),
            carried: HashMap::new(),
            ahead: None,
            depth: 0,
        }
    }

    /// Walks through the whole function.
    pub(super) fn run(&mut self, body: P<Node>) {
        let end = self.statements(body.statements(), Some(Way::default()));
        self.close(end, span(self.unit), span(body));
    }

    /// Counts going through all open promises.
    fn spend(&mut self, way: &Reached) {
        self.outcomes.spend(way.as_ref().map_or(0, |way| way.open.len()));
    }

    fn join(&mut self, a: Reached, b: Reached) -> Reached {
        self.spend(&a);
        self.spend(&b);
        join(a, b)
    }

    /// The variables that a promise was stored in, on any way.
    fn holders(&self, number: usize) -> impl Iterator<Item = usize> {
        let others = self.shared.get(&number).into_iter().flatten().copied();
        self.started.get(number).map(|started| started.variable).into_iter().chain(others)
    }

    /// Whether every variable that holds a promise ends with `scope`.
    fn ends_within(&self, number: usize, scope: Span) -> bool {
        self.holders(number)
            .all(|variable| self.variables.get(variable).is_some_and(|variable| inside(variable.scope, scope)))
    }

    /// The followed variable that `name` refers to.
    fn followed(&self, name: P<Node>) -> Option<usize> {
        self.names.uses.get(&name).copied()
    }

    // What happens to open promises.

    /// The open promises that `chosen` picks get lost at `place`.
    fn lose(&mut self, way: &mut Way, role: Role, place: Span, chosen: &dyn Fn(&Self, usize) -> bool) {
        self.outcomes.spend(way.open.len());
        let mut lost = Vec::new();
        way.open.retain(|&(number, _)| {
            let is_lost = chosen(self, number);
            if is_lost {
                lost.push(number);
            }
            !is_lost
        });
        for number in lost {
            self.note(number, role, place);
        }
    }

    fn note(&mut self, number: usize, role: Role, place: Span) {
        // Reported once on each way, so an error after this place must not report it again.
        self.settle_in_tries(number);
        if self.ahead.is_none()
            && let Some(started) = self.started.get_mut(number)
        {
            started.losses.push((role, place));
        }
    }

    /// Takes the promises in `variable` out of the open ones.
    fn take(&mut self, variable: usize, way: &mut Way) -> Vec<usize> {
        let mut taken = Vec::new();
        let first = self.started_in.partition_point(|&(other, _)| other < variable);
        let all = self.started_in.iter().skip(first).take_while(|&&(other, _)| other == variable);
        for &(_, number) in all {
            if let Ok(at) = way.open.binary_search_by_key(&number, |&(number, _)| number) {
                way.open.remove(at);
                taken.push(number);
            }
        }
        self.outcomes.spend(taken.len());
        taken
    }

    fn settle_in_tries(&mut self, number: usize) {
        self.outcomes.spend(self.tries.len());
        for one in &mut self.tries {
            one.settled.push(number);
        }
    }

    /// Something takes the promise in `variable`.
    fn settle(&mut self, variable: usize, mut way: Way) -> Way {
        for number in self.take(variable, &mut way) {
            self.settle_in_tries(number);
        }
        way
    }

    /// The function waits for something else.
    fn suspend(&mut self, way: Reached, place: P<Node>) -> Reached {
        let mut way = way?;
        self.lose(&mut way, Role::WaitsHere, span(place), &|_, _| true);
        Some(way)
    }

    /// The block `scope` ends, and its variables with it. `shown` ends with its closing brace.
    fn close(&mut self, way: Reached, scope: Span, shown: Span) -> Reached {
        let mut way = way?;
        let end = Span { start: shown.end.saturating_sub(1).max(shown.start), end: shown.end };
        self.lose(&mut way, Role::DroppedHere, end, &|walk, number| walk.ends_within(number, scope));
        Some(way)
    }

    /// The function leaves `scope` at `place`, through the `finally` blocks of all tries after the first `kept`. A
    /// promise that one of them mentions counts as handled there.
    fn leave(&mut self, mut way: Way, scope: Option<Span>, place: P<Node>, kept: usize) -> Way {
        let mut mentioned = Vec::new();
        for finally in self.tries.iter().skip(kept).filter_map(|one| one.finally) {
            for &(number, _) in &way.open {
                let is_used = |&variable: &usize| {
                    self.variables.get(variable).is_some_and(|variable| variable.is_used_in(finally))
                };
                mentioned.extend(self.holders(number).find(is_used));
            }
        }
        for variable in mentioned {
            way = self.settle(variable, way);
        }
        self.lose(&mut way, Role::DroppedHere, span(place), &|walk, number| {
            scope.is_none_or(|scope| walk.ends_within(number, scope))
        });
        way
    }

    /// Stores what `value` gives in `variable`, under the name at `place`. `whole` is the assignment.
    fn store(&mut self, variable: usize, place: P<Node>, value: P<Node>, whole: P<Node>, way: Reached) -> Reached {
        let value = bare(value);
        if !self.enter(&way) {
            return None;
        }
        if value.kind() == Kind::ConditionalExpression {
            let choice = value.as_conditional_expression();
            let (yes, no) = self.branch(choice.condition, way);
            let yes = self.store(variable, place, choice.when_true, whole, yes);
            let no = self.store(variable, place, choice.when_false, whole, no);
            self.depth = self.depth.saturating_sub(1);
            return self.join(yes, no);
        }
        self.depth = self.depth.saturating_sub(1);
        if let Some(source) = self.followed(value).filter(|&source| source != variable) {
            return self.share(source, variable, whole, way);
        }
        let mut way = self.value(value, way, Use::Taken)?;
        self.replace(variable, whole, &mut way);
        let value_type = self.outcomes.context.checker.get_type_at_location(value);
        let is_list = self.variables.get(variable).is_some_and(|variable| variable.is_list);
        let fate = if is_list {
            if self.outcomes.is_promise_list(value_type) { self.outcomes.fate_of_list(value) } else { Fate::Unclear }
        } else if self.outcomes.is_promise(value_type) {
            self.outcomes.fate(value)
        } else {
            Fate::Unclear
        };
        if fate == Fate::CanFail {
            self.start(variable, place, value, &mut way);
        }
        Some(way)
    }

    /// The promise in `source` gets `variable` as another name.
    fn share(&mut self, source: usize, variable: usize, whole: P<Node>, way: Reached) -> Reached {
        let mut way = way?;
        self.replace(variable, whole, &mut way);
        let first = self.started_in.partition_point(|&(other, _)| other < source);
        let all = self.started_in.iter().skip(first).take_while(|&&(other, _)| other == source);
        let numbers: Vec<usize> = all.map(|&(_, number)| number).collect();
        self.outcomes.spend(numbers.len());
        for number in numbers {
            if let Err(at) = self.started_in.binary_search(&(variable, number)) {
                self.started_in.insert(at, (variable, number));
                self.shared.entry(number).or_default().push(variable);
            }
        }
        Some(way)
    }

    /// `variable` gets another value. A promise with another name may still be handled through that one.
    fn replace(&mut self, variable: usize, whole: P<Node>, way: &mut Way) {
        for number in self.take(variable, way) {
            if self.shared.contains_key(&number) {
                self.settle_in_tries(number);
            } else {
                self.note(number, Role::OverwrittenHere, span(whole));
            }
        }
    }

    /// The promise that `value` makes is open from here on, in `variable`.
    fn start(&mut self, variable: usize, place: P<Node>, value: P<Node>, way: &mut Way) {
        let next = self.started.len();
        // One promise for each expression that makes one, and not for each variable.
        let number = *self.numbers.entry(value).or_insert(next);
        if number == next {
            self.started.push(Started { variable, place, made: value, losses: Vec::new() });
            let at = self.started_in.partition_point(|&(other, _)| other <= variable);
            self.started_in.insert(at, (variable, number));
        }
        if let Err(at) = way.open.binary_search_by_key(&number, |&(number, _)| number) {
            way.open.insert(at, (number, way.facts.clone()));
        }
    }

    /// `list.push(...)` handles nothing that is in the list, and adds to it.
    fn push(&mut self, list: usize, place: P<Node>, values: &[P<Node>], way: Way) -> Reached {
        let mut way = values.iter().try_fold(way, |way, &value| self.value(value, Some(way), Use::Taken))?;
        for value in values.iter().map(|&value| bare(value)) {
            if self.outcomes.is_promise_value(value) && self.outcomes.fate(value) == Fate::CanFail {
                self.start(list, place, value, &mut way);
            }
        }
        Some(way)
    }

    // Conditions.

    /// Forgets what was known about everything that is assigned inside `place`.
    fn forget_changes(&mut self, way: Reached, place: Span) -> Reached {
        let mut way = way?;
        let first = self.names.writes.partition_point(|&(at, _)| at < place.start);
        let mut roots = HashSet::new();
        let mut properties = HashSet::new();
        for &(at, written) in self.names.writes.get(first..).unwrap_or_default() {
            if at >= place.end || !self.outcomes.spend(1) {
                break;
            }
            match written {
                super::Written::Variable(root) => roots.insert(root),
                super::Written::Property(name) => properties.insert(name),
            };
        }
        if !roots.is_empty() || !properties.is_empty() {
            let subjects = &self.subjects;
            way.forget(&|subject| {
                subjects.parts(subject).is_none_or(|parts| {
                    parts.roots.iter().any(|root| roots.contains(root))
                        || parts.names.iter().any(|name| properties.contains(name))
                })
            });
        }
        Some(way)
    }

    /// Forgets what was known about variables that are declared inside `place`.
    fn forget_locals(&self, way: Reached, place: Span) -> Reached {
        let mut way = way?;
        way.forget(&|subject| {
            let parts = self.subjects.parts(subject);
            parts.is_none_or(|parts| parts.roots.iter().any(|&root| place.start <= root && root < place.end))
        });
        Some(way)
    }

    /// The subject that `node` is, if its value can be remembered.
    fn subject(&mut self, node: P<Node>) -> Option<Subject> {
        if let Some(&known) = self.subject_of.get(&node) {
            return known;
        }
        let mut parts = Parts::default();
        let subject = self
            .describe(node, MAX_CONDITION, &mut parts)
            .filter(|_| {
                parts.roots.iter().all(|root| {
                    // Another function could change it at any time.
                    self.names.writers.get(root).is_none_or(|&writer| writer == Some(self.unit))
                })
            })
            .map(|text| self.subjects.add(text, parts));
        self.subject_of.insert(node, subject);
        subject
    }

    fn describe(&mut self, node: P<Node>, left: u8, parts: &mut Parts) -> Option<String> {
        let left = left.checked_sub(1)?;
        self.outcomes.spend(1);
        let node = bare(node);
        if let Some(literal) = literal(node) {
            return Some(format!("{literal:?}"));
        }
        match node.kind() {
            Kind::ThisKeyword => Some("this".to_owned()),
            Kind::Identifier => {
                let symbol = symbol_of(node, self.outcomes.context)?;
                let root = span(symbol.value_declaration()?).start;
                parts.roots.push(root);
                Some(format!("{}@{root}", node.text()))
            }
            Kind::PropertyAccessExpression => {
                let (object, name) = member(node)?;
                let object = self.describe(object, left, parts)?;
                parts.names.push(name);
                Some(format!("{object}.{name}"))
            }
            Kind::TypeOfExpression => Some(format!("typeof({})", self.describe(node.expression()?, left, parts)?)),
            Kind::CallExpression => {
                let (object, name) = member(bare(node.as_call_expression().expression))?;
                let &[value] = node.arguments() else { return None };
                let is_known = object.kind() == Kind::Identifier && object.text() == "Array" && name == "isArray";
                if !is_known {
                    return None;
                }
                Some(format!("isArray({})", self.describe(value, left, parts)?))
            }
            Kind::BinaryExpression => {
                let binary = node.as_binary_expression();
                let operator = binary.operator_token.kind();
                let is_comparison = matches!(
                    operator,
                    Kind::EqualsEqualsEqualsToken
                        | Kind::EqualsEqualsToken
                        | Kind::LessThanToken
                        | Kind::LessThanEqualsToken
                        | Kind::GreaterThanToken
                        | Kind::GreaterThanEqualsToken
                        | Kind::InstanceOfKeyword
                        | Kind::InKeyword
                        | Kind::PercentToken
                        | Kind::AmpersandToken
                );
                if !is_comparison {
                    return None;
                }
                let (first, second) =
                    (self.describe(binary.left, left, parts)?, self.describe(binary.right(), left, parts)?);
                Some(format!("({first} {operator:?} {second})"))
            }
            _ => None,
        }
    }

    /// The ways on which `condition` is true and on which it is false.
    fn branch(&mut self, condition: P<Node>, way: Reached) -> (Reached, Reached) {
        if way.is_none() || !self.enter(&way) {
            return (None, None);
        }
        let branches = self.branch_entered(condition, way);
        self.depth = self.depth.saturating_sub(1);
        branches
    }

    fn branch_entered(&mut self, condition: P<Node>, way: Reached) -> (Reached, Reached) {
        let node = bare(condition);
        if let Some(literal) = literal(node) {
            let Known::In(falsy) = Known::is_falsy() else { return (way.clone(), way) };
            return if falsy.contains(&literal) { (None, way) } else { (way, None) };
        }
        match node.kind() {
            Kind::PrefixUnaryExpression if node.as_prefix_unary_expression().operator == Kind::ExclamationToken => {
                let (yes, no) = self.branch(node.as_prefix_unary_expression().operand, way);
                return (no, yes);
            }
            // A promise is always true.
            Kind::Identifier if self.followed(node).is_some() => return (way, None),
            Kind::BinaryExpression => {
                let binary = node.as_binary_expression();
                let (left, right) = (binary.left, binary.right());
                match binary.operator_token.kind() {
                    Kind::AmpersandAmpersandToken => {
                        let (yes, no) = self.branch(left, way);
                        let (yes, no_after) = self.branch(right, yes);
                        let no = self.join(no, no_after);
                        return (yes, no);
                    }
                    Kind::BarBarToken => {
                        let (yes, no) = self.branch(left, way);
                        let (yes_after, no) = self.branch(right, no);
                        let yes = self.join(yes, yes_after);
                        return (yes, no);
                    }
                    Kind::EqualsEqualsEqualsToken | Kind::EqualsEqualsToken => {
                        return self.compare(node, left, right, way);
                    }
                    Kind::ExclamationEqualsEqualsToken | Kind::ExclamationEqualsToken => {
                        let (yes, no) = self.compare(node, left, right, way);
                        return (no, yes);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        let way = self.value(node, way, Use::Read);
        let subject = self.subject(node);
        self.split(way, subject, &Known::is_falsy().opposite())
    }

    /// The ways on which `left` and `right` are equal and on which they are not, for any of the four operators.
    fn compare(&mut self, node: P<Node>, left: P<Node>, right: P<Node>, way: Reached) -> (Reached, Reached) {
        let way = self.value(left, way, Use::Read);
        let way = self.value(right, way, Use::Read);
        let operator = node.as_binary_expression().operator_token.kind();
        let is_loose = matches!(operator, Kind::EqualsEqualsToken | Kind::ExclamationEqualsToken);
        let (value, compared) = match (literal(bare(left)), literal(bare(right))) {
            (None, Some(literal)) => (left, literal),
            (Some(literal), None) => (right, literal),
            _ => {
                // `a !== b` is remembered as the opposite of `a === b`.
                let mut parts = Parts::default();
                let first = self.describe(left, MAX_CONDITION, &mut parts);
                let second = self.describe(right, MAX_CONDITION, &mut parts);
                let is_own = parts
                    .roots
                    .iter()
                    .all(|root| self.names.writers.get(root).is_none_or(|&writer| writer == Some(self.unit)));
                let subject = first.zip(second).filter(|_| is_own).map(|(first, second)| {
                    let equals = if is_loose { "==" } else { "===" };
                    self.subjects.add(format!("({first} {equals} {second})"), parts)
                });
                return self.split(way, subject, &Known::is(Literal::Boolean(true)));
            }
        };
        let known = match (compared, is_loose) {
            (Literal::Undefined | Literal::Null, true) => Known::is_nullish(),
            _ => Known::is(compared),
        };
        let subject = self.subject(value);
        let (yes, no) = self.split(way, subject, &known);
        // `else if (type === "b")` where the types leave only `"b"`: there is no other way.
        let (value, literal) = (self.type_of(value), self.type_of(if value == left { right } else { left }));
        if !is_loose && self.covers(value, &[literal]) { (yes, None) } else { (yes, no) }
    }

    fn type_of(&mut self, node: P<Node>) -> P<Type> {
        self.outcomes.context.checker.get_type_at_location(node)
    }

    /// Whether every value of the type `value` is one of `cases`.
    fn covers(&mut self, value: P<Type>, cases: &[P<Type>]) -> bool {
        let is_one = |part: P<Type>| part.flags().intersects(TypeFlags::Unit);
        let parts = utils::union_type_parts(&value);
        self.outcomes.spend(parts.len().saturating_mul(cases.len()));
        !self.outcomes.is_spent()
            && !parts.is_empty()
            && parts.iter().all(|&part| {
                is_one(part)
                    && cases.iter().any(|&case| {
                        is_one(case) && self.outcomes.context.checker.is_type_assignable_to_exported(part, case)
                    })
            })
    }

    fn split(&mut self, way: Reached, subject: Option<Subject>, known: &Known) -> (Reached, Reached) {
        self.spend(&way);
        let Some(subject) = subject else { return (way.clone(), way) };
        let yes = way.clone().and_then(|way| way.learn(subject, known));
        let no = way.and_then(|way| way.learn(subject, &known.clone().opposite()));
        (yes, no)
    }

    // Expressions.

    /// Counts a node. False if there is nothing to do, or no more budget for it.
    fn enter(&mut self, way: &Reached) -> bool {
        if way.is_none() || !self.outcomes.spend(1) {
            return false;
        }
        self.depth = self.depth.saturating_add(1);
        if self.depth > MAX_DEPTH {
            self.outcomes.allow(0);
            self.depth = self.depth.saturating_sub(1);
            return false;
        }
        true
    }

    /// Evaluates `node`, whose value is then used as `how` says.
    fn value(&mut self, node: P<Node>, way: Reached, how: Use) -> Reached {
        if !self.enter(&way) {
            return None;
        }
        let after = self.value_entered(bare(node), way?, how);
        self.depth = self.depth.saturating_sub(1);
        after
    }

    fn value_entered(&mut self, node: P<Node>, way: Way, how: Use) -> Reached {
        if tsrs_ast::is_function_like(node) || tsrs_ast::is_class_like(node) || tsrs_ast::is_type_node(node) {
            return Some(way);
        }
        match node.kind() {
            Kind::Identifier => Some(match self.followed(node) {
                Some(variable) if how != Use::Read => self.settle(variable, way),
                _ => way,
            }),
            Kind::AwaitExpression => {
                let operand = node.as_await_expression().expression;
                let after = self.value(operand, Some(way), Use::Taken);
                if self.outcomes.waits(operand) { self.suspend(after, node) } else { after }
            }
            Kind::YieldExpression => {
                let after = match node.expression() {
                    Some(value) => self.value(value, Some(way), Use::Taken),
                    None => Some(way),
                };
                if self.yields { self.suspend(after, node) } else { after }
            }
            Kind::ConditionalExpression => {
                let choice = node.as_conditional_expression();
                let (yes, no) = self.branch(choice.condition, Some(way));
                let yes = self.value(choice.when_true, yes, how);
                let no = self.value(choice.when_false, no, how);
                self.join(yes, no)
            }
            Kind::BinaryExpression => self.binary(node, way, how),
            Kind::PrefixUnaryExpression | Kind::PostfixUnaryExpression => {
                let operand = if node.kind() == Kind::PrefixUnaryExpression {
                    node.as_prefix_unary_expression().operand
                } else {
                    node.as_postfix_unary_expression().operand
                };
                let after = self.value(operand, Some(way), Use::Read);
                self.forget_changes(after, span(node))
            }
            Kind::VoidExpression => self.value(node.expression()?, Some(way), Use::Discarded),
            Kind::TypeOfExpression => self.value(node.expression()?, Some(way), Use::Read),
            Kind::DeleteExpression => {
                let after = self.value(node.expression()?, Some(way), Use::Read);
                self.forget_changes(after, span(node))
            }
            Kind::PropertyAccessExpression => {
                let (object, name) = (node.expression()?, node.name()?.text());
                let holds = matches!(name, "then" | "catch" | "finally");
                self.value(object, Some(way), if holds { Use::Taken } else { Use::Read })
            }
            Kind::TemplateExpression => self.children(node, way, Use::Read),
            Kind::CallExpression => self.call(node, way, how),
            Kind::VariableDeclaration => self.declaration(node, way),
            _ => self.children(node, way, Use::Taken),
        }
    }

    fn children(&mut self, node: P<Node>, way: Way, how: Use) -> Reached {
        let mut children = Vec::new();
        node.for_each_child(&mut |child| {
            children.push(child);
            false
        });
        children.into_iter().try_fold(way, |way, child| self.value(child, Some(way), how))
    }

    fn binary(&mut self, node: P<Node>, way: Way, how: Use) -> Reached {
        let binary = node.as_binary_expression();
        let (left, right) = (binary.left, binary.right());
        if tsrs_ast::is_assignment_expression(node, false) {
            return self.assignment(node, way, how);
        }
        match binary.operator_token.kind() {
            Kind::CommaToken => {
                let way = self.value(left, Some(way), Use::Discarded);
                self.value(right, way, how)
            }
            Kind::AmpersandAmpersandToken => {
                let (yes, no) = self.branch(left, Some(way));
                let yes = self.value(right, yes, how);
                self.join(yes, no)
            }
            Kind::BarBarToken if self.followed(bare(left)).is_none() => {
                let (yes, no) = self.branch(left, Some(way));
                let no = self.value(right, no, how);
                self.join(yes, no)
            }
            Kind::BarBarToken | Kind::QuestionQuestionToken => {
                let first = self.value(left, Some(way), how);
                if self.followed(bare(left)).is_some() {
                    return first;
                }
                let second = self.value(right, first.clone(), how);
                self.join(first, second)
            }
            _ => {
                // Long sums nest to the left, thousands deep.
                let mut operands = vec![right];
                let mut next = left;
                while next.kind() == Kind::BinaryExpression
                    && !tsrs_ast::is_assignment_expression(next, false)
                    && !tsrs_ast::is_logical_or_coalescing_binary_expression(next)
                    && !tsrs_ast::is_comma_expression(next)
                {
                    operands.push(next.as_binary_expression().right());
                    next = next.as_binary_expression().left;
                }
                operands.push(next);
                operands.into_iter().rev().try_fold(way, |way, operand| self.value(operand, Some(way), Use::Read))
            }
        }
    }

    fn assignment(&mut self, node: P<Node>, way: Way, how: Use) -> Reached {
        let binary = node.as_binary_expression();
        let (left, right) = (bare(binary.left), binary.right());
        let is_plain = binary.operator_token.kind() == Kind::EqualsToken;
        let after = match self.followed(left).filter(|_| is_plain) {
            // `return (saved = load())` hands the promise on as well.
            Some(variable) if how == Use::Taken => {
                let way = self.value(right, Some(way), Use::Taken)?;
                Some(self.settle(variable, way))
            }
            Some(variable) => self.store(variable, left, right, node, Some(way)),
            None => {
                let way = match left.kind() {
                    Kind::PropertyAccessExpression | Kind::ElementAccessExpression => {
                        self.value(left, Some(way), Use::Read)
                    }
                    // `[first, second] = ...` puts something unknown into its variables.
                    _ => self.value(left, Some(way), Use::Taken),
                };
                self.value(right, way, Use::Taken)
            }
        };
        let after = self.forget_changes(after, span(binary.left));
        match (literal(bare(right)), self.subject(left)) {
            (Some(literal), Some(subject)) if is_plain => after?.learn(subject, &Known::is(literal)),
            _ => after,
        }
    }

    fn declaration(&mut self, node: P<Node>, way: Way) -> Reached {
        let Some(name) = node.name() else { return Some(way) };
        let Some(initializer) = node.initializer() else { return Some(way) };
        if name.kind() != Kind::Identifier {
            let way = self.value(initializer, Some(way), Use::Taken);
            // Default values in the pattern.
            return self.value(name, way, Use::Taken);
        }
        if let Some(variable) = self.followed(name) {
            return self.store(variable, name, initializer, node, Some(way));
        }
        let after = self.value(initializer, Some(way), Use::Taken)?;
        match (literal(bare(initializer)), self.subject(name)) {
            // In a loop, what an earlier round left behind is replaced.
            (Some(literal), Some(subject)) => {
                self.forget_locals(Some(after), span(node))?.learn(subject, &Known::is(literal))
            }
            _ => Some(after),
        }
    }

    fn call(&mut self, node: P<Node>, way: Way, how: Use) -> Reached {
        let callee = bare(node.as_call_expression().expression);
        let mut receiver = None;
        let mut way = Some(way);
        if callee.kind() == Kind::PropertyAccessExpression {
            let (object, name) = (bare(callee.expression()?), callee.name()?.text());
            if let Some(variable) = self.followed(object) {
                let is_list = self.variables.get(variable).is_some_and(|variable| variable.is_list);
                if name == "push" && self.variables.get(variable).is_some_and(|variable| variable.is_own_list) {
                    return self.push(variable, object, node.arguments(), way?);
                }
                // The arguments come first: `saved.catch(await handler())` waits without a handler.
                receiver = (is_list || matches!(name, "then" | "catch" | "finally")).then_some(variable);
            } else {
                let holds = matches!(name, "then" | "catch" | "finally");
                way = self.value(object, way, if holds { Use::Taken } else { Use::Read });
            }
        } else {
            way = self.value(callee, way, Use::Read);
        }
        let arguments = node.arguments();
        let gives_promise = arguments.iter().any(|&argument| self.followed(bare(argument)).is_some());
        let how = if gives_promise && self.outcomes.only_reads(callee) {
            Use::Read
        } else if gives_promise && self.outcomes.is_promise_resolve(callee) {
            how
        } else {
            Use::Taken
        };
        // After a spread it is not known which parameter gets an argument.
        let known = arguments.iter().take_while(|argument| argument.kind() != Kind::SpreadElement).count();
        let way = arguments.iter().enumerate().fold(way, |way, (index, &argument)| {
            let is_ignored =
                index < known && self.followed(bare(argument)).is_some() && self.outcomes.ignores(callee, index);
            self.value(argument, way, if is_ignored { Use::Read } else { how })
        });
        match receiver {
            Some(variable) => Some(self.settle(variable, way?)),
            None => way,
        }
    }

    // Statements.

    fn statements(&mut self, statements: &[P<Node>], way: Reached) -> Reached {
        let mut way = way;
        for &statement in statements {
            way = self.statement(statement, None, way);
            if way.is_none() {
                break;
            }
        }
        way
    }

    fn statement(&mut self, node: P<Node>, label: Option<&'static str>, way: Reached) -> Reached {
        if !self.enter(&way) {
            return None;
        }
        let after = self.statement_entered(node, label, way?);
        self.depth = self.depth.saturating_sub(1);
        after
    }

    fn statement_entered(&mut self, node: P<Node>, label: Option<&'static str>, way: Way) -> Reached {
        match node.kind() {
            Kind::Block => {
                let after = self.statements(node.statements(), Some(way));
                self.close(after, span(node), span(node))
            }
            Kind::VariableStatement => self.declarations(node.as_variable_statement().declaration_list, way),
            Kind::ExpressionStatement => {
                let expression = node.expression()?;
                let after = self.value(expression, Some(way), Use::Discarded);
                let is_call = bare(expression).kind() == Kind::CallExpression;
                // `process.exit()` and functions that only throw.
                if is_call && self.outcomes.never_returns(expression) { None } else { after }
            }
            Kind::IfStatement => self.choice(node, way),
            Kind::LabeledStatement => {
                let labeled = node.as_labeled_statement();
                let name = labeled.label.text();
                let is_loop = matches!(
                    labeled.statement.kind(),
                    Kind::ForStatement
                        | Kind::ForInStatement
                        | Kind::ForOfStatement
                        | Kind::WhileStatement
                        | Kind::DoStatement
                );
                if is_loop {
                    return self.statement(labeled.statement, Some(name), Some(way));
                }
                self.targets.push(Target::new(Some(name), span(node), None));
                let after = self.statement(labeled.statement, None, Some(way));
                let breaks = self.targets.pop().and_then(|target| target.breaks);
                self.join(after, breaks)
            }
            Kind::WhileStatement | Kind::DoStatement => {
                let (condition, body) = if node.kind() == Kind::DoStatement {
                    (node.as_do_statement().expression, node.as_do_statement().statement())
                } else {
                    (node.as_while_statement().expression, node.as_while_statement().statement())
                };
                let is_do = node.kind() == Kind::DoStatement;
                let condition = Some(condition);
                let one = Loop { node, condition, incrementor: None, body, list: None, is_async: false, is_do };
                self.repeat(&one, label, way)
            }
            Kind::ForStatement => {
                let each = node.as_for_statement();
                let way = match each.initializer {
                    Some(first) if first.kind() == Kind::VariableDeclarationList => self.declarations(first, way),
                    Some(first) => self.value(first, Some(way), Use::Discarded),
                    None => Some(way),
                };
                let (condition, incrementor, body) = (each.condition, each.incrementor, each.statement());
                let one = Loop { node, condition, incrementor, body, list: None, is_async: false, is_do: false };
                let after = self.repeat(&one, label, way?);
                self.close(after, span(node), span(node))
            }
            Kind::ForInStatement | Kind::ForOfStatement => {
                let each = node.as_for_in_or_of_statement();
                let way = self.value(each.expression, Some(way), Use::Taken);
                let (is_async, body) = (each.await_modifier.is_some(), each.statement);
                let list = Some(each.expression);
                let one = Loop { node, condition: None, incrementor: None, body, list, is_async, is_do: false };
                self.repeat(&one, label, way?)
            }
            Kind::BreakStatement | Kind::ContinueStatement => {
                self.jump(node, way);
                None
            }
            Kind::SwitchStatement => self.switch(node, way),
            Kind::TryStatement => self.attempt(node, way),
            Kind::ReturnStatement => {
                let after = match node.expression() {
                    Some(value) => self.value(value, Some(way), Use::Taken),
                    None => Some(way),
                };
                self.leave(after?, None, node, 0);
                None
            }
            Kind::ThrowStatement => {
                let way = self.value(node.expression()?, Some(way), Use::Taken)?;
                self.throw(node, way);
                None
            }
            Kind::ExportAssignment => self.value(node.expression()?, Some(way), Use::Taken),
            Kind::FunctionDeclaration
            | Kind::ClassDeclaration
            | Kind::InterfaceDeclaration
            | Kind::TypeAliasDeclaration
            | Kind::EnumDeclaration
            | Kind::ModuleDeclaration
            | Kind::ImportDeclaration
            | Kind::ImportEqualsDeclaration
            | Kind::ExportDeclaration
            | Kind::EmptyStatement => Some(way),
            _ => self.children(node, way, Use::Taken),
        }
    }

    fn throw(&mut self, node: P<Node>, way: Way) {
        let Some(index) = self.tries.iter().rposition(|one| one.catches) else {
            self.leave(way, None, node, 0);
            return;
        };
        let block = self.tries.get(index).map(|one| one.block);
        let way = self.leave(way, block, node, index.saturating_add(1));
        if self.ahead.is_none_or(|(_, tries)| index >= tries)
            && let Some(thrown) = self.tries.get_mut(index).map(|one| one.thrown.take())
        {
            let thrown = self.join(thrown, Some(way));
            if let Some(one) = self.tries.get_mut(index) {
                one.thrown = thrown;
            }
        }
    }

    fn declarations(&mut self, list: P<Node>, way: Way) -> Reached {
        let declarations = list.as_variable_declaration_list().declarations;
        declarations.nodes().iter().try_fold(way, |way, &one| self.value(one, Some(way), Use::Taken))
    }

    fn choice(&mut self, node: P<Node>, way: Way) -> Reached {
        let mut after = None;
        let mut way = Some(way);
        let mut next = node;
        // `else if` nests to the right, one level for each case.
        loop {
            let choice = next.as_if_statement();
            let (yes, no) = self.branch(choice.expression, way);
            let yes = self.statement(choice.then_statement, None, yes);
            after = self.join(after, yes);
            match choice.else_statement {
                Some(other) if other.kind() == Kind::IfStatement => (next, way) = (other, no),
                other => {
                    let no = match other {
                        Some(other) => self.statement(other, None, no),
                        None => no,
                    };
                    return self.join(after, no);
                }
            }
        }
    }

    fn jump(&mut self, node: P<Node>, way: Way) {
        let label = node.label().map(|label| label.text());
        let is_break = node.kind() == Kind::BreakStatement;
        let index = self.targets.iter().rposition(|target| match label {
            Some(_) => target.label == label && (is_break || target.body.is_some()),
            None => target.body.is_some() || (is_break && target.label.is_none()),
        });
        let Some((index, target)) = index.and_then(|index| Some((index, self.targets.get(index)?))) else { return };
        let scope = if is_break { Some(target.whole) } else { target.body };
        let around = target.whole;
        let kept = self.tries.iter().take_while(|one| !inside(one.block, around)).count();
        let way = self.leave(way, scope, node, kept);
        if self.ahead.is_some_and(|(targets, _)| index < targets) {
            return;
        }
        let Some(target) = self.targets.get_mut(index) else { return };
        let slot = if is_break { &mut target.breaks } else { &mut target.continues };
        let before = slot.take();
        let joined = self.join(before, Some(way));
        if let Some(target) = self.targets.get_mut(index) {
            *(if is_break { &mut target.breaks } else { &mut target.continues }) = joined;
        }
    }

    fn switch(&mut self, node: P<Node>, way: Way) -> Reached {
        let switch = node.as_switch_statement();
        let chosen = switch.expression;
        let is_true = bare(chosen).kind() == Kind::TrueKeyword;
        let mut rest = self.value(chosen, Some(way), Use::Read);
        let subject = self.subject(chosen);
        let clauses = switch.case_block.as_case_block().clauses.nodes();
        self.targets.push(Target::new(None, span(node), None));
        // Where each clause starts. A `default` in the middle is taken when all others are not.
        let mut entries = Vec::with_capacity(clauses.len());
        let mut cases = Vec::new();
        for clause in clauses {
            if clause.kind() != Kind::CaseClause {
                entries.push(None);
                continue;
            }
            let case = clause.as_case_clause().expression;
            let (yes, no) = if is_true {
                self.branch(case, rest)
            } else {
                rest = self.value(case, rest, Use::Read);
                match (subject, literal(bare(case))) {
                    (Some(subject), Some(literal)) => self.split(rest, Some(subject), &Known::is(literal)),
                    _ => (rest.clone(), rest),
                }
            };
            cases.push(self.type_of(case));
            entries.push(yes);
            rest = no;
        }
        let chosen_type = self.type_of(chosen);
        if !is_true && self.covers(chosen_type, &cases) {
            rest = None;
        }
        let mut falls = None;
        for (clause, entry) in clauses.iter().zip(entries) {
            let entry = if clause.kind() == Kind::CaseClause { entry } else { rest.take() };
            let entry = self.join(falls, entry);
            falls = self.statements(clause.statements(), entry);
        }
        let falls = self.close(falls, span(switch.case_block), span(switch.case_block));
        let breaks = self.targets.pop().and_then(|target| target.breaks);
        let after = self.join(falls, breaks);
        self.join(after, rest)
    }

    fn attempt(&mut self, node: P<Node>, way: Way) -> Reached {
        let attempt = node.as_try_statement();
        let before = self.forget_changes(Some(way.clone()), span(attempt.try_block));
        self.tries.push(Try {
            catches: attempt.catch_clause.is_some(),
            block: span(attempt.try_block),
            finally: attempt.finally_block.map(span),
            settled: Vec::new(),
            thrown: None,
        });
        let mut after = self.statement(attempt.try_block, None, Some(way));
        if let Some(clause) = attempt.catch_clause {
            let mut failed = before;
            let mut thrown = None;
            if let Some(one) = self.tries.last_mut() {
                one.catches = false;
                thrown = one.thrown.take();
                for number in &one.settled {
                    if let Some(way) = &mut failed
                        && let Ok(at) = way.open.binary_search_by_key(number, |&(number, _)| number)
                    {
                        way.open.remove(at);
                    }
                }
            }
            let failed = self.join(failed, thrown);
            let caught = self.statement(clause.as_catch_clause().block, None, failed);
            after = self.join(after, caught);
        }
        self.tries.pop();
        match attempt.finally_block {
            None => after,
            Some(finally) if after.is_some() => self.statement(finally, None, after),
            // It still runs when both ways out leave the function.
            Some(finally) => {
                self.statement(finally, None, Some(Way::default()));
                None
            }
        }
    }

    // Loops.

    fn repeat(&mut self, one: &Loop, label: Option<&'static str>, way: Way) -> Reached {
        let place = span(one.node);
        let (first, skipped) = if one.is_do { (Some(way), None) } else { self.test(one, Some(way), true) };
        if first.is_none() {
            return skipped;
        }
        let mut start = self.forget_changes(first, place);
        if let Some(way) = &mut start {
            let carried = self.carried(one, label);
            let (facts, open) = (way.facts.clone(), (*carried).clone());
            start = self.join(start, Some(Way { facts, open }));
        }
        self.targets.push(Target::new(label, place, Some(span(one.body))));
        let round = self.round(one, start);
        let (_, done) = self.test(one, round, false);
        let breaks = self.targets.pop().and_then(|target| target.breaks);
        let after = self.join(skipped, done);
        let after = self.join(after, breaks);
        self.forget_locals(after, place)
    }

    /// The promises that one round of a loop leaves open in variables from outside of it. A loop is looked at for this
    /// only once, however deep it is nested.
    fn carried(&mut self, one: &Loop, label: Option<&'static str>) -> Rc<Vec<(usize, Facts)>> {
        if let Some(known) = self.carried.get(&one.node) {
            return Rc::clone(known);
        }
        let place = span(one.node);
        let outside = self.ahead.replace((self.targets.len(), self.tries.len()));
        self.targets.push(Target::new(label, place, Some(span(one.body))));
        let round = self.round(one, Some(Way::default()));
        let (again, _) = self.test(one, round, false);
        self.targets.pop();
        self.ahead = outside;
        let again = self.forget_changes(again, place);
        let mut open = self.forget_locals(again, place).unwrap_or_default().open;
        open.retain(|&(number, _)| !self.ends_within(number, place));
        let open = Rc::new(open);
        self.carried.insert(one.node, Rc::clone(&open));
        open
    }

    /// Runs the body of a loop once.
    fn round(&mut self, one: &Loop, way: Reached) -> Reached {
        let after = self.statement(one.body, None, way);
        let continues = self.targets.last_mut().and_then(|target| target.continues.take());
        let after = self.join(after, continues);
        match one.incrementor {
            Some(next) => self.value(next, after, Use::Discarded),
            None => after,
        }
    }

    /// The ways into the next round of a loop and out of it.
    fn test(&mut self, one: &Loop, way: Reached, is_first: bool) -> (Reached, Reached) {
        let Some(list) = one.list else {
            let (yes, no) = match one.condition {
                Some(condition) => self.branch(condition, way),
                None => (way, None),
            };
            return if is_first && starts_true(one) { (yes, None) } else { (yes, no) };
        };
        let way = if one.is_async { self.suspend(way, list) } else { way };
        self.spend(&way);
        let list = bare(list);
        if !is_first {
            return (way.clone(), way);
        }
        if list.kind() == Kind::ArrayLiteralExpression
            && list.elements().first().is_some_and(|first| first.kind() != Kind::SpreadElement)
        {
            return (way, None);
        }
        // `if (items.length === 0) return;` before it.
        let mut parts = Parts::default();
        let Some(text) = self.describe(list, MAX_CONDITION, &mut parts) else { return (way.clone(), way) };
        parts.names.push("length");
        let length = self.subjects.add(format!("{text}.length"), parts);
        let empty = way.clone().and_then(|way| way.learn(length, &Known::is(Literal::Number("0"))));
        (way, empty)
    }
}

impl Target {
    fn new(label: Option<&'static str>, whole: Span, body: Option<Span>) -> Self {
        Self { label, whole, body, breaks: None, continues: None }
    }
}

/// Whether `for (let i = 0; i < 3; i++)` counts from one written number towards a greater one.
fn starts_true(one: &Loop) -> bool {
    let is_true = || {
        if one.node.kind() != Kind::ForStatement {
            return None;
        }
        let first = one.node.as_for_statement().initializer?;
        let &[counter] = (first.kind() == Kind::VariableDeclarationList)
            .then(|| first.as_variable_declaration_list().declarations.nodes())?
        else {
            return None;
        };
        let condition = bare(one.condition?);
        if condition.kind() != Kind::BinaryExpression {
            return None;
        }
        let condition = condition.as_binary_expression();
        let number = |node: P<Node>| match literal(bare(node)) {
            Some(Literal::Number(text)) => text.parse::<f64>().ok(),
            _ => None,
        };
        let (from, to) = (number(counter.initializer()?)?, number(condition.right())?);
        let left = bare(condition.left);
        let counts = left.kind() == Kind::Identifier && left.text() == counter.name()?.text();
        Some(
            counts
                && match condition.operator_token.kind() {
                    Kind::LessThanToken => from < to,
                    Kind::LessThanEqualsToken => from <= to,
                    Kind::GreaterThanToken => from > to,
                    Kind::GreaterThanEqualsToken => from >= to,
                    _ => false,
                },
        )
    };
    is_true().unwrap_or(false)
}

fn literal(node: P<Node>) -> Option<Literal> {
    match node.kind() {
        Kind::TrueKeyword => Some(Literal::Boolean(true)),
        Kind::FalseKeyword => Some(Literal::Boolean(false)),
        Kind::NullKeyword => Some(Literal::Null),
        Kind::Identifier if node.text() == "undefined" => Some(Literal::Undefined),
        Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral => Some(Literal::Text(node.text())),
        Kind::NumericLiteral => Some(Literal::Number(node.text())),
        Kind::BigIntLiteral => Some(Literal::BigInt(node.text())),
        _ => None,
    }
}
