//! What an object that a library gets certainly has under a name. Only for a reason to stay silent: whatever is chosen by a
//! condition, comes from somewhere else or can be changed unseen is not known.

use tsrs_ast::{Kind, Node};
use tsrs_core::P;

use super::inside;
use super::trace::{ANY_KEY, Read, Tracer, core};

/// A name that puts other names into an object without showing them there.
const PROTOTYPE: &str = "__proto__";

#[derive(Clone, Copy, Debug)]
pub(super) enum Field {
    /// It has no such field.
    Absent,
    /// It has this value, or this method.
    Is(P<Node>),
    Unknown,
}

impl Field {
    pub(super) fn is_true(self) -> bool {
        matches!(self, Self::Is(value) if value.kind() == Kind::TrueKeyword)
    }

    pub(super) const fn is_absent(self) -> bool {
        matches!(self, Self::Absent)
    }
}

impl Tracer<'_, '_> {
    /// What `object` has under `name` at the place where it is written. That is the last of the literal, of constants that
    /// are spread in it, and of assignments right before the place.
    pub(super) fn field_of(&mut self, object: P<Node>, name: &str) -> Field {
        self.nested(|tracer| tracer.field_within(object, name)).unwrap_or(Field::Unknown)
    }

    fn field_within(&mut self, object: P<Node>, name: &str) -> Field {
        let value = core(object);
        if value.kind() == Kind::Identifier {
            return self.field_of_constant(value, name);
        }
        if value.kind() != Kind::ObjectLiteralExpression || !self.spend(value.properties().len()) {
            return Field::Unknown;
        }
        // Code of the object that runs when a field is read or written can change the others.
        let has_accessor = |one: &P<Node>| matches!(one.kind(), Kind::GetAccessor | Kind::SetAccessor);
        if value.properties().iter().any(has_accessor) {
            return Field::Unknown;
        }
        for &property in value.properties().iter().rev() {
            if property.kind() == Kind::SpreadAssignment {
                let found = inside(property).map_or(Field::Unknown, |source| self.field_of(source, name));
                if found.is_absent() {
                    continue;
                }
                return found;
            }
            let own = property.name().filter(|own| own.kind() != Kind::ComputedPropertyName).map(|own| own.text());
            if own.is_none_or(|own| own == PROTOTYPE) {
                return Field::Unknown;
            }
            if own == Some(name) {
                return match property.kind() {
                    Kind::PropertyAssignment => {
                        property.initializer().map_or(Field::Unknown, |value| Field::Is(core(value)))
                    }
                    Kind::MethodDeclaration => Field::Is(property),
                    _ => Field::Unknown,
                };
            }
        }
        Field::Absent
    }

    /// The same for a variable of the file that always holds the same object, which nobody else gets.
    fn field_of_constant(&mut self, place: P<Node>, name: &str) -> Field {
        let Some((symbol, declaration)) = self.declaration(place) else { return Field::Unknown };
        let is_here = tsrs_ast::get_source_file_of_node(declaration) == tsrs_ast::get_source_file_of_node(place);
        if !is_here || declaration.kind() != Kind::VariableDeclaration || super::tls::is_exported(declaration) {
            return Field::Unknown;
        }
        let Some(initial) = declaration.initializer() else { return Field::Unknown };
        let uses = self.uses(symbol, declaration);
        // Whoever else gets the object could change it. A spread only reads it.
        let is_ours = uses.reads.len() == 1 || uses.reads.iter().all(is_spread);
        if !uses.is_constant() || !uses.pushes.is_empty() || !is_ours {
            return Field::Unknown;
        }
        // Nothing is spread as long as a `var` has no value yet. Used as it is, the library fails.
        let is_spread_here = uses.reads.iter().any(is_spread);
        if is_spread_here && !tsrs_ast::is_let(declaration) && !tsrs_ast::is_var_const_like(declaration) {
            return Field::Unknown;
        }
        let changes = |field: &Read| field.keys.first().is_none_or(|&key| [name, ANY_KEY, PROTOTYPE].contains(&key));
        let mut last = None;
        for (field, value) in uses.fields.iter().filter(|(field, _)| changes(field)) {
            if field.keys != [name] || !self.is_right_before(field.whole, place) {
                return Field::Unknown;
            }
            last = Some(value.map_or(Field::Unknown, |value| Field::Is(core(value))));
        }
        last.unwrap_or_else(|| self.field_of(initial, name))
    }

    /// Whether the assignment to `target` is a statement of its own that always runs before `place`, in the same function.
    fn is_right_before(&mut self, target: P<Node>, place: P<Node>) -> bool {
        let statement = target.parent().and_then(|assignment| assignment.parent());
        let Some(statement) = statement.filter(|statement| statement.kind() == Kind::ExpressionStatement) else {
            return false;
        };
        let Some(block) = statement.parent().filter(|one| matches!(one.kind(), Kind::Block | Kind::SourceFile)) else {
            return false;
        };
        statement.end().source_offset() <= place.pos().source_offset()
            && super::checks::is_inside(place, block)
            && self.unit(target) == self.unit(place)
    }
}

fn is_spread(read: &Read) -> bool {
    read.keys.is_empty() && read.whole.parent().is_some_and(|parent| parent.kind() == Kind::SpreadAssignment)
}
