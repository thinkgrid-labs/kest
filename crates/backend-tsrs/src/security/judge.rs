//! Decides whether the checks before a command keep a command of somebody else out.
//!
//! That a check is good is hard to prove, but that it is not takes one text: one that starts a command of its own,
//! wherever it stands in a command line, and that gets through all checks. A few such texts are tried. Some of them begin
//! or end with what a check asks for, such as `https://`. If none gets through, or if a check does something that cannot
//! be tried, the value counts as "not known", as before.

use std::rc::Rc;

use tsrs_ast::{Kind, Node};
use tsrs_core::P;

use super::checks::is_inside;
use super::library::Thing;
use super::trace::{Around, Form, Input, Part, Tracer, Value, is_access, key};
use super::trial::{End, Trial, Val, shown};
use crate::behavior::below;

/// Runs `id` without quotes, in `'` and in `"`, in the shells of a POSIX system and in `cmd.exe`.
const COMMAND: &str = "$(id)'$(id)'&id&\"&id&\"";

/// The same for shells of a POSIX system, where nothing before it is in quotes and there is a word before it.
const AFTER_WORD: &str = ";id;";

/// The same after a word of its own. There is no space at the end, because `trim` could cut it off.
const ON_A_LINE: &str = "\nid\na";

/// Most texts that are tried in one file: one bit each, and one that is never used, so that they are never [`ALL`].
const MOST: usize = 63;

/// Most texts that are tried because a check looks for something inside a text.
const WITHIN: usize = 8;

/// Longest beginning or end that is taken from a check.
const LONGEST: usize = 60;

/// Most checks of one value that are tried.
const CHECKS: usize = 8;

/// How many variables the answer of a check is followed through.
const VARIABLES: usize = 3;

/// For an input that nothing looked at.
pub(super) const ALL: u64 = u64::MAX;

/// A place that looks at a value, and the use that comes after it.
pub(super) type Look = (P<Node>, P<Node>);

/// The texts that are tried, each with a command in it.
pub(super) struct Probes {
    texts: Vec<Rc<str>>,
    /// Those that only work outside of quotes, one bit each: those with `;`, and those with a new line.
    after_word: u64,
    on_a_line: u64,
    starts: Vec<String>,
    ends: Vec<String>,
    within: usize,
}

impl Probes {
    pub(super) fn new() -> Self {
        let mut probes = Self {
            texts: Vec::new(),
            after_word: 0,
            on_a_line: 0,
            starts: Vec::new(),
            ends: vec![String::new()],
            within: 0,
        };
        for start in ["", "/", "a1", "http://a/", "https://a/"] {
            probes.add(&format!("{start}{COMMAND}"));
            probes.starts.push(start.to_owned());
        }
        probes.add(&format!("{COMMAND}@a.aa"));
        probes.after_word |= probes.add(AFTER_WORD);
        probes.add_open("a1");
        probes
    }

    pub(super) const fn len(&self) -> usize {
        self.texts.len()
    }

    fn get(&self, index: usize) -> Option<Rc<str>> {
        self.texts.get(index).cloned()
    }

    /// One of those in `passing`, for a message.
    pub(super) fn example(&self, passing: u64) -> Option<String> {
        self.get(usize::try_from(passing.trailing_zeros()).ok()?).map(|text| shown(&text))
    }

    /// Those that start a command when they stand where `shape` has this input.
    pub(super) fn that_run(&self, shape: &[Part], input: &Rc<Input>) -> u64 {
        if shape.contains(&Part::Fixed(Around::Unread)) {
            return 0;
        }
        let everywhere = !(self.after_word | self.on_a_line);
        let is_open = input.form == Form::Same
            && shape.iter().all(|part| match part {
                Part::Fixed(around) => matches!(around, Around::Nothing | Around::Words),
                Part::Outside(other) => other == input,
                _ => false,
            });
        let first = shape.iter().find(|part| **part != Part::Fixed(Around::Nothing));
        match (is_open, first) {
            (true, Some(Part::Fixed(_))) => ALL,
            (true, _) => everywhere | self.on_a_line,
            _ => everywhere,
        }
    }

    /// Adds `text` and gives its bit. 0 if it is there already, or if there are too many.
    fn add(&mut self, text: &str) -> u64 {
        if self.texts.len() >= MOST || self.texts.iter().any(|known| **known == *text) {
            return 0;
        }
        let bit = bit(self.texts.len());
        self.texts.push(text.into());
        bit
    }

    fn add_open(&mut self, start: &str) {
        self.after_word |= self.add(&format!("{start}{AFTER_WORD}"));
        self.on_a_line |= self.add(&format!("{start}{ON_A_LINE}"));
    }

    fn start(&mut self, start: &str) {
        if !self.starts.iter().any(|known| known == start) {
            for end in self.ends.clone() {
                self.add(&format!("{start}{COMMAND}{end}"));
            }
            self.starts.push(start.to_owned());
        }
    }

    /// A check asks for a text that starts like this.
    pub(super) fn suggest_start(&mut self, start: &str) {
        if is_plain(start) && !self.starts.iter().any(|known| known == start) {
            self.start(start);
            self.add_open(start);
        }
    }

    pub(super) fn suggest_end(&mut self, end: &str) {
        if is_plain(end) && !self.ends.iter().any(|known| known == end) {
            for start in self.starts.clone() {
                self.add(&format!("{start}{COMMAND}{end}"));
            }
            self.ends.push(end.to_owned());
        }
    }

    /// A check looks for this anywhere. Most of these keep something out, so only the first few are tried.
    pub(super) fn suggest_within(&mut self, part: &str) {
        if self.within < WITHIN && is_plain(part) && !self.starts.iter().any(|known| known == part) {
            self.within = self.within.saturating_add(1);
            self.start(part);
        }
    }
}

/// What is known about the checks at one place, for one input.
#[derive(Clone)]
pub(super) struct Answers {
    input: Rc<Input>,
    /// Which texts were tried, one bit each, and which of them got through.
    tried: u64,
    passing: u64,
}

impl Answers {
    pub(super) fn keep(&mut self, count: usize) {
        self.tried = kept(self.tried, self.passing, count);
    }
}

/// Of the texts in `tried`, those whose answer still holds when values are worked out again: those that got through, and
/// the first `count`. A value that a check looks at can be older than the other texts, and lack them.
fn kept(tried: u64, passing: u64, count: usize) -> u64 {
    tried & (bit(count).saturating_sub(1) | passing)
}

pub(super) fn bit(index: usize) -> u64 {
    u32::try_from(index).ok().and_then(|index| 1_u64.checked_shl(index)).unwrap_or(0)
}

/// Whether a shell reads nothing special in `text`, so that the command after it still runs.
fn is_plain(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= LONGEST
        && text.chars().all(|one| one.is_ascii_alphanumeric() || " ._/:@=,-".contains(one) || !one.is_ascii())
}

impl Tracer<'_, '_> {
    /// `value` after `looks` at what `keys` lead to in it: with what gets through all of them.
    pub(super) fn judged(&mut self, value: Value, keys: &[&'static str], looks: &[Look]) -> Value {
        value
            .into_iter()
            .map(|shape| {
                shape
                    .into_iter()
                    .map(|part| match part {
                        Part::Outside(input) => self.judged_input(&input, keys, looks),
                        Part::Fixed(_) | Part::Safe => part,
                        _ => Part::Unknown,
                    })
                    .collect()
            })
            .collect()
    }

    fn judged_input(&mut self, input: &Rc<Input>, keys: &[&'static str], looks: &[Look]) -> Part {
        let mut target = vec![vec![Part::Outside(Rc::clone(input))]];
        for &key in keys {
            target = self.member(target, key);
        }
        let target = match target.pop() {
            Some(mut shape) if target.is_empty() && shape.len() == 1 => shape.pop(),
            _ => None,
        };
        let Some(Part::Outside(target)) = target else { return Part::Unknown };
        if looks.len() > CHECKS || target.form == Form::Cut || self.tries == 0 {
            return Part::Unknown;
        }
        // While a check is tried, only what comes before it counts.
        let place = (looks.to_vec(), self.aiming_at(None));
        let known = self.answers.get(&place).and_then(|known| known.iter().find(|one| one.input.is_same(&target)));
        let mut answers = known.cloned().unwrap_or_else(|| Answers { input: Rc::clone(&target), tried: 0, passing: 0 });
        let lowest = std::mem::replace(&mut self.lowest, usize::MAX);
        let outer = std::mem::take(&mut self.inputs);
        self.trying(|tracer| {
            let mut index = 0_usize;
            // Whether all texts get through, if that does not depend on the text.
            let mut always = None;
            // The checks can ask for more texts while they are tried.
            while let Some(text) = tracer.probes.get(index) {
                let bit = bit(index);
                if input.passing & bit & !answers.tried != 0 {
                    let mut trial = Trial::new(Some(Rc::clone(&target)), index, text);
                    let gets_past =
                        |tracer: &mut Self| looks.iter().all(|&look| tracer.gets_past(look, VARIABLES, &mut trial));
                    let is_through = always.unwrap_or_else(|| tracer.within(place.1, gets_past));
                    if is_through {
                        answers.passing |= bit;
                    }
                    if !trial.is_used {
                        always = Some(is_through);
                    }
                    answers.tried |= bit;
                }
                index = index.saturating_add(1);
            }
        });
        self.inputs = outer;
        let passing = answers.passing & input.passing;
        // Within a value that is made from itself, the next answer can be another one.
        if self.lowest == usize::MAX {
            let known = self.answers.entry(place).or_default();
            known.retain(|one| !one.input.is_same(&target));
            known.push(answers);
        }
        self.lowest = self.lowest.min(lowest);
        if passing == 0 {
            return Part::Unknown;
        }
        let mut input = Rc::clone(input);
        Rc::make_mut(&mut input).passing = passing;
        Part::Outside(input)
    }

    /// Whether the text that is tried gets from `look` to the use after it. False also if that is not known.
    fn gets_past(&mut self, (look, until): Look, variables: usize, trial: &mut Trial) -> bool {
        self.way_past(look, until, variables, trial).unwrap_or(false)
    }

    fn way_past(&mut self, look: P<Node>, until: P<Node>, variables: usize, trial: &mut Trial) -> Option<bool> {
        // A look in a function that a list calls at once is one where that function is written.
        let mut look = look;
        loop {
            let unit = self.unit(look)?;
            if self.is_in(until, unit) {
                break;
            }
            if !self.runs_at_once(unit) {
                return None;
            }
            look = unit;
        }
        // Up to what holds both.
        let mut part = look;
        let holder = loop {
            let parent = part.parent().filter(|_| self.spend(1))?;
            if is_inside(until, parent) {
                break parent;
            }
            part = parent;
        };
        match holder.kind() {
            Kind::IfStatement => {
                let choice = holder.as_if_statement();
                if part != choice.expression() {
                    return None;
                }
                let is_first = is_inside(until, choice.then_statement());
                Some(self.holds(part, trial)? == is_first)
            }
            Kind::ConditionalExpression => {
                let choice = holder.as_conditional_expression();
                if part != choice.condition {
                    return None;
                }
                let is_first = is_inside(until, choice.when_true);
                Some(self.holds(part, trial)? == is_first)
            }
            Kind::BinaryExpression => {
                let operation = holder.as_binary_expression();
                if part != operation.left {
                    return None;
                }
                match operation.operator_token.kind() {
                    Kind::AmpersandAmpersandToken => self.holds(part, trial),
                    Kind::BarBarToken => self.holds(part, trial).map(|holds| !holds),
                    _ => None,
                }
            }
            Kind::Block | Kind::SourceFile | Kind::ModuleBlock | Kind::CaseClause | Kind::DefaultClause => {
                // In a loop, what comes later can be a look at the round before. That is not tried.
                if part.pos().source_offset() >= until.pos().source_offset() {
                    return None;
                }
                if part.kind() == Kind::VariableStatement {
                    return self.answer_is_used(part, look, until, variables, trial);
                }
                trial.goes_on_for_now = false;
                let is_next = self.run(part, trial)? == End::Next;
                (!trial.goes_on_for_now || self.is_right_after(until, part, holder)).then_some(is_next)
            }
            _ => None,
        }
    }

    /// Whether nothing between `part` and `until`, both in `holder`, can notice a promise that failed or an answer that was
    /// sent: `until` is reached without waiting, and nothing asks about the answer.
    fn is_right_after(&mut self, until: P<Node>, part: P<Node>, holder: P<Node>) -> bool {
        let mut unit = self.unit(until);
        while let Some(function) = unit.filter(|&function| Some(function) != self.unit(part)) {
            if !self.runs_at_once(function) {
                return false;
            }
            unit = self.unit(function);
        }
        let (start, end) = (part.end().source_offset(), until.pos().source_offset());
        let (mut nodes, mut found) = (0_usize, false);
        below(holder, &mut |node| {
            nodes = nodes.saturating_add(1);
            let is_between = node.pos().source_offset() >= start && node.end().source_offset() <= end;
            found |= is_between
                && (node.kind() == Kind::AwaitExpression
                    || is_access(node)
                        && matches!(key(node), "headersSent" | "writableEnded" | "finished" | "destroyed" | "sent"));
            !found
        });
        self.spend(nodes) && !found
    }

    /// The same for `const answer = check(value)`: what is done with the answer decides.
    fn answer_is_used(
        &mut self,
        statement: P<Node>,
        look: P<Node>,
        until: P<Node>,
        variables: usize,
        trial: &mut Trial,
    ) -> Option<bool> {
        let left = variables.checked_sub(1)?;
        let list = statement.as_variable_statement().declaration_list();
        for &declaration in list.as_variable_declaration_list().declarations().nodes() {
            if !is_inside(look, declaration) {
                continue;
            }
            let value = self.tried(declaration.initializer()?, trial)?;
            let names = declaration.name()?;
            let names = if names.kind() == Kind::ArrayBindingPattern {
                names.elements().iter().copied().filter(|one| one.kind() == Kind::BindingElement).collect()
            } else {
                vec![declaration]
            };
            for variable in names {
                let name = variable.name().filter(|name| name.kind() == Kind::Identifier)?;
                let (symbol, _) = self.declaration(name)?;
                let uses = self.uses(symbol, variable);
                if !uses.is_constant() || !uses.is_unchanged() {
                    return None;
                }
                for read in &uses.reads {
                    if !self.is_before(read.name, until, Some(variable)) {
                        continue;
                    }
                    // Not everything that is done with a text is a look at it, but an answer is there to be asked.
                    let is_asked = !matches!(value, Val::Text(_)) || self.is_look(read, until);
                    if is_asked && !self.gets_past((read.name, until), left, trial) {
                        return Some(false);
                    }
                }
            }
        }
        Some(true)
    }

    /// The texts that `test` says yes to.
    pub(super) fn that_pass(&mut self, mut test: impl FnMut(&mut Self, &mut Trial) -> Option<bool>) -> u64 {
        if self.tries == 0 {
            return 0;
        }
        self.trying(|tracer| {
            let (mut passing, mut index) = (0, 0_usize);
            while let Some(text) = tracer.probes.get(index) {
                let mut trial = Trial::new(None, index, text);
                if test(tracer, &mut trial) == Some(true) {
                    passing |= bit(index);
                }
                index = index.saturating_add(1);
            }
            passing
        })
    }

    /// The texts for which the function `test` gives something that counts as yes.
    pub(super) fn that_please(&mut self, test: P<Node>) -> u64 {
        let Some(Thing::Function(asked, _)) = self.thing(test) else { return 0 };
        self.that_pass(|tracer, trial| {
            let value = Val::Text(trial.text.to_string());
            tracer.answer_to(asked, value, trial).map(|answer| answer.is_true())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{AFTER_WORD, ALL, COMMAND, MOST, ON_A_LINE, Probes, kept};

    #[test]
    fn what_a_check_asks_for_is_tried() {
        let mut probes = Probes::new();
        let first = probes.len();
        probes.suggest_start("git ");
        probes.suggest_end(".txt");
        probes.suggest_start("git ");
        assert!(probes.texts.iter().any(|text| **text == *format!("git {COMMAND}.txt")));
        assert_eq!(probes.len(), first + 3 + 6);
        // What means something to a shell could keep the command from running.
        for start in ["", "a'", "#", "a\\", "a\nb", &"a".repeat(61)] {
            probes.suggest_start(start);
        }
        assert_eq!(probes.len(), first + 3 + 6);
        for number in 0..200 {
            probes.suggest_within(&format!("w{number}"));
        }
        assert!(probes.len() < 40, "{}", probes.len());
        for number in 0..200 {
            probes.suggest_start(&format!("s{number}"));
        }
        assert_eq!(probes.len(), MOST);
        assert_eq!((1_u64 << MOST) & ALL, 1 << 63);
        assert_eq!(probes.example(0b10).as_deref(), Some(format!("/{COMMAND}").as_str()));
        assert_eq!(probes.example(0), None);
    }

    #[test]
    fn a_no_of_a_late_text_is_not_kept() {
        assert_eq!(kept(0b1_1111, 0b1_0010, 3), 0b1_0111);
        assert_eq!(kept(0b1_1111, 0, MOST), 0b1_1111);
    }

    /// The claim that everything else here rests on.
    #[test]
    fn the_command_runs_wherever_it_stands() -> std::io::Result<()> {
        use std::process::Command;
        let directory = std::env::temp_dir().join(format!("kest-command-{}", std::process::id()));
        std::fs::create_dir_all(&directory)?;
        let made = directory.join("made");
        let everywhere = ["ls X", "ls \"X\"", "ls 'X'", "ls aXa", "ls \"a X\" b", "ls 'a X' b", "X", "ls -- X | sort"];
        let mut cases: Vec<(&str, String)> = everywhere.map(|around| (around, COMMAND.to_owned())).to_vec();
        if cfg!(unix) {
            for around in ["ls X", "ls -a=X.txt", "ls X 'a' | sort", "ls X \"a\""] {
                cases.extend([(around, AFTER_WORD.to_owned()), (around, format!("a{ON_A_LINE}"))]);
            }
            cases.extend(["X", "X | sort"].map(|around| (around, format!("a{ON_A_LINE}"))));
        }
        for (around, command) in cases {
            let line = around.replace('X', &command.replace("id", "echo>made"));
            #[cfg(unix)]
            let mut shell = {
                let mut shell = Command::new("/bin/sh");
                shell.arg("-c").arg(&line);
                shell
            };
            #[cfg(windows)]
            let mut shell = {
                use std::os::windows::process::CommandExt;
                let mut shell = Command::new("cmd.exe");
                shell.raw_arg(format!("/d /s /c \"{line}\""));
                shell
            };
            shell.current_dir(&directory).output()?;
            // `cmd.exe` knows no single quotes, but with `&` they do not matter there.
            assert!(made.exists(), "{line}");
            std::fs::remove_file(&made)?;
        }
        std::fs::remove_dir_all(&directory)
    }
}
