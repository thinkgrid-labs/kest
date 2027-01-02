//! Whether the code looks at an input before it uses it.
//!
//! A look is anything that could keep a dangerous text out: a comparison, a test, or a call of a function that is not
//! known. Whether it is good enough is not decided here but in `judge`.
//!
//! A look counts only if it is about the same value: the same variable with a value from the same place, and the same
//! field of it. It must be able to run before the use. And it must be able to have an effect: asking whether there is
//! a value, printing it, or building a text from it keeps nothing out.

use tsrs_ast::{Kind, Node};
use tsrs_checker::TypeFlags;
use tsrs_core::P;

use super::inside;
use super::judge::{ALL, Look};
use super::library::Thing;
use super::trace::{ANY_KEY, Definition, Read, Tracer, Uses, core, is_access, key};
use crate::behavior::{bare, below};

/// How many functions a value is followed into to see whether they look at it.
const FUNCTIONS: usize = 3;

/// Where a value is read, and what is asked about it.
#[derive(Clone, Copy)]
struct Question<'q> {
    /// The use that a look has to come before. None if any look counts.
    before: Option<P<Node>>,
    /// The names that lead to the field in question, from the place that is read.
    keys: &'q [&'static str],
    /// Whether the value is a part of a longer text here.
    is_composed: bool,
    /// Whether the value is a setting that is on or off, so that asking whether it is on is a look.
    is_flag: bool,
    depth: usize,
}

impl Question<'_> {
    /// The same question in a function that the value is handed to.
    const fn deeper(self) -> Self {
        Self { depth: self.depth.saturating_add(1), ..self }
    }
}

impl Tracer<'_, '_> {
    /// All that looks at the variable before `place` reads it for `keys`, or after that and before the goal. None if there
    /// is no answer for lack of steps.
    pub(super) fn looks_before(
        &mut self,
        place: P<Node>,
        keys: &[&'static str],
        definitions: &[Definition],
        uses: &Uses,
        declaration: P<Node>,
    ) -> Option<Vec<Look>> {
        let mut looks = Vec::new();
        for one in &uses.reads {
            if !self.spend(1) {
                return None;
            }
            if one.name == place {
                continue;
            }
            let Some(rest) = remaining(one, keys) else { continue };
            let until = if self.is_before(one.name, place, Some(declaration)) {
                place
            } else {
                let goal = self.scope.goal.filter(|&goal| goal != place);
                let Some(goal) = goal.filter(|&goal| self.is_on_the_way(one.name, place, goal, declaration)) else {
                    continue;
                };
                goal
            };
            let question = Question { before: Some(until), keys: rest, is_composed: false, is_flag: false, depth: 0 };
            // Cheap first: most reads are no looks.
            if self.looks(one.whole, question) && {
                let others = self.definitions(one.name, uses, declaration);
                others.iter().any(|other| definitions.contains(other))
            } {
                looks.push((one.name, until));
            }
        }
        Some(looks)
    }

    /// Whether `look` can have run when the same run of its function that read `place` gets to `goal`.
    fn is_on_the_way(&mut self, look: P<Node>, place: P<Node>, goal: P<Node>, declaration: P<Node>) -> bool {
        !self.are_apart(look, place, declaration)
            && self.unit(look).is_some_and(|unit| self.is_in(goal, unit))
            && self.is_before(look, goal, Some(declaration))
    }

    /// Whether what is done with `read` looks at it before `until`.
    pub(super) fn is_look(&mut self, read: &Read, until: P<Node>) -> bool {
        let question = Question { before: Some(until), keys: &[], is_composed: false, is_flag: false, depth: 0 };
        self.looks(read.whole, question)
    }

    /// Whether something looks at a setting that is on or off.
    pub(super) fn is_tested(
        &mut self,
        place: P<Node>,
        keys: &[&'static str],
        definition: Definition,
        uses: &Uses,
        declaration: P<Node>,
    ) -> bool {
        for one in &uses.reads {
            if !self.spend(1) {
                return true;
            }
            if one.name == place {
                continue;
            }
            let Some(rest) = remaining(one, keys) else { continue };
            if !self.is_before(one.name, place, Some(declaration)) {
                continue;
            }
            let question = Question { before: Some(place), keys: rest, is_composed: false, is_flag: true, depth: 0 };
            if self.looks(one.whole, question) && self.definitions(one.name, uses, declaration).contains(&definition) {
                return true;
            }
        }
        false
    }

    /// Whether `function` looks at the field `keys` of what it gets for its parameter at `index`, or changes it.
    pub(super) fn checks_parameter(&mut self, function: P<Node>, index: usize, keys: &[&'static str]) -> bool {
        self.parameter_is_looked_at(
            function,
            index,
            Question { before: None, keys, is_composed: false, is_flag: false, depth: 0 },
        )
    }

    fn parameter_is_looked_at(&mut self, function: P<Node>, index: usize, question: Question<'_>) -> bool {
        if question.depth >= FUNCTIONS || function.parameters().iter().any(|one| is_rest(*one)) {
            return true;
        }
        let Some(&parameter) = function.parameters().get(index) else {
            // It can still be read through `arguments`, which is rare enough to call it a look.
            return mentions_arguments(function);
        };
        if !self.looks_first(parameter, question) {
            return false;
        }
        let question = Question { before: None, ..question.deeper() };
        let found = self.name_is_looked_at(parameter, question);
        self.looking.remove(&(parameter, question.keys.len(), self.frame()));
        found
    }

    /// Whether what is done with `value`, a part of a request, can look at the field `keys` of it or change that.
    pub(super) fn is_looked_at(&mut self, value: P<Node>, keys: &[&'static str]) -> bool {
        self.looks(value, Question { before: None, keys, is_composed: false, is_flag: false, depth: 0 })
    }

    /// Notes that the question is asked for `variable`. False if it is being asked already, which adds nothing. In two wrappers
    /// with the same code it is two questions, as each has a handler of its own.
    fn looks_first(&mut self, variable: P<Node>, question: Question<'_>) -> bool {
        self.looking.insert((variable, question.keys.len(), self.frame()))
    }

    /// Whether something looks at a variable, or at the ones that a pattern takes out of the value.
    fn name_is_looked_at(&mut self, declaration: P<Node>, question: Question<'_>) -> bool {
        let Some(name) = declaration.name() else { return true };
        if name.kind() != Kind::Identifier {
            let is_list = name.kind() == Kind::ArrayBindingPattern;
            for &element in name.elements().iter().filter(|element| element.kind() == Kind::BindingElement) {
                let taken = if is_list || is_rest(element) {
                    None
                } else {
                    element.property_name_or_name().filter(|name| name.kind() != Kind::ComputedPropertyName)
                };
                let keys = match (taken, question.keys.split_first()) {
                    (Some(taken), Some((&first, rest))) if first == taken.text() || first == ANY_KEY => rest,
                    (Some(_), Some(_)) => continue,
                    _ => question.keys,
                };
                if self.name_is_looked_at(element, Question { keys, ..question }) {
                    return true;
                }
            }
            return false;
        }
        let Some((symbol, _)) = self.declaration(name) else { return true };
        let uses = self.uses(symbol, declaration);
        if question.before.is_none() && !uses.fields.is_empty() {
            let is_changed = uses.fields.iter().any(|(field, _)| remaining(field, question.keys).is_some());
            if is_changed {
                return true;
            }
        }
        for one in &uses.reads {
            if !self.spend(1) {
                return true;
            }
            let Some(rest) = remaining(one, question.keys) else { continue };
            if question.before.is_some_and(|place| !self.is_before(one.name, place, Some(declaration))) {
                continue;
            }
            if self.looks(one.whole, Question { keys: rest, ..question }) {
                return true;
            }
        }
        false
    }

    /// Whether what is done with `value` where it is read looks at it.
    fn looks(&mut self, value: P<Node>, question: Question<'_>) -> bool {
        self.nested(|tracer| tracer.looks_within(value, question)).unwrap_or(true)
    }

    fn looks_within(&mut self, value: P<Node>, mut question: Question<'_>) -> bool {
        let mut node = value;
        // For `value.length`, the comparison that follows decides.
        while is_access(node) && key(node) == "length" {
            let Some(object) = inside(node) else { break };
            node = object;
        }
        while let Some(parent) = node.parent() {
            if !self.spend(1) {
                return true;
            }
            match parent.kind() {
                Kind::ParenthesizedExpression
                | Kind::AsExpression
                | Kind::SatisfiesExpression
                | Kind::NonNullExpression
                | Kind::TypeAssertionExpression
                | Kind::AwaitExpression
                | Kind::SpreadElement => {}
                // Under another name, it would be looked for in the wrong place.
                kind if is_collected(kind) && self.scope.is_careful => return true,
                kind if is_collected(kind) => {}
                Kind::PropertyAssignment if parent.initializer() == Some(node) => {}
                Kind::TemplateSpan => {
                    question.is_composed = true;
                    let Some(template) = parent.parent() else { return true };
                    // What a tag does with its values is not known.
                    let is_tagged =
                        template.parent().is_some_and(|outer| outer.kind() == Kind::TaggedTemplateExpression);
                    if is_tagged {
                        return true;
                    }
                    node = template;
                    continue;
                }
                Kind::BinaryExpression => {
                    if let Some(answer) = self.operator_looks(parent, node, &mut question) {
                        return answer;
                    }
                }
                Kind::ConditionalExpression => {
                    if parent.as_conditional_expression().condition == node {
                        return self.decides(parent, question);
                    }
                }
                Kind::PrefixUnaryExpression => {
                    if parent.as_prefix_unary_expression().operator != Kind::ExclamationToken {
                        return true;
                    }
                    if !question.is_flag {
                        return false;
                    }
                }
                Kind::PropertyAccessExpression | Kind::ElementAccessExpression => {
                    if inside(parent) != Some(node) {
                        // A key in a table: only what is in the table gets through.
                        return !is_discarded(parent);
                    }
                    match self.member_looks(parent, question) {
                        Ok(answer) => return answer,
                        Err(next) => {
                            node = next;
                            continue;
                        }
                    }
                }
                Kind::CallExpression | Kind::NewExpression => match self.argument_looks(parent, node, &mut question) {
                    Ok(answer) => return answer,
                    Err(is_composed) => question.is_composed |= is_composed,
                },
                Kind::VariableDeclaration => {
                    if !self.looks_first(parent, question) {
                        return false;
                    }
                    let found = self.name_is_looked_at(parent, question);
                    self.looking.remove(&(parent, question.keys.len(), self.frame()));
                    return found;
                }
                Kind::ForOfStatement => return self.is_element_looked_at(parent, question),
                Kind::TypeOfExpression => return !asks_for_text(parent),
                Kind::IfStatement => return self.decides(parent, question),
                // It leaves the function, is only asked for, or nothing is done with it.
                Kind::ReturnStatement
                | Kind::ArrowFunction
                | Kind::ThrowStatement
                | Kind::ExpressionStatement
                | Kind::WhileStatement
                | Kind::DoStatement
                | Kind::ForStatement
                | Kind::VoidExpression
                | Kind::ExportAssignment
                | Kind::YieldExpression => return false,
                _ => return true,
            }
            node = parent;
        }
        false
    }

    /// For an operator with `node` on one side: whether it looks at the value. None if its result can still hold it.
    fn operator_looks(&mut self, whole: P<Node>, node: P<Node>, question: &mut Question<'_>) -> Option<bool> {
        let operation = whole.as_binary_expression();
        let is_left = operation.left == node;
        match operation.operator_token.kind() {
            Kind::PlusToken => {
                question.is_composed = true;
                None
            }
            // On the left of `&&` it is only asked whether there is a value.
            Kind::AmpersandAmpersandToken if is_left => Some(self.decides(whole, *question)),
            Kind::CommaToken if is_left => Some(false),
            Kind::BarBarToken | Kind::QuestionQuestionToken | Kind::AmpersandAmpersandToken | Kind::CommaToken => None,
            Kind::EqualsToken | Kind::PlusEqualsToken if !is_left => {
                Some(self.is_target_looked_at(operation.left, *question))
            }
            Kind::EqualsEqualsToken
            | Kind::EqualsEqualsEqualsToken
            | Kind::ExclamationEqualsToken
            | Kind::ExclamationEqualsEqualsToken => {
                Some(!is_empty(if is_left { operation.right() } else { operation.left }))
            }
            // `"host" in input` asks whether it is there, but `input in table` whether it is one of a few.
            Kind::InKeyword => Some(is_left),
            Kind::InstanceOfKeyword => Some(false),
            _ => Some(true),
        }
    }

    /// For a loop over the value: whether it looks at the elements.
    fn is_element_looked_at(&mut self, statement: P<Node>, question: Question<'_>) -> bool {
        let list = statement.as_for_in_or_of_statement().initializer;
        if list.kind() != Kind::VariableDeclarationList {
            return true;
        }
        let Some(&variable) = list.as_variable_declaration_list().declarations().nodes().first() else { return true };
        if !self.looks_first(variable, question) {
            return false;
        }
        let keys = question.keys.get(1..).unwrap_or_default();
        let found = self.name_is_looked_at(variable, Question { keys, ..question });
        self.looking.remove(&(variable, question.keys.len(), self.frame()));
        found
    }

    /// For a setting that `choice` asks for, whether that can keep the use from happening: the use is in one of its
    /// branches, or a branch leaves. Printing a warning does not.
    fn decides(&mut self, choice: P<Node>, question: Question<'_>) -> bool {
        if !question.is_flag || !question.keys.is_empty() {
            return false;
        }
        if question.before.is_some_and(|place| is_inside(place, choice)) {
            return true;
        }
        match choice.kind() {
            Kind::IfStatement => {
                let choice = choice.as_if_statement();
                self.leaves(choice.then_statement) || choice.else_statement.is_some_and(|other| self.leaves(other))
            }
            _ => question.before.is_none(),
        }
    }

    /// For an assignment of the value: whether something looks at the variable that gets it.
    fn is_target_looked_at(&mut self, target: P<Node>, question: Question<'_>) -> bool {
        let target = bare(target);
        if target.kind() != Kind::Identifier {
            // A field, which others may look at.
            return true;
        }
        let Some((symbol, declaration)) = self.declaration(target) else { return true };
        if !self.looks_first(declaration, question) {
            return false;
        }
        let uses = self.uses(symbol, declaration);
        let mut found = false;
        for one in &uses.reads {
            if !self.spend(1) {
                return true;
            }
            let Some(rest) = remaining(one, question.keys) else { continue };
            let is_in_time = question.before.is_none_or(|place| self.is_before(one.name, place, Some(declaration)));
            if is_in_time && self.looks(one.whole, Question { keys: rest, ..question }) {
                found = true;
                break;
            }
        }
        self.looking.remove(&(declaration, question.keys.len(), self.frame()));
        found
    }

    /// For `value.name`: whether that looks at the value, or the expression that still holds its text.
    fn member_looks(&mut self, access: P<Node>, question: Question<'_>) -> Result<bool, P<Node>> {
        let name = key(access);
        let mut outer = access;
        while let Some(parent) = outer.parent().filter(|&parent| bare(parent) == access) {
            outer = parent;
        }
        let call = outer.parent().filter(|call| call.kind() == Kind::CallExpression && inside(*call) == Some(outer));
        let Some(call) = call else {
            // `value.length === 0` asks whether there is a value.
            if name == "length" {
                return Ok(outer.parent().is_some_and(|parent| match parent.kind() {
                    Kind::BinaryExpression => {
                        let operation = parent.as_binary_expression();
                        let other = bare(if operation.left == outer { operation.right() } else { operation.left });
                        let operator = operation.operator_token.kind();
                        // `value.length > 1` keeps out all but one character.
                        let is_small = other.kind() == Kind::NumericLiteral
                            && (other.text() == "0"
                                || other.text() == "1"
                                    && matches!(operator, Kind::LessThanToken | Kind::GreaterThanEqualsToken));
                        tsrs_ast::is_assignment_operator(operator) || !is_small
                    }
                    Kind::IfStatement
                    | Kind::ConditionalExpression
                    | Kind::PrefixUnaryExpression
                    | Kind::TemplateSpan => false,
                    _ => true,
                }));
            }
            // A field: only what is asked about it matters.
            return Err(outer);
        };
        let is_kept = matches!(
            name,
            "toString"
                | "valueOf"
                | "trim"
                | "trimStart"
                | "trimEnd"
                | "toLowerCase"
                | "toUpperCase"
                | "slice"
                | "substring"
                | "substr"
                | "normalize"
                | "padStart"
                | "padEnd"
                | "repeat"
                | "concat"
                | "flat"
                | "reverse"
                | "join"
                | "split"
                | "replace"
                | "replaceAll"
                | "get"
                | "getAll"
                | "header"
                | "at"
        );
        // `request.get("x-role")` asks for a header.
        if self.scope.is_careful
            && matches!(name, "get" | "header")
            && question.keys.first().is_some_and(|field| super::wrappers::is_input(field))
        {
            return Ok(false);
        }
        if is_kept {
            return Err(call);
        }
        match name {
            // Listening to a stream reads it.
            "on" | "once" | "addListener" | "setEncoding" | "resume" | "push" | "unshift" => Ok(false),
            "forEach" | "map" | "flatMap" | "filter" | "some" | "every" | "find" | "findIndex" => {
                let function = call.arguments().first().and_then(|&function| self.thing(function));
                match function {
                    Some(Thing::Function(function, _)) => {
                        let is_test = !matches!(name, "forEach" | "map" | "flatMap");
                        let keys = question.keys.get(1..).unwrap_or_default();
                        let looks = self.parameter_is_looked_at(function, 0, Question { keys, ..question });
                        if looks || is_test { Ok(true) } else { Err(call) }
                    }
                    _ => Ok(true),
                }
            }
            _ => Ok(!is_discarded(call)),
        }
    }

    /// For `call(value)`: whether that looks at the value. Otherwise the result can still hold it, and the error tells
    /// whether as a part of a longer text.
    fn argument_looks(&mut self, call: P<Node>, argument: P<Node>, question: &mut Question<'_>) -> Result<bool, bool> {
        let Some(callee) = inside(call).map(core).filter(|&callee| callee != core(argument)) else {
            return Ok(true);
        };
        let Some(position) = call.arguments().iter().position(|&one| one == argument) else { return Ok(true) };
        if is_access(callee) {
            let object = inside(callee).map(core);
            let global = object.filter(|object| object.kind() == Kind::Identifier);
            if let Some(object) = global {
                match object.text() {
                    "console" if self.is_global(object, "console") => return Ok(false),
                    "JSON" if self.is_global(object, "JSON") => return Err(false),
                    "Buffer" if self.is_global(object, "Buffer") && key(callee) != "byteLength" => return Err(false),
                    "Object" if key(callee) == "keys" && self.is_global(object, "Object") => return Ok(false),
                    "Array" if key(callee) == "isArray" && self.is_global(object, "Array") => return Ok(false),
                    _ => {}
                }
            }
            if matches!(key(callee), "push" | "unshift")
                && let Some(list) = global
            {
                return Ok(self.is_target_looked_at(list, *question));
            }
            // A schema that lets any text through checks nothing here, but its result can be looked at.
            if matches!(key(callee), "parse" | "safeParse" | "parseAsync" | "safeParseAsync")
                && let Some(schema) = object
                && self.accepts(schema).is_some()
            {
                if self.lets_text_through(schema, question.keys) != ALL {
                    return Ok(true);
                }
                if key(callee).starts_with("safe") {
                    // The value is under `data` from here on: any look at the result counts.
                    question.keys = &[];
                }
                return Err(false);
            }
        }
        if callee.kind() == Kind::Identifier {
            let name = callee.text();
            if name == "Error" || name.ends_with("Error") && call.kind() == Kind::NewExpression {
                return Ok(false);
            }
            if matches!(name, "String" | "Number" | "parseInt" | "parseFloat" | "URL" | "URLSearchParams" | "Boolean")
                && self.is_global(callee, name)
            {
                return Err(false);
            }
        }
        let is_careful = self.scope.is_careful;
        let scope = if is_careful { self.scope } else { self.anywhere() };
        match self.within(scope, |tracer| tracer.thing(callee)) {
            Some(Thing::Export(export))
                if matches!(export.module, "child_process" | "path" | "url" | "querystring" | "util") =>
            {
                Err(true)
            }
            // What a wrapper makes is another matter: its handler would have to be known.
            Some(Thing::Function(_, Some(_))) if is_careful => Ok(true),
            Some(Thing::Function(function, _)) => {
                if self.parameter_is_looked_at(function, position, *question) {
                    // The answer of a look that cannot stop anything is lost if nobody uses it.
                    // It can also change the value, which is no different here.
                    return Ok(is_careful || !is_discarded(call) || self.can_stop(function));
                }
                Err(false)
            }
            // A longer text that is handed to something for its effect alone, such as a log.
            _ if question.is_composed && is_discarded(call) => Ok(false),
            _ => Ok(true),
        }
    }

    /// Whether `function` can end what its caller does: by an error, or by ending the program.
    fn can_stop(&mut self, function: P<Node>) -> bool {
        let mut found = false;
        let mut nodes = 0_usize;
        below(function, &mut |node| {
            nodes = nodes.saturating_add(1);
            // Functions that are called here can throw as well. Only their own code would tell.
            found |= matches!(node.kind(), Kind::ThrowStatement | Kind::NewExpression)
                || node.kind() == Kind::CallExpression && !is_test_call(node);
            !found
        });
        self.spend(nodes) && found
    }

    /// Whether `earlier` can have run when `later` runs, in the same run of the function. `declaration` is that of the
    /// variable in question, if it may keep its value from one round of a loop to the next.
    pub(super) fn is_before(&mut self, earlier: P<Node>, later: P<Node>, declaration: Option<P<Node>>) -> bool {
        let (Some(first), Some(second)) = (self.unit(earlier), self.unit(later)) else { return true };
        let mut target = later;
        let mut is_ordered = true;
        if first != second {
            if !self.is_in(later, first) {
                // In a function of its own, which can run at any time.
                return true;
            }
            // `later` is in a function inside. Where that is written matters only if it runs right there.
            while let Some(function) = self.unit(target).filter(|&function| function != first) {
                if !self.spend(1) {
                    return true;
                }
                is_ordered &= self.runs_at_once(function);
                target = function;
            }
        }
        let position = |node: P<Node>| node.pos().source_offset();
        // Up from `earlier` to what holds both.
        let mut node = earlier;
        let mut leaves = false;
        let mut holder = None;
        while let Some(parent) = node.parent() {
            if !self.spend(1) {
                return true;
            }
            if is_inside(target, parent) {
                holder = Some(parent);
                break;
            }
            leaves |= self.always_leaves(parent, node);
            node = parent;
        }
        let Some(holder) = holder else { return true };
        let is_repeated = self.is_repeated(holder, declaration);
        if is_repeated {
            return true;
        }
        if leaves || (is_ordered && position(earlier) >= position(target)) {
            return false;
        }
        !self.are_alternatives(holder, node, target)
    }

    /// Whether the same run of a function never gets to both of these: they are in two branches of one choice.
    fn are_apart(&mut self, one: P<Node>, other: P<Node>, declaration: P<Node>) -> bool {
        let mut node = one;
        while let Some(parent) = node.parent().filter(|_| self.spend(1)) {
            if is_inside(other, parent) {
                return !self.is_repeated(parent, Some(declaration)) && self.are_alternatives(parent, node, other);
            }
            node = parent;
        }
        false
    }

    /// Whether `node` is in a loop that the variable is declared outside of.
    fn is_repeated(&mut self, node: P<Node>, declaration: Option<P<Node>>) -> bool {
        let Some(declaration) = declaration else { return false };
        let mut outer = Some(node);
        while let Some(one) = outer.filter(|_| self.spend(1)) {
            if tsrs_ast::is_iteration_statement(one, false) {
                return !is_inside(declaration, one);
            }
            if tsrs_ast::is_function_like(one) {
                return false;
            }
            outer = one.parent();
        }
        false
    }

    /// Whether only one of the parts of `holder` that `one` and `other` are in can run.
    fn are_alternatives(&mut self, holder: P<Node>, one: P<Node>, other: P<Node>) -> bool {
        let is_in = |part: P<Node>| is_inside(other, part);
        match holder.kind() {
            Kind::IfStatement => {
                let choice = holder.as_if_statement();
                let second = choice.else_statement;
                (one == choice.then_statement && second.is_some_and(is_in))
                    || (Some(one) == second && is_in(choice.then_statement))
            }
            Kind::ConditionalExpression => {
                let choice = holder.as_conditional_expression();
                (one == choice.when_true && is_in(choice.when_false))
                    || (one == choice.when_false && is_in(choice.when_true))
            }
            Kind::CaseBlock => {
                let statements = one.statements();
                statements.last().is_some_and(|&last| self.leaves(last))
            }
            _ => false,
        }
    }

    /// Whether the statements in `block` from `first` on always end with leaving it for good.
    fn always_leaves(&mut self, block: P<Node>, first: P<Node>) -> bool {
        match block.kind() {
            Kind::Block => {
                let Some((&last, others)) = block.statements().split_last() else { return false };
                // `continue` can go to a loop further out before the end is reached.
                self.leaves(last) && (first == last || !others.iter().any(|&one| self.can_jump(one)))
            }
            Kind::ReturnStatement | Kind::ThrowStatement => {
                // `return check(value)` is itself the end, but not for what is inside the same expression.
                true
            }
            _ => false,
        }
    }

    fn can_jump(&mut self, statement: P<Node>) -> bool {
        let is_jump = |node: P<Node>| matches!(node.kind(), Kind::BreakStatement | Kind::ContinueStatement);
        let (mut nodes, mut found) = (0_usize, is_jump(statement));
        below(statement, &mut |node| {
            nodes = nodes.saturating_add(1);
            found |= is_jump(node);
            !found && !tsrs_ast::is_function_like(node)
        });
        !self.spend(nodes) || found
    }

    pub(super) fn leaves(&mut self, statement: P<Node>) -> bool {
        match statement.kind() {
            Kind::ReturnStatement | Kind::ThrowStatement | Kind::BreakStatement | Kind::ContinueStatement => true,
            Kind::Block => statement.statements().last().is_some_and(|&last| self.leaves(last)),
            Kind::IfStatement => {
                let choice = statement.as_if_statement();
                choice.else_statement.is_some_and(|other| self.leaves(other)) && self.leaves(choice.then_statement)
            }
            Kind::ExpressionStatement => {
                self.spend(1);
                inside(statement).is_some_and(|value| {
                    value.kind() == Kind::CallExpression
                        && self.context.checker.get_type_at_location(value).flags().intersects(TypeFlags::Never)
                })
            }
            _ => false,
        }
    }
}

/// What is left of `keys` after those that `read` already names. None if it reads something else. A read of a part
/// further inside is about the value as well.
fn remaining<'k>(read: &Read, keys: &'k [&'static str]) -> Option<&'k [&'static str]> {
    let is_same = read.keys.iter().zip(keys).all(|(one, other)| one == other || *one == ANY_KEY || *other == ANY_KEY);
    is_same.then(|| keys.get(read.keys.len()..).unwrap_or_default())
}

/// Whether the value becomes a part of a list or an object.
const fn is_collected(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::SpreadAssignment
            | Kind::ArrayLiteralExpression
            | Kind::ObjectLiteralExpression
            | Kind::ShorthandPropertyAssignment
    )
}

/// `undefined`, `null` or an empty text.
fn is_empty(value: P<Node>) -> bool {
    let value = bare(value);
    match value.kind() {
        Kind::NullKeyword => true,
        Kind::Identifier => value.text() == "undefined",
        Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral => value.text().is_empty(),
        _ => false,
    }
}

/// Whether `typeof value` is only asked for a text, or for a value at all. `typeof value === "number"` keeps every
/// dangerous text out.
fn asks_for_text(question: P<Node>) -> bool {
    let mut node = question;
    while let Some(parent) = node.parent().filter(|&parent| bare(parent) == question) {
        node = parent;
    }
    let Some(comparison) = node.parent().filter(|parent| parent.kind() == Kind::BinaryExpression) else {
        // Printed, or the subject of a `switch`.
        return node.parent().is_none_or(|parent| parent.kind() != Kind::SwitchStatement);
    };
    let comparison = comparison.as_binary_expression();
    let other = core(if comparison.left == node { comparison.right() } else { comparison.left });
    tsrs_ast::is_string_literal_like(other) && matches!(other.text(), "string" | "undefined" | "object" | "function")
}

/// Whether nobody uses the result of `node`.
fn is_discarded(node: P<Node>) -> bool {
    let mut node = node;
    while let Some(parent) = node.parent() {
        match parent.kind() {
            Kind::ExpressionStatement => return true,
            Kind::ParenthesizedExpression | Kind::AwaitExpression | Kind::VoidExpression | Kind::NonNullExpression => {
                node = parent;
            }
            _ => return false,
        }
    }
    false
}

/// `/text/.test(value)` and the like, which only answer.
fn is_test_call(call: P<Node>) -> bool {
    let name = inside(call).map(core).filter(|&callee| is_access(callee)).map(key);
    matches!(
        name,
        Some(
            "test"
                | "includes"
                | "startsWith"
                | "endsWith"
                | "match"
                | "indexOf"
                | "some"
                | "every"
                | "log"
                | "warn"
                | "error"
                | "info"
                | "debug"
        )
    )
}

pub(super) fn is_rest(declaration: P<Node>) -> bool {
    match declaration.kind() {
        Kind::Parameter => declaration.as_parameter_declaration().dot_dot_dot_token().is_some(),
        Kind::BindingElement => declaration.as_binding_element().dot_dot_dot_token().is_some(),
        _ => false,
    }
}

fn mentions_arguments(function: P<Node>) -> bool {
    let mut found = false;
    below(function, &mut |node| {
        found |= node.kind() == Kind::Identifier && node.text() == "arguments";
        !found
    });
    found
}

/// Whether `node` is within `outer`, for two nodes of one file.
pub(super) fn is_inside(node: P<Node>, outer: P<Node>) -> bool {
    outer.pos().source_offset() <= node.pos().source_offset()
        && node.end().source_offset() <= outer.end().source_offset()
}
