//! What the conditions on the way to a place say about values.
//!
//! `if (cached) { ... }` followed by `if (!cached) { ... }` never runs both, and a report about a way through both would
//! be wrong. So each way remembers what its conditions said. This knowledge only ever rules ways out: too little of it can
//! add a report, and none of it can invent a way through the function.

use std::collections::HashMap;
use std::rc::Rc;

/// Most values remembered on one way. Later ones are not remembered.
const MAX_FACTS: usize = 16;

/// Most literals remembered for one value.
const MAX_VALUES: usize = 16;

/// A literal that a value was compared with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Literal {
    Undefined,
    Null,
    Boolean(bool),
    Number(&'static str),
    BigInt(&'static str),
    Text(&'static str),
}

const FALSY: [Literal; 7] = [
    Literal::Undefined,
    Literal::Null,
    Literal::Boolean(false),
    Literal::Number("0"),
    Literal::Number("NaN"),
    Literal::BigInt("0n"),
    Literal::Text(""),
];

/// What is known about one value. No literal is listed twice.
#[derive(Clone, Debug)]
pub(super) enum Known {
    /// It is one of these.
    In(Vec<Literal>),
    /// It is none of these.
    NotIn(Vec<Literal>),
}

fn union(a: &[Literal], b: &[Literal]) -> Vec<Literal> {
    a.iter().chain(b.iter().filter(|value| !a.contains(value))).copied().collect()
}

/// The part of `values` that is in `others`, or the part that is not.
fn select(values: &[Literal], others: &[Literal], is_in: bool) -> Vec<Literal> {
    values.iter().filter(|value| others.contains(value) == is_in).copied().collect()
}

impl Known {
    pub(super) fn is(value: Literal) -> Self {
        Self::In(vec![value])
    }

    /// `null` or `undefined`, which `== null` does not tell apart.
    pub(super) fn is_nullish() -> Self {
        Self::In(vec![Literal::Undefined, Literal::Null])
    }

    pub(super) fn is_falsy() -> Self {
        Self::In(FALSY.to_vec())
    }

    /// Everything that `self` leaves out.
    pub(super) fn opposite(self) -> Self {
        match self {
            Self::In(values) => Self::NotIn(values),
            Self::NotIn(values) => Self::In(values),
        }
    }

    /// Both are true. None if they contradict each other.
    fn and(&self, other: &Self) -> Option<Self> {
        let both = match (self, other) {
            (Self::In(a), Self::In(b)) => Self::In(select(a, b, true)),
            (Self::In(a), Self::NotIn(b)) | (Self::NotIn(b), Self::In(a)) => Self::In(select(a, b, false)),
            (Self::NotIn(a), Self::NotIn(b)) => Self::NotIn(union(a, b)),
        };
        (!matches!(&both, Self::In(values) if values.is_empty())).then_some(both)
    }

    /// One of them is true. None if that says nothing, or too much to remember.
    fn or(&self, other: &Self) -> Option<Self> {
        let either = match (self, other) {
            (Self::In(a), Self::In(b)) => Self::In(union(a, b)),
            (Self::In(a), Self::NotIn(b)) | (Self::NotIn(b), Self::In(a)) => Self::NotIn(select(b, a, false)),
            (Self::NotIn(a), Self::NotIn(b)) => Self::NotIn(select(a, b, true)),
        };
        match &either {
            Self::NotIn(values) if values.is_empty() => None,
            Self::In(values) | Self::NotIn(values) => (values.len() <= MAX_VALUES).then_some(either),
        }
    }
}

/// An expression without side effects that conditions ask about, such as `mode`, `this.options.force` or `a < b`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Subject(usize);

/// What the value of a subject depends on.
#[derive(Clone, Debug, Default)]
pub(super) struct Parts {
    /// Where the variables in it are declared.
    pub(super) roots: Vec<u32>,
    /// The properties in it.
    pub(super) names: Vec<&'static str>,
}

/// The subjects of one function.
#[derive(Default)]
pub(super) struct Subjects {
    by_text: HashMap<String, Subject>,
    parts: Vec<Parts>,
}

impl Subjects {
    pub(super) fn add(&mut self, text: String, parts: Parts) -> Subject {
        let next = Subject(self.parts.len());
        let subject = *self.by_text.entry(text).or_insert(next);
        if subject == next {
            self.parts.push(parts);
        }
        subject
    }

    pub(super) fn parts(&self, subject: Subject) -> Option<&Parts> {
        self.parts.get(subject.0)
    }
}

/// Everything known on one way through a function. Cheap to clone.
#[derive(Clone, Debug, Default)]
pub(super) struct Facts(Rc<Vec<(Subject, Known)>>);

impl Facts {
    pub(super) fn is_same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    /// The facts with one more. None if it contradicts them.
    pub(super) fn learn(&self, subject: Subject, known: &Known) -> Option<Self> {
        let mut facts = (*self.0).clone();
        if let Some((_, old)) = facts.iter_mut().find(|(other, _)| *other == subject) {
            *old = old.and(known)?;
            if matches!(old, Known::NotIn(values) if values.len() > MAX_VALUES) {
                return Some(self.clone());
            }
        } else if facts.len() < MAX_FACTS {
            facts.push((subject, known.clone()));
        }
        Some(Self(Rc::new(facts)))
    }

    /// What is known if either could be the way taken.
    pub(super) fn or(&self, other: &Self) -> Self {
        if self.is_same(other) {
            return self.clone();
        }
        let shared = self.0.iter().filter_map(|(subject, known)| {
            let (_, other) = other.0.iter().find(|(other, _)| other == subject)?;
            Some((*subject, known.or(other)?))
        });
        Self(Rc::new(shared.collect()))
    }

    /// The facts about everything but the subjects that `changes` names.
    pub(super) fn without(&self, changes: &dyn Fn(Subject) -> bool) -> Self {
        if !self.0.iter().any(|&(subject, _)| changes(subject)) {
            return self.clone();
        }
        let mut facts = (*self.0).clone();
        facts.retain(|&(subject, _)| !changes(subject));
        Self(Rc::new(facts))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Literal = Literal::Text("a");
    const B: Literal = Literal::Text("b");

    #[test]
    fn a_contradiction_rules_the_way_out() {
        let subject = Subject(0);
        let is_a = Facts::default().learn(subject, &Known::is(A)).unwrap_or_default();
        assert!(is_a.learn(subject, &Known::is(A)).is_some());
        assert!(is_a.learn(subject, &Known::is(B)).is_none());
        assert!(is_a.learn(subject, &Known::is(A).opposite()).is_none());
        assert!(is_a.learn(subject, &Known::is_falsy()).is_none());
        assert!(is_a.learn(Subject(1), &Known::is(B)).is_some());
    }

    #[test]
    fn two_ways_that_meet_keep_what_both_know() {
        let subject = Subject(0);
        let know = |known: Known| Facts::default().learn(subject, &known).unwrap_or_default();
        let either = know(Known::is(A)).or(&know(Known::is(B)));
        assert!(either.learn(subject, &Known::is(A)).is_some());
        assert!(either.learn(subject, &Known::is_falsy()).is_none());
        assert!(know(Known::is(A)).or(&know(Known::is(A).opposite())).0.is_empty());
        assert!(know(Known::is(A)).or(&Facts::default()).0.is_empty());
    }

    #[test]
    fn only_a_bounded_number_of_facts_is_kept() {
        let mut facts = Facts::default();
        for index in 0..100 {
            facts = facts.learn(Subject(index), &Known::is(A)).unwrap_or_default();
        }
        assert_eq!(facts.0.len(), MAX_FACTS);
        assert!(facts.without(&|subject| subject.0 < 100).0.is_empty());
    }
}
