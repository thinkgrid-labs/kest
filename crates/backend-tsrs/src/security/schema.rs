//! What a schema of `zod` lets through. A schema that restricts the text is tried on a few texts with a command in them.
//! If none of them is known to get through, the value is unknown.

use tsrs_ast::{Kind, Node};
use tsrs_core::P;

use super::inside;
use super::judge::ALL;
use super::library::Thing;
use super::trace::{Tracer, core, is_access, key};
use super::trial::{Trial, Val};

/// A text that may be longer than this can hold a command.
const SHORT: u32 = 32;

/// What a schema accepts for the value as a whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Accepts {
    /// Any text, or any text up to a length that does not matter.
    Text,
    /// Of the texts that are tried, at least these: one bit each.
    Some(u64),
    /// Any JSON value.
    Anything,
    /// Nothing but numbers, booleans, dates or a few fixed texts.
    Harmless,
    /// Objects with the fields of this object of schemas.
    Fields(P<Node>),
    /// Lists of what this schema accepts.
    ListOf(P<Node>),
    /// Objects with any keys, whose values this schema accepts.
    ValuesOf(P<Node>),
    Unknown,
}

impl Tracer<'_, '_> {
    /// What the expression `schema` accepts. None if it is no schema of `zod`.
    pub(super) fn accepts(&mut self, schema: P<Node>) -> Option<Accepts> {
        self.nested(|tracer| tracer.accepts_within(schema)).flatten()
    }

    fn accepts_within(&mut self, schema: P<Node>) -> Option<Accepts> {
        let mut node = core(schema);
        if node.kind() == Kind::Identifier || is_access(node) {
            node = match self.thing(node)? {
                Thing::Other(value, _) => value,
                Thing::Made { by, members, .. } if members.is_empty() => by,
                _ => return None,
            };
        }
        if node.kind() != Kind::CallExpression {
            return None;
        }
        let callee = core(inside(node)?);
        if let Some(Thing::Export(export)) = self.thing(callee) {
            if export.module != "zod" || !export.has_major(3..=4) {
                return None;
            }
            return Some(self.base(export.name(), node));
        }
        if !is_access(callee) {
            return None;
        }
        let inner = self.accepts(inside(callee)?)?;
        Some(self.changed_by(inner, key(callee), node))
    }

    /// What `z.name(...)` accepts.
    fn base(&mut self, name: &str, call: P<Node>) -> Accepts {
        let first = call.arguments().first().copied();
        match name {
            "string" => Accepts::Text,
            "any" | "unknown" | "json" => Accepts::Anything,
            "number" | "boolean" | "bigint" | "date" | "enum" | "nativeEnum" | "literal" | "null" | "undefined"
            | "void" | "never" | "nan" | "int" | "int32" | "uint32" | "float32" | "float64" | "stringbool" => {
                Accepts::Harmless
            }
            "object" | "strictObject" | "looseObject" => first.map_or(Accepts::Unknown, Accepts::Fields),
            "array" | "set" => first.map_or(Accepts::Unknown, Accepts::ListOf),
            "record" => call.arguments().last().copied().map_or(Accepts::Unknown, Accepts::ValuesOf),
            "optional" | "nullable" | "nullish" => {
                first.and_then(|inner| self.accepts(inner)).unwrap_or(Accepts::Unknown)
            }
            _ => Accepts::Unknown,
        }
    }

    /// The schema for the field `name` in an object of schemas. None if it has no such field that is known.
    pub(super) fn field_schema(&mut self, fields: P<Node>, name: &str) -> Option<P<Node>> {
        let mut fields = core(fields);
        if fields.kind() != Kind::ObjectLiteralExpression {
            let Thing::Other(value, _) = self.thing(fields)? else { return None };
            fields = core(value);
        }
        if fields.kind() != Kind::ObjectLiteralExpression {
            return None;
        }
        for &property in fields.properties().iter().rev() {
            self.spend(1);
            // Another object can replace what stands before it.
            let own = property.name().filter(|own| own.kind() != Kind::ComputedPropertyName)?;
            if own.text() == name {
                return match property.kind() {
                    Kind::PropertyAssignment => property.initializer(),
                    Kind::ShorthandPropertyAssignment => Some(own),
                    _ => None,
                };
            }
        }
        None
    }

    /// Whether `value` is an object of schemas, as `server.tool` takes it.
    pub(super) fn is_fields(&mut self, value: P<Node>) -> bool {
        let mut fields = core(value);
        if fields.kind() != Kind::ObjectLiteralExpression {
            let Some(Thing::Other(value, _)) = self.thing(fields) else { return false };
            fields = core(value);
        }
        fields.kind() == Kind::ObjectLiteralExpression
            && fields.properties().iter().any(|property| match property.kind() {
                Kind::PropertyAssignment => property.initializer().is_some_and(|one| self.accepts(one).is_some()),
                Kind::ShorthandPropertyAssignment => property.name().is_some_and(|one| self.accepts(one).is_some()),
                _ => false,
            })
    }

    /// Which of the texts that are tried a schema lets through at `keys`. [`ALL`] if it checks nothing that matters to a
    /// shell.
    pub(super) fn lets_text_through(&mut self, schema: P<Node>, keys: &[&'static str]) -> u64 {
        let Some(accepts) = self.accepts(schema) else { return 0 };
        let Some((&first, rest)) = keys.split_first() else {
            return match accepts {
                Accepts::Text | Accepts::Anything => ALL,
                Accepts::Some(passing) => passing,
                _ => 0,
            };
        };
        match accepts {
            Accepts::Anything => ALL,
            Accepts::Fields(fields) => {
                self.field_schema(fields, first).map_or(0, |field| self.lets_text_through(field, rest))
            }
            Accepts::ListOf(inner) | Accepts::ValuesOf(inner) => self.lets_text_through(inner, rest),
            _ => 0,
        }
    }

    /// What `schema.name(...)` accepts, for a schema that accepts `inner`.
    fn changed_by(&mut self, inner: Accepts, name: &str, call: P<Node>) -> Accepts {
        let changed = changed_by(inner, name, call);
        let before = match inner {
            Accepts::Text => ALL,
            Accepts::Some(passing) => passing,
            _ => return changed,
        };
        let Some(&first) = call.arguments().first().filter(|_| changed == Accepts::Unknown) else { return changed };
        let method = |wanted: &str| matches!(wanted, "startsWith" | "endsWith" | "includes");
        let passing = match name {
            "refine" => self.that_please(first),
            "regex" => {
                let literal = match self.thing(first) {
                    Some(Thing::Other(value, _)) => core(value),
                    _ => return Accepts::Unknown,
                };
                if literal.kind() != Kind::RegularExpressionLiteral {
                    return Accepts::Unknown;
                }
                self.that_pass(|tracer, trial| {
                    let text = std::rc::Rc::clone(&trial.text);
                    tracer.matched(literal, &text)
                })
            }
            "max" => self.that_pass(|tracer, trial| {
                let Val::Number(limit) = tracer.tried(first, trial)? else { return None };
                Some(i64::try_from(trial.text.len()).ok()? <= limit)
            }),
            _ if method(name) => self.that_pass(|tracer, trial: &mut Trial| {
                let text = std::rc::Rc::clone(&trial.text);
                tracer.tried_method(name, &text, &[first], trial).map(|answer| answer.is_true())
            }),
            _ => return Accepts::Unknown,
        };
        match before & passing {
            0 => Accepts::Unknown,
            passing => Accepts::Some(passing),
        }
    }
}

/// The same without trying anything: unknown for all that restricts the text.
fn changed_by(inner: Accepts, name: &str, call: P<Node>) -> Accepts {
    let keeps = matches!(
        name,
        "optional"
            | "nullable"
            | "nullish"
            | "default"
            | "prefault"
            | "describe"
            | "meta"
            | "readonly"
            | "brand"
            | "nonoptional"
            | "min"
            | "nonempty"
            | "trim"
            | "toLowerCase"
            | "toUpperCase"
            | "normalize"
            | "partial"
            | "required"
            | "strict"
            | "passthrough"
            | "strip"
            | "loose"
            | "register"
    );
    let is_list = matches!(inner, Accepts::ListOf(_) | Accepts::ValuesOf(_));
    match name {
        _ if keeps || inner == Accepts::Harmless => inner,
        "max" | "length" if is_list => inner,
        "max" => {
            let limit = call.arguments().first().map(|&limit| core(limit));
            let limit = limit.filter(|limit| limit.kind() == Kind::NumericLiteral);
            let is_long = limit.and_then(|limit| limit.text().parse().ok()).is_some_and(|limit: u32| limit >= SHORT);
            if is_long { inner } else { Accepts::Unknown }
        }
        "array" => {
            let element = inside(call).and_then(|callee| inside(core(callee)));
            element.map_or(Accepts::Unknown, Accepts::ListOf)
        }
        _ => Accepts::Unknown,
    }
}
