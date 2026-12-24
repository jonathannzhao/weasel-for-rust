// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! One automaton for all patterns of a recognizer. It answers a weaker question than the regular
//! expressions do, but in a nanosecond per character: which patterns could have a match that ends
//! where the input ends? Constructs it does not model make the answer "maybe", never "no".
use super::ByteSet;
use std::collections::HashMap;

/// Limits for patterns that would explode; those are left to the regular expressions.
const MAX_INSTRUCTIONS: usize = 2000;
const MAX_STATES: usize = 1000;
const MAX_DEPTH: usize = 40;

enum Node {
    /// Matches the empty text. Also stands for assertions that are not checked here.
    Empty,
    One(ByteSet),
    Start,
    End,
    All(Vec<Node>),
    Any(Vec<Node>),
    Repeat(Box<Node>, u32, Option<u32>),
}

fn ascii(f: impl Fn(u8) -> bool) -> ByteSet {
    ByteSet::of_bytes((0..128).filter(|b| f(*b)))
}
fn negate(s: ByteSet) -> ByteSet {
    ascii(|b| !s.contains(b))
}

/// Reads the Perl syntax of regular expressions; `None` for anything unusual.
struct Parser<'a> {
    rest: std::iter::Peekable<std::str::Chars<'a>>,
    depth: usize,
}
impl Parser<'_> {
    fn parse(pattern: &str) -> Option<Node> {
        let mut p = Parser { rest: pattern.chars().peekable(), depth: 0 };
        let node = p.alternatives()?;
        p.rest.next().is_none().then_some(node)
    }
    fn eat(&mut self, c: char) -> bool {
        self.rest.next_if_eq(&c).is_some()
    }
    fn alternatives(&mut self) -> Option<Node> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return None;
        }
        let mut choices = vec![self.sequence()?];
        while self.eat('|') {
            choices.push(self.sequence()?);
        }
        self.depth -= 1;
        Some(if choices.len() == 1 { choices.pop()? } else { Node::Any(choices) })
    }
    fn sequence(&mut self) -> Option<Node> {
        let mut items = Vec::new();
        while let Some(&c) = self.rest.peek() {
            if c == '|' || c == ')' {
                break;
            }
            let atom = self.atom()?;
            items.push(self.repeats(atom)?);
        }
        Some(Node::All(items))
    }
    fn repeats(&mut self, mut atom: Node) -> Option<Node> {
        loop {
            let (min, max) = match self.rest.peek() {
                Some('*') => (0, None),
                Some('+') => (1, None),
                Some('?') => (0, Some(1)),
                Some('{') => {
                    // a brace that starts no repeat is an ordinary character
                    let mut ahead = self.rest.clone();
                    ahead.next();
                    if !ahead.peek().is_some_and(char::is_ascii_digit) {
                        return Some(atom);
                    }
                    self.rest.next();
                    let min = self.number()?;
                    let max = match self.rest.peek()? {
                        ',' => {
                            self.rest.next();
                            if self.rest.peek() == Some(&'}') { None } else { Some(self.number()?) }
                        }
                        _ => Some(min),
                    };
                    if self.rest.peek() != Some(&'}') {
                        return None;
                    }
                    (min, max)
                }
                _ => return Some(atom),
            };
            self.rest.next();
            // lazy or possessive: the same texts match, or fewer
            if !self.eat('?') {
                self.eat('+');
            }
            atom = Node::Repeat(Box::new(atom), min, max);
        }
    }
    fn number(&mut self) -> Option<u32> {
        let mut n: Option<u32> = None;
        while let Some(d) = self.rest.peek().and_then(|c| c.to_digit(10)) {
            n = Some(n.unwrap_or(0).checked_mul(10)?.checked_add(d)?);
            self.rest.next();
        }
        n
    }
    fn atom(&mut self) -> Option<Node> {
        Some(match self.rest.next()? {
            '^' => Node::Start,
            '$' => Node::End,
            '.' => Node::One(ascii(|_| true)),
            '(' => return self.group(),
            '[' => Node::One(self.class()?),
            '\\' => return self.escape(),
            // a repeat of nothing
            '*' | '+' | '?' => return None,
            c => Node::One(Self::literal(c)),
        })
    }
    /// The input is known to be ASCII, so other characters match nothing.
    fn literal(c: char) -> ByteSet {
        ByteSet::of_bytes(u8::try_from(c).ok().filter(u8::is_ascii))
    }
    fn group(&mut self) -> Option<Node> {
        let mut assertion = false;
        if self.eat('?') {
            match self.rest.next()? {
                ':' | '>' => {}
                '=' | '!' => assertion = true,
                '<' if matches!(self.rest.peek(), Some('=' | '!')) => {
                    self.rest.next();
                    assertion = true;
                }
                _ => return None,
            }
        }
        let inner = self.alternatives()?;
        self.eat(')').then_some(if assertion { Node::Empty } else { inner })
    }
    fn shorthand(c: char) -> Option<ByteSet> {
        let set = match c.to_ascii_lowercase() {
            'd' => ascii(|b| b.is_ascii_digit()),
            'w' => ascii(|b| b.is_ascii_alphanumeric() || b == b'_'),
            's' => ascii(|b| matches!(b, b' ' | 9..=13)),
            _ => return None,
        };
        Some(if c.is_ascii_uppercase() { negate(set) } else { set })
    }
    fn escape(&mut self) -> Option<Node> {
        let c = self.rest.next()?;
        if let Some(set) = Self::shorthand(c) {
            return Some(Node::One(set));
        }
        Some(match c {
            'b' | 'B' | '<' | '>' => Node::Empty,
            'A' => Node::Start,
            'z' | 'Z' => Node::End,
            // whatever the group has matched
            '1'..='9' => Node::Repeat(Box::new(Node::One(ascii(|_| true))), 0, None),
            c if c.is_ascii_punctuation() || c == ' ' => Node::One(Self::literal(c)),
            _ => return None,
        })
    }
    fn class(&mut self) -> Option<ByteSet> {
        let negated = self.eat('^');
        let mut set = ByteSet::default();
        let mut first = true;
        loop {
            let c = self.rest.next()?;
            let low = match c {
                ']' if !first => break,
                '[' if matches!(self.rest.peek(), Some(':' | '.' | '=')) => {
                    self.posix_class(&mut set)?;
                    first = false;
                    continue;
                }
                '\\' => {
                    let e = self.rest.next()?;
                    if let Some(s) = Self::shorthand(e) {
                        set = ascii(|b| set.contains(b) || s.contains(b));
                        first = false;
                        continue;
                    }
                    e.is_ascii_punctuation().then_some(e)?
                }
                c => c,
            };
            first = false;
            let mut high = low;
            if self.rest.peek() == Some(&'-') {
                let mut ahead = self.rest.clone();
                ahead.next();
                match ahead.next()? {
                    ']' => {}
                    '\\' | '[' => return None,
                    c => {
                        high = c;
                        self.rest = ahead;
                    }
                }
            }
            for c in low..=high.min('\x7f') {
                set.insert(c as u8);
            }
        }
        Some(if negated { negate(set) } else { set })
    }
    fn posix_class(&mut self, set: &mut ByteSet) -> Option<()> {
        if !self.eat(':') {
            return None;
        }
        let mut name = String::new();
        while let Some(c) = self.rest.next_if(char::is_ascii_lowercase) {
            name.push(c);
        }
        if !(self.eat(':') && self.eat(']')) {
            return None;
        }
        let member: fn(&u8) -> bool = match name.as_str() {
            "alpha" => u8::is_ascii_alphabetic,
            "digit" => u8::is_ascii_digit,
            "alnum" => u8::is_ascii_alphanumeric,
            "lower" => u8::is_ascii_lowercase,
            "upper" => u8::is_ascii_uppercase,
            "punct" => u8::is_ascii_punctuation,
            _ => return None,
        };
        (0..128u8).filter(member).for_each(|b| set.insert(b));
        Some(())
    }
}

enum Instruction {
    One(ByteSet, usize),
    Start(usize),
    End(usize),
    Split(Vec<usize>),
    /// Patterns are numbered; the last bit stands for all from 63 on.
    Match(u32),
}

#[derive(Default)]
struct Program {
    code: Vec<Instruction>,
}
impl Program {
    fn push(&mut self, i: Instruction) -> usize {
        self.code.push(i);
        self.code.len() - 1
    }
    /// Compiles `node` followed by `next`; returns where to begin.
    fn compile(&mut self, node: &Node, next: usize) -> Option<usize> {
        if self.code.len() > MAX_INSTRUCTIONS {
            return None;
        }
        Some(match node {
            Node::Empty => next,
            Node::One(s) => self.push(Instruction::One(*s, next)),
            Node::Start => self.push(Instruction::Start(next)),
            Node::End => self.push(Instruction::End(next)),
            Node::All(items) => items.iter().rev().try_fold(next, |n, i| self.compile(i, n))?,
            Node::Any(choices) => {
                let targets = choices.iter().map(|c| self.compile(c, next)).collect::<Option<Vec<_>>>()?;
                self.push(Instruction::Split(targets))
            }
            Node::Repeat(node, min, max) => {
                let mut at = match max {
                    None => {
                        let split = self.push(Instruction::Split(Vec::new()));
                        let body = self.compile(node, split)?;
                        self.code[split] = Instruction::Split(vec![body, next]);
                        split
                    }
                    Some(max) => {
                        let mut at = next;
                        for _ in *min..*max {
                            let body = self.compile(node, at)?;
                            at = self.push(Instruction::Split(vec![body, next]));
                        }
                        at
                    }
                };
                for _ in 0..*min {
                    at = self.compile(node, at)?;
                }
                at
            }
        })
    }
    /// The instructions that wait for something, reachable from `roots` without reading anything.
    fn closure(&self, mut roots: Vec<usize>, start: bool, end: bool) -> Vec<u16> {
        let mut seen = vec![false; self.code.len()];
        let mut set = Vec::new();
        while let Some(i) = roots.pop() {
            if std::mem::replace(&mut seen[i], true) {
                continue;
            }
            match &self.code[i] {
                Instruction::Split(targets) => roots.extend(targets),
                Instruction::Start(next) => roots.extend(start.then_some(*next)),
                Instruction::End(next) if end => roots.push(*next),
                _ => set.push(i as u16),
            }
        }
        set.sort_unstable();
        set
    }
}

pub struct Filter {
    /// Column of the table for each byte; 0 for bytes the patterns were not analyzed for.
    column: [u8; 256],
    columns: usize,
    table: Vec<u16>,
    /// The patterns that may match if the input ends in a state.
    accepts: Vec<u64>,
}
/// The state after a byte that was not analyzed: everything may match.
const LOST: u16 = 0;
pub const FIRST: u16 = 1;

impl Filter {
    pub fn new<'a>(patterns: impl IntoIterator<Item = &'a str>) -> Option<Filter> {
        let mut program = Program::default();
        let mut starts = Vec::new();
        // patterns that could not be read
        let mut always = 0;
        for (i, p) in patterns.into_iter().enumerate() {
            let bit = i.min(63) as u32;
            let accept = program.push(Instruction::Match(bit));
            match Parser::parse(p) {
                Some(node) => starts.push(program.compile(&node, accept)?),
                None => always |= 1 << bit,
            }
        }

        // bytes that no pattern tells apart share a column
        let mut column = [0; 256];
        let mut samples = vec![0u8];
        let mut signatures: HashMap<Vec<bool>, u8> = HashMap::new();
        for b in 0x20..0x80u8 {
            let signature = program.code.iter().map(|i| matches!(i, Instruction::One(s, _) if s.contains(b))).collect();
            column[b as usize] = *signatures.entry(signature).or_insert_with(|| {
                samples.push(b);
                (samples.len() - 1) as u8
            });
        }

        let mut filter = Filter { column, columns: samples.len(), table: vec![LOST; samples.len()], accepts: vec![u64::MAX] };
        // a match may begin anywhere, but only the first position is a start
        let first = program.closure(starts.clone(), true, false);
        let later: Vec<usize> = program.closure(starts, false, false).into_iter().map(usize::from).collect();
        let mut numbers: HashMap<Vec<u16>, u16> = HashMap::from([(first.clone(), FIRST)]);
        let mut states = vec![first];
        let mut done = 0;
        while done < states.len() {
            if states.len() > MAX_STATES {
                return None;
            }
            let state = states[done].clone();
            let at_end = program.closure(state.iter().map(|i| *i as usize).collect(), true, true);
            filter.accepts.push(at_end.iter().fold(always, |mask, i| match program.code[*i as usize] {
                Instruction::Match(bit) => mask | 1 << bit,
                _ => mask,
            }));
            filter.table.push(LOST);
            for sample in &samples[1..] {
                let mut roots = later.clone();
                roots.extend(state.iter().filter_map(|i| match &program.code[*i as usize] {
                    Instruction::One(s, next) if s.contains(*sample) => Some(*next),
                    _ => None,
                }));
                let next = program.closure(roots, false, false);
                let number = states.len() as u16 + FIRST;
                let number = *numbers.entry(next).or_insert_with_key(|set| {
                    states.push(set.clone());
                    number
                });
                filter.table.push(number);
            }
            done += 1;
        }
        Some(filter)
    }
    #[inline]
    pub fn step(&self, state: u16, b: u8) -> u16 {
        // in range by construction; a wrong state would only mean "maybe"
        let i = state as usize * self.columns + self.column[b as usize] as usize;
        self.table.get(i).copied().unwrap_or(LOST)
    }
    #[inline]
    pub fn accepts(&self, state: u16) -> u64 {
        self.accepts.get(state as usize).copied().unwrap_or(u64::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rime_dict::regex::Regex;

    fn run(f: &Filter, s: &str) -> u64 {
        f.accepts(s.bytes().fold(FIRST, |state, b| f.step(state, b)))
    }

    /// The official patterns of several schemas plus syntax at the edges.
    const PATTERNS: &[&str] = &[
        "^[A-Za-z][-_.0-9A-Za-z]*@.*$",
        "^/([0-9]0?|[A-Za-z]+)$",
        "`[a-z]*'?$",
        "[A-Z][-_+.'0-9A-Za-z]*$",
        "^(www[.]|https?:|ftp[.:]|mailto:|file:).*$|^[a-z]+[.].+$",
        "`[a-z]*'?$|[a-z]+'$",
        "^R[0-9]+[.]?[0-9]*",
        "^N[0-9]{1,8}",
        "^U[a-f0-9]+",
        "^(?:ab|cd)*?e{2,}$",
        "(?<!a)b$",
        "^a(?=b)b?$",
        "\\d+\\.\\d*$",
        "[^a-z ]{2}$",
        "([a-c])\\1$",
        "[[:upper:][:digit:]]x$",
        "[]a]+$",
        "^$",
        "a{b$",
        "(x|)$",
        "z(a*)*$",
        "ü$",
    ];

    #[test]
    fn never_denies_a_match_at_the_end() {
        let regexes: Vec<Regex> = PATTERNS.iter().map(|p| Regex::new(p).unwrap()).collect();
        let filter = Filter::new(PATTERNS.iter().copied()).unwrap();
        // all short texts over a few telling characters, then longer random ones
        let alphabet = b"abzRNU019.@:/`'-xe {]";
        let mut texts = vec![String::new()];
        for len in 0..3 {
            let grown: Vec<String> = texts
                .iter()
                .filter(|t| t.len() == len)
                .flat_map(|t| alphabet.iter().map(move |c| format!("{t}{}", *c as char)))
                .collect();
            texts.extend(grown);
        }
        let mut seed = 1u64;
        let mut random = |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n
        };
        for _ in 0..20000 {
            let len = 4 + random(12);
            texts.push((0..len).map(|_| alphabet[random(alphabet.len())] as char).collect());
        }
        let (mut hits, mut maybes) = (0, 0);
        for t in &texts {
            let mask = run(&filter, t);
            for (i, r) in regexes.iter().enumerate() {
                let hit = r.find(t).is_some_and(|m| m.1 == t.len());
                assert!(!hit || mask >> i & 1 != 0, "/{}/ matches {t:?}", PATTERNS[i]);
                hits += hit as usize;
                maybes += (mask >> i & 1) as usize;
            }
        }
        assert!(hits > 1000 && maybes < 2 * hits, "{hits} matches, {maybes} candidates");
    }

    #[test]
    fn plain_letters_are_done_at_once() {
        let filter = Filter::new(PATTERNS[..5].iter().copied()).unwrap();
        assert_eq!(run(&filter, "zhongguorenmin"), 0);
        assert_eq!(run(&filter, "www"), 0);
        assert_eq!(run(&filter, "www."), 1 << 4);
        assert_eq!(run(&filter, "a@b"), 1 << 0);
        assert_eq!(run(&filter, "nihaoA"), 1 << 3);
        assert_ne!(run(&filter, "nü"), 0, "only ASCII was analyzed");
    }

    #[test]
    fn stays_small_for_a_schema_with_many_patterns() {
        let patterns = [
            "^/([0-9]|10|[A-Za-z]+)$",
            "^uU[a-z]+$",
            "^U[a-f0-9]+",
            "^R[0-9]+[.]?[0-9]*",
            "^N[0-9]{1,8}",
            "^cC.+",
            "^[A-Za-z]+[.].*",
            "^[A-Za-z]+:.*",
            "^[A-Za-z]+_.*",
            PATTERNS[0],
            PATTERNS[3],
            PATTERNS[4],
        ];
        let filter = Filter::new(patterns).unwrap();
        assert!(filter.accepts.len() < 150, "{} states", filter.accepts.len());
        assert_eq!(run(&filter, "womenxuyaobazhegewentijiejue"), 0);
        assert_eq!(run(&filter, "N20261223"), 1 << 4 | 1 << 10);
        assert_eq!(run(&filter, "cC1+2"), 1 << 5 | 1 << 10);
    }

    #[test]
    fn gives_up_on_what_it_cannot_model() {
        let filter = Filter::new(["(?i)abc", "^x$"]).unwrap();
        assert_eq!(run(&filter, "nothing"), 1);
        assert_eq!(run(&filter, "x"), 3);
        assert!(Filter::new(["(((a{60}){60}){60}){60}"]).is_none());
    }
}
