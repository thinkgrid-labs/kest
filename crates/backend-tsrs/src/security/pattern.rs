//! Runs a regular expression of the source on a short text, to see whether a check lets that text through.
//!
//! Only the answer of `test` is needed, so all places that a match can have reached are followed at once, as the bits of
//! one number. Nothing is tried twice, and an expression that takes a backtracking engine forever takes no longer than
//! any other. What is not supported, such as a back reference, gives no answer at all.

/// Longest expression that is read.
const LONGEST: usize = 1_000;

/// Longest text: one bit for each place in it, and one for its end.
const LONGEST_TEXT: usize = 127;

/// How deep groups can be nested.
const DEEPEST: usize = 40;

/// How many steps one text can take.
const STEPS: usize = 20_000;

/// Characters of ASCII, one bit each. In a text, places take the same form.
type Set = u128;

const DIGITS: Set = between('0', '9');
const LOWER: Set = between('a', 'z');
const UPPER: Set = between('A', 'Z');
const WORDS: Set = DIGITS | LOWER | UPPER | only('_');
const LINE_ENDS: Set = only('\n') | only('\r');
/// Tab, line feed, vertical tab, form feed, carriage return and space.
const SPACES: Set = between('\t', '\r') | only(' ');

/// One character. None of them if it is not in ASCII, which a text to try never holds.
const fn only(one: char) -> Set {
    if one.is_ascii() { 1 << (one as u32) } else { 0 }
}

const fn between(first: char, last: char) -> Set {
    (only(last) | only(last).wrapping_sub(1)) & !only(first).wrapping_sub(1)
}

const fn both_cases(set: Set) -> Set {
    set | (set & UPPER) << 32 | (set & LOWER) >> 32
}

/// One of the ways that `|` separates.
type Way = Vec<Piece>;

#[derive(Clone, Debug)]
enum Piece {
    One(Set),
    Start,
    End,
    /// `\b`, or `\B` for false.
    Edge(bool),
    Group(Vec<Way>),
    /// `(?=...)`, or `(?!...)` for false.
    Ahead(Vec<Way>, bool),
    Repeat {
        piece: Box<Self>,
        least: u32,
        most: u32,
    },
}

#[derive(Clone, Copy, Default)]
struct Flags {
    ignores_case: bool,
    has_lines: bool,
    dot_is_all: bool,
}

/// A regular expression that can be tried.
pub(super) struct Pattern {
    ways: Vec<Way>,
    has_lines: bool,
}

impl Pattern {
    /// Reads `/source/flags`. None if there is anything in it that is not supported. That includes the flags `g` and `y`,
    /// with which the answer depends on what was asked before.
    pub(super) fn read(literal: &str) -> Option<Self> {
        let (source, letters) = literal.strip_prefix('/')?.rsplit_once('/')?;
        if source.len() > LONGEST {
            return None;
        }
        let mut flags = Flags::default();
        for letter in letters.chars() {
            match letter {
                'i' => flags.ignores_case = true,
                'm' => flags.has_lines = true,
                's' => flags.dot_is_all = true,
                'u' | 'd' => {}
                _ => return None,
            }
        }
        let mut reader = Reader { left: source.chars().rev().collect(), flags, depth: 0 };
        let ways = reader.ways()?;
        reader.left.is_empty().then_some(Self { ways, has_lines: flags.has_lines })
    }

    /// Whether the expression matches anywhere in `text`. None if that takes too long, or for a text that is too long or
    /// not in ASCII.
    pub(super) fn matches(&self, text: &str) -> Option<bool> {
        if !text.is_ascii() || text.len() > LONGEST_TEXT {
            return None;
        }
        let unused = u32::try_from(LONGEST_TEXT.checked_sub(text.len())?).ok()?;
        let mut run = Run { text: text.as_bytes(), has_lines: self.has_lines, left: STEPS };
        Some(run.ways(&self.ways, Set::MAX >> unused)? != 0)
    }

    /// The text that every match starts with, at the start of what is tried. Empty if there is none.
    pub(super) fn beginning(&self) -> String {
        match &self.ways[..] {
            [way] if matches!(way.first(), Some(Piece::Start)) => way.iter().skip(1).map_while(single).collect(),
            _ => String::new(),
        }
    }

    /// The same for the end.
    pub(super) fn ending(&self) -> String {
        let [way] = &self.ways[..] else { return String::new() };
        if !matches!(way.last(), Some(Piece::End)) {
            return String::new();
        }
        let mut end: Vec<char> = way.iter().rev().skip(1).map_while(single).collect();
        end.reverse();
        end.into_iter().collect()
    }
}

/// The only character that `piece` stands for, or the small one of the two that the flag `i` makes of it.
fn single(piece: &Piece) -> Option<char> {
    let Piece::One(set) = piece else { return None };
    let small = if set & LOWER == 0 { *set } else { set & LOWER };
    let is_single = small.is_power_of_two() && (*set == small || *set == both_cases(small));
    is_single.then(|| u8::try_from(small.trailing_zeros()).ok().map(char::from)).flatten()
}

/// Reads an expression from left to right.
struct Reader {
    /// What is left to read, the next character last.
    left: Vec<char>,
    flags: Flags,
    depth: usize,
}

impl Reader {
    fn is_next(&self, one: char) -> bool {
        self.left.last() == Some(&one)
    }

    fn takes(&mut self, one: char) -> bool {
        let is_it = self.is_next(one);
        if is_it {
            self.left.pop();
        }
        is_it
    }

    /// All ways up to the end of the group.
    fn ways(&mut self) -> Option<Vec<Way>> {
        self.depth = self.depth.checked_add(1).filter(|&depth| depth <= DEEPEST)?;
        let mut ways = vec![Vec::new()];
        while let Some(&next) = self.left.last() {
            match next {
                ')' => break,
                '|' => {
                    self.left.pop();
                    ways.push(Vec::new());
                }
                _ => {
                    let piece = self.repeated()?;
                    ways.last_mut()?.push(piece);
                }
            }
        }
        self.depth = self.depth.saturating_sub(1);
        Some(ways)
    }

    fn repeated(&mut self) -> Option<Piece> {
        let piece = self.piece()?;
        let (least, most) = match self.left.last() {
            Some('*') => (0, u32::MAX),
            Some('+') => (1, u32::MAX),
            Some('?') => (0, 1),
            Some('{') => {
                self.left.pop();
                let least = self.number()?;
                let most = if !self.takes(',') {
                    least
                } else if self.is_next('}') {
                    u32::MAX
                } else {
                    self.number()?
                };
                if !self.is_next('}') || least > most {
                    return None;
                }
                (least, most)
            }
            _ => return Some(piece),
        };
        self.left.pop();
        // Whether it takes as much or as little as it can makes no difference to the answer.
        self.takes('?');
        let can_repeat = matches!(piece, Piece::One(_) | Piece::Group(_));
        can_repeat.then(|| Piece::Repeat { piece: Box::new(piece), least, most })
    }

    fn number(&mut self) -> Option<u32> {
        let mut digits = String::new();
        while let Some(digit) = self.left.pop_if(|next| next.is_ascii_digit()) {
            digits.push(digit);
        }
        digits.parse().ok()
    }

    fn piece(&mut self) -> Option<Piece> {
        Some(match self.left.pop()? {
            '^' => Piece::Start,
            '$' => Piece::End,
            '.' => Piece::One(if self.flags.dot_is_all { Set::MAX } else { !LINE_ENDS }),
            '(' => self.group()?,
            '[' => Piece::One(self.class()?),
            '\\' => {
                if self.takes('b') {
                    Piece::Edge(true)
                } else if self.takes('B') {
                    Piece::Edge(false)
                } else {
                    let (set, _) = self.escaped()?;
                    self.one(set)
                }
            }
            '*' | '+' | '?' | '{' | '}' | ']' => return None,
            other if other.is_ascii() || !self.flags.ignores_case => self.one(only(other)),
            _ => return None,
        })
    }

    fn one(&self, set: Set) -> Piece {
        Piece::One(if self.flags.ignores_case { both_cases(set) } else { set })
    }

    fn group(&mut self) -> Option<Piece> {
        let mut ahead = None;
        if self.takes('?') {
            match self.left.pop()? {
                ':' => {}
                '=' => ahead = Some(true),
                '!' => ahead = Some(false),
                '<' if !self.is_next('=') && !self.is_next('!') => while self.left.pop()? != '>' {},
                _ => return None,
            }
        }
        let ways = self.ways()?;
        self.takes(')').then_some(match ahead {
            Some(is_there) => Piece::Ahead(ways, is_there),
            None => Piece::Group(ways),
        })
    }

    /// What `[...]` stands for.
    fn class(&mut self) -> Option<Set> {
        let is_negated = self.takes('^');
        let mut all: Set = 0;
        while !self.takes(']') {
            let (set, first) = self.member()?;
            // `-` is a character of its own at the end and next to a whole class.
            let is_range = self.is_next('-') && !self.left.ends_with(&[']', '-']);
            if !is_range {
                all |= set;
                continue;
            }
            self.left.pop();
            let (_, last) = self.member()?;
            let (first, last) = (first?, last?);
            if !first.is_ascii() || !last.is_ascii() || first > last {
                return None;
            }
            all |= between(first, last);
        }
        if self.flags.ignores_case {
            all = both_cases(all);
        }
        Some(if is_negated { !all } else { all })
    }

    /// A character in a class, or a class such as `\d`, which is no single one.
    fn member(&mut self) -> Option<(Set, Option<char>)> {
        match self.left.pop()? {
            '\\' if self.takes('b') => Some((only('\u{8}'), Some('\u{8}'))),
            '\\' => self.escaped(),
            other if other.is_ascii() || !self.flags.ignores_case => Some((only(other), Some(other))),
            _ => None,
        }
    }

    fn escaped(&mut self) -> Option<(Set, Option<char>)> {
        let one = match self.left.pop()? {
            'd' => return Some((DIGITS, None)),
            'D' => return Some((!DIGITS, None)),
            'w' => return Some((WORDS, None)),
            'W' => return Some((!WORDS, None)),
            's' => return Some((SPACES, None)),
            'S' => return Some((!SPACES, None)),
            't' => '\t',
            'n' => '\n',
            'v' => '\u{b}',
            'f' => '\u{c}',
            'r' => '\r',
            '0' if !self.left.last().is_some_and(char::is_ascii_digit) => '\0',
            'x' => self.code(2)?,
            'u' => self.code(4)?,
            other if other.is_ascii_punctuation() || other == ' ' => other,
            _ => return None,
        };
        (one.is_ascii() || !self.flags.ignores_case).then_some((only(one), Some(one)))
    }

    fn code(&mut self, digits: usize) -> Option<char> {
        let mut code = 0_u32;
        for _ in 0..digits {
            code = code.checked_mul(16)?.checked_add(self.left.pop()?.to_digit(16)?)?;
        }
        char::from_u32(code)
    }
}

/// One text that is tried.
struct Run<'t> {
    text: &'t [u8],
    has_lines: bool,
    left: usize,
}

impl Run<'_> {
    /// The places that can be reached from `places` on any of `ways`.
    fn ways(&mut self, ways: &[Way], places: Set) -> Option<Set> {
        let mut ends = 0;
        for way in ways {
            let mut here = places;
            for piece in way {
                if here == 0 {
                    break;
                }
                here = self.piece(piece, here)?;
            }
            ends |= here;
        }
        Some(ends)
    }

    fn piece(&mut self, piece: &Piece, places: Set) -> Option<Set> {
        self.left = self.left.checked_sub(1)?;
        Some(match piece {
            Piece::One(set) => (places & self.places(|_, next| next.is_some_and(|next| set & only(next) != 0))) << 1,
            Piece::Start => {
                let has_lines = self.has_lines;
                places & self.places(|last, _| last.is_none_or(|last| has_lines && LINE_ENDS & only(last) != 0))
            }
            Piece::End => {
                let has_lines = self.has_lines;
                places & self.places(|_, next| next.is_none_or(|next| has_lines && LINE_ENDS & only(next) != 0))
            }
            Piece::Edge(is_edge) => {
                let is_word = |one: Option<char>| one.is_some_and(|one| WORDS & only(one) != 0);
                places & self.places(|last, next| (is_word(last) != is_word(next)) == *is_edge)
            }
            Piece::Group(ways) => self.ways(ways, places)?,
            Piece::Ahead(ways, is_there) => {
                let (mut left, mut kept) = (places, 0);
                while left != 0 {
                    let place = left.isolate_lowest_one();
                    left ^= place;
                    if (self.ways(ways, place)? != 0) == *is_there {
                        kept |= place;
                    }
                }
                kept
            }
            Piece::Repeat { piece, least, most } => {
                let (mut here, mut ends) = (places, if *least == 0 { places } else { 0 });
                for round in 1..=*most {
                    let next = self.piece(piece, here)?;
                    let is_enough = round >= *least;
                    // From the same places, every further round leads to the same places.
                    if next == here || next == 0 {
                        ends |= next;
                        break;
                    }
                    if is_enough {
                        if next & !ends == 0 {
                            break;
                        }
                        ends |= next;
                    }
                    here = next;
                }
                ends
            }
        })
    }

    /// The places for which `is_right` holds, given the characters before and after them.
    fn places(&self, is_right: impl Fn(Option<char>, Option<char>) -> bool) -> Set {
        let (mut all, mut last, mut place) = (0, None, 1);
        for next in self.text.iter().map(|&byte| Some(char::from(byte))).chain([None]) {
            if is_right(last, next) {
                all |= place;
            }
            last = next;
            place <<= 1;
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::Pattern;

    fn is_match(literal: &str, text: &str) -> Option<bool> {
        Pattern::read(literal)?.matches(text)
    }

    #[test]
    fn it_answers_as_the_language_does() {
        // Each line was tried with Node.js.
        let cases = [
            ("/a/", "cab", true),
            ("/^a/", "cab", false),
            ("/^a$/", "a\n", false),
            ("/^a$/m", "b\na\nc", true),
            ("/^[a-z0-9.-]+$/", "host.example-1", true),
            ("/^[a-z0-9.-]+$/", "host;id", false),
            ("/^[a-z0-9.-]+/", "host;id", true),
            ("/[a-z0-9.-]+$/", "host;id", true),
            ("/^\\w+$/", "a_1", true),
            ("/^\\w+$/", "a-1", false),
            ("/^\\S+$/", "$(id)", true),
            ("/^\\S+$/", "a b", false),
            ("/^.+$/", "a\nb", false),
            ("/^.+$/s", "a\nb", true),
            ("/[;&|`]/", "a&b", true),
            ("/[^\\w\\s-]/", "a b-c", false),
            ("/[^\\w\\s-]/", "a$b", true),
            ("/^(?:foo|bar)$/", "bar", true),
            ("/^(?:foo|bar)$/", "barf", false),
            ("/^foo|bar$/", "food", true),
            ("/^(?!-)[\\w-]+$/", "-rf", false),
            ("/^(?!-)[\\w-]+$/", "a-rf", true),
            ("/^(?=.*\\d)\\w+$/", "abc", false),
            ("/^(?=.*\\d)\\w+$/", "ab1", true),
            ("/^\\d{1,3}(\\.\\d{1,3}){3}$/", "10.0.0.255", true),
            ("/^\\d{1,3}(\\.\\d{1,3}){3}$/", "10.0.0", false),
            ("/^\\d{4,}$/", "123", false),
            ("/^a{2}$/", "aaa", false),
            ("/^(a|ab)(c|bcd)$/", "abcd", true),
            ("/^(a*)*$/", "b", false),
            ("/^(a?){3}$/", "aa", true),
            ("/^(a|b?)+c$/", "abac", true),
            ("/\\bid\\b/", "$(id)", true),
            ("/\\bid\\b/", "kid", false),
            ("/\\Bid/", "kid", true),
            ("/^HOST$/i", "host", true),
            ("/^[^a-z]$/i", "Q", false),
            ("/[\\]\\\\]/", "]", true),
            ("/^[a\\-z]+$/", "m", false),
            ("/^[\\w-]+$/", "a-b", true),
            ("/^\\x61\\u0062$/", "ab", true),
            ("/^[é]$/", "a", false),
            ("/^[^é]$/", "a", true),
            ("/^(?<name>a)$/", "a", true),
            ("/^a+?$/", "aaa", true),
            ("/^[^]$/", "\n", true),
            ("/[]/", "a", false),
            ("/^$/", "", true),
        ];
        for (literal, text, expected) in cases {
            assert_eq!(is_match(literal, text), Some(expected), "{literal} on {text:?}");
        }
    }

    #[test]
    fn what_is_not_supported_gives_no_answer() {
        let literals = [
            "/a/g",
            "/a/y",
            "/a/v",
            "/(a)\\1/",
            "/(?<=a)b/",
            "/(?<!a)b/",
            "/\\p{L}/u",
            "/(?=a)*b/",
            "/a{,3}/",
            "/{/",
            "/(?i:a)/",
            "/k/x",
            "/[z-a]/",
            "/\\cA/",
            "/(a/",
            "/a)/",
            "/é/i",
            "/a{3,2}/",
            "a",
            "/a{99999999999}/",
        ];
        for literal in literals {
            assert_eq!(is_match(literal, "a"), None, "{literal}");
        }
        assert_eq!(is_match("/a/", "é"), None);
        assert_eq!(is_match("/a/", &"a".repeat(128)), None);
        assert_eq!(is_match("/a$/", &"a".repeat(127)), Some(true));
    }

    #[test]
    fn a_hostile_expression_ends_soon() {
        let text = format!("{}!", "a".repeat(100));
        for (literal, expected) in
            [("/^(a+)+$/", false), ("/^(a|a)*$/", false), ("/^(a|aa)+$/", false), ("/^(.*)*$/", true)]
        {
            assert_eq!(is_match(literal, &text), Some(expected), "{literal}");
        }
        // The answer may be missing here, but it comes at once.
        for literal in ["/^((a{1,99}){1,99}){1,99}$/", &format!("/^{}a{}$/", "(".repeat(30), "{0,99999})".repeat(30))] {
            assert_ne!(is_match(literal, &text), Some(true), "{literal}");
        }
        assert!(Pattern::read(&format!("/{}a{}/", "(".repeat(50), ")".repeat(50))).is_none());
        assert!(Pattern::read(&format!("/{}/", "a".repeat(1_001))).is_none());
    }

    #[test]
    fn the_fixed_text_at_both_ends_is_known() {
        let cases = [
            ("/^https:\\/\\/a/", "https://a", ""),
            ("/^\\/data\\/[a-z]+/", "/data/", ""),
            ("/^ab?/", "a", ""),
            ("/^a|b$/", "", ""),
            ("/\\.txt$/", "", ".txt"),
            ("/^v\\d+\\.log$/i", "v", ".log"),
            ("/a/", "", ""),
        ];
        for (literal, beginning, ending) in cases {
            let both = Pattern::read(literal).map(|pattern| (pattern.beginning(), pattern.ending()));
            assert_eq!(both, Some((beginning.to_owned(), ending.to_owned())), "{literal}");
        }
    }
}
