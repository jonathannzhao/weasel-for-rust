// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Learns from texts that the user has written, such as the thesis he is working on.
//!
//! A schema names a folder for them in the user's directory, and the pack that their words go to:
//!
//! ```yaml
//! texts:
//!   folder: texts     # plain texts in there
//!   pack: my_texts    # also in translator/packs
//! ```
//!
//! Two kinds of words are worth knowing: those that the dictionary has but takes for rare, and terms that it does not have.
//! A term is a chain of words that comes again and again and does not begin or end with a word like 的. Nothing is written
//! to the user's dictionary: the pack is made anew from the texts whenever they change, and a text that is taken away is
//! forgotten. What usually follows what in the texts is counted by the engine itself, see `word_choice::Lessons`; it gets
//! them as one file beside the compiled dictionaries, `my_texts.txt`.
use crate::Deployer;
use crate::adopt::is_han;
use crate::switcher::selected_schemas;
use rime_config::Config;
use rime_dict::hash::{FxHashMap, FxHashSet, fingerprint};
use rime_dict::table::Table;
use rayon::prelude::*;
use std::fmt::Write;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// A word of the texts.
#[derive(Clone, Debug, PartialEq)]
pub struct Term {
    pub text: String,
    /// Numbers of its syllables.
    pub code: Vec<u32>,
    /// How often it is there.
    pub count: u32,
    /// How often it would be in what the dictionary was made from, if the user had written a part of that.
    pub weight: f64,
    /// The dictionary does not have it.
    pub new: bool,
    /// How often it stands in the one text where it stands most often, and which that is.
    pub best: u32,
    pub best_text: usize,
    /// The texts that it stands in, one bit each.
    mask: u64,
}

/// What the texts have, and where.
pub struct Terms {
    /// The words and terms, the most frequent ones first.
    pub found: Vec<Term>,
    /// How many of them stand in each text, in the order of the texts.
    pub in_text: Vec<usize>,
    /// The new terms that belong to one text more than to the others, the most so first, with how often they stand
    /// in the one where they do most.
    pub typical: Vec<(String, u32)>,
}

/// That part.
const SHARE: f64 = 0.2;
/// Words of the dictionary are not longer.
const LONGEST: usize = 8;
/// A term has no more words, and no more characters.
const WORDS: usize = 6;
const CHARACTERS: usize = 12;
/// In a text with fewer words than that two times are enough for a term.
const SHORT: usize = 20_000;
/// The most that are kept.
const MOST: usize = 30_000;
/// What is part of something longer nearly every time is not a term itself.
const ALWAYS: f64 = 0.8;
/// Terms do not begin or end with one of these; \u{88ab} is the sign of the passive.
const LITTLE: &str = "的了是在和与及或而但也都就又还要会能可将把对从到向以于之其此该这那哪个们着过吗呢吧啊呀地得所\u{88ab}让给比等很更最不没有我你他她它您咱谁上下中里内外前后时并且若则因为由使令如一二三两几每各某另只才再已正仅便却虽即";
/// A word of the dictionary that is so common there is one of them as well, unless the texts have it much more often.
const COMMON: f64 = 1e-3;
const TYPICAL: f64 = 4.0;
/// Characters that are read at most, the latest texts first. A shelf of books has fewer.
const ENOUGH: usize = 10_000_000;
/// How many of the terms that are most at home in one text are reported.
const TYPICALS: usize = 60;
/// What the names of such files end with.
pub const PLAIN_TEXTS: [&str; 3] = ["txt", "md", "tex"];

#[derive(Clone, Copy)]
struct Known {
    /// Logarithm of the weight.
    weight: f32,
    node: u32,
}

/// What has been counted of one context: how often, in which texts, and in which of them most often.
#[derive(Clone, Copy, Default)]
struct Stat {
    count: u32,
    best: u32,
    best_text: u16,
    /// What stands in it from the text that is being read.
    run: u32,
    last: u16,
    mask: u64,
}

/// The cheapest way to reach a place in a text, and the word that ends there.
#[derive(Clone, Copy)]
struct Cut {
    cost: f32,
    /// In characters.
    len: u8,
    /// The dictionary has this word; otherwise it is one character that it does not have.
    known: bool,
}

/// At most half of the processors, so that the computer stays usable while texts are learned; but two, because less
/// than that leaves the work waiting on itself.
fn processors() -> usize {
    let all = std::thread::available_parallelism().map_or(1, |n| n.get());
    all.div_ceil(2).max(2).min(all)
}

/// A set of numbers in bits, `2^bits` of them. What is asked of it is never missed; a place that is set for a number
/// that is not there only lets a word of the dictionary through that nothing in the texts matches.
struct Bits(Vec<u64>);
impl Bits {
    fn new(bits: u32) -> Bits {
        Bits(vec![0; (1usize << bits) / 64])
    }
    fn place(&self, n: u64) -> (usize, u64) {
        let i = n & (self.0.len() as u64 * 64 - 1);
        ((i / 64) as usize, 1 << (i % 64))
    }
    fn set(&mut self, n: u64) {
        let (word, bit) = self.place(n);
        self.0[word] |= bit;
    }
    fn has(&self, n: u64) -> bool {
        let (word, bit) = self.place(n);
        self.0[word] & bit != 0
    }
}
/// Spreads the bits of a number, so that a few of them do not all come to lie in one place.
fn mix(n: u64) -> u64 {
    let h = n.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    h ^ h >> 29
}

/// Finds the words of some texts, the most frequent ones first.
pub fn words_of(table: &Table, texts: &[String]) -> Vec<Term> {
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    terms_of(table, &texts).found
}

/// The words and terms of the texts, and which text each of them is at home in.
pub fn terms_of(table: &Table, texts: &[&str]) -> Terms {
    let mut runs: Vec<&str> = Vec::new();
    let mut runs_in: Vec<u16> = Vec::new();
    for (i, text) in texts.iter().enumerate() {
        for run in text.split(|c| !is_han(c)).filter(|r| !r.is_empty()) {
            runs.push(run);
            runs_in.push(i.min(u16::MAX as usize) as u16);
        }
    }
    // Of the dictionary only what can be in the texts: a word that stands in them has all its characters, its pairs and,
    // if it is longer, its triples and quads there as well. The more is asked, the fewer words of the dictionary have to
    // be looked at afterwards, which costs more than this. Bits are enough for that: one that is set for a sequence
    // that is not there only brings a word of the dictionary into question that no place of the texts matches.
    let mut single: FxHashSet<char> = FxHashSet::default();
    let mut singles = Bits::new(16);
    let mut pairs = Bits::new(23);
    let mut triples = Bits::new(23);
    let mut quads = Bits::new(23);
    let pair = |a: char, b: char| (a as u64) << 32 | b as u64;
    let triple = |a: char, b: char, c: char| (a as u64) | (b as u64) << 21 | (c as u64) << 42;
    let quad = |a: char, b: char, c: char, d: char| {
        let k = triple(a, b, c) ^ (d as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        k ^ k >> 29
    };
    for run in &runs {
        let (mut back1, mut back2, mut back3) = ('\0', '\0', '\0');
        let mut seen = 0usize;
        for c in run.chars() {
            if (c as u32) < 0x1_0000 {
                singles.set(c as u64);
            } else {
                single.insert(c);
            }
            seen += 1;
            if seen >= 2 {
                pairs.set(mix(pair(back1, c)));
            }
            if seen >= 3 {
                triples.set(mix(triple(back2, back1, c)));
            }
            if seen >= 4 {
                quads.set(mix(quad(back3, back2, back1, c)));
            }
            (back3, back2, back1) = (back2, back1, c);
        }
    }
    let one = |c: char| if (c as u32) < 0x1_0000 { singles.has(c as u64) } else { single.contains(&c) };
    let may_be = |word: &str| {
        let mut chars = word.chars();
        let Some(a) = chars.next().filter(|c| one(*c)) else { return false };
        let Some(b) = chars.next() else { return true };
        let Some(c) = chars.next() else { return pairs.has(mix(pair(a, b))) };
        let Some(d) = chars.next() else { return triples.has(mix(triple(a, b, c))) };
        // a quad that is there has its triple and its pair there as well
        let mut window = [a, b, c, d];
        loop {
            if !quads.has(mix(quad(window[0], window[1], window[2], window[3]))) {
                return false;
            }
            match chars.next() {
                Some(next) => window = [window[1], window[2], window[3], next],
                None => return true,
            }
        }
    };
    /// What the walk over one part of the dictionary finds: the weight sums of its entries in the order they are
    /// visited, and the words that can be in the texts.
    type Walked<'a> = (Vec<f64>, FxHashMap<&'a str, Known>);
    /// Walks the subtrees of the root children `from..to`, the last one first, as one walk over the whole trie does.
    fn walk<'a>(table: &'a Table, from: u32, to: u32, may_be: &(impl Fn(&str) -> bool + Sync)) -> Walked<'a> {
        let mut exps = Vec::new();
        let mut known: FxHashMap<&'a str, Known> = FxHashMap::default();
        let mut stack = Vec::new();
        let mut take = |weight: f32, text: &'a str, node: u32| {
            exps.push((weight as f64).exp());
            if may_be(text) {
                let k = known.entry(text).or_insert(Known { weight, node });
                if k.weight < weight {
                    *k = Known { weight, node };
                }
            }
        };
        for child in (from..to).rev() {
            stack.push(child);
            while let Some(node) = stack.pop() {
                for e in table.trie.entries(node) {
                    take(table.weight(e), table.text(e), node);
                }
                stack.extend(table.trie.children(node));
            }
        }
        (exps, known)
    }
    // The entries that hang on the root itself come first, as in one walk over the whole trie; then the subtrees of
    // its children, the last one first, beside each other but summed and joined in that order.
    let mut total = 0.0f64;
    let mut known: FxHashMap<&str, Known> = FxHashMap::default();
    let root = table.trie.children(0);
    for e in table.trie.entries(0) {
        let (weight, text) = (table.weight(e), table.text(e));
        total += (weight as f64).exp();
        if may_be(text) {
            let k = known.entry(text).or_insert(Known { weight, node: 0 });
            if k.weight < weight {
                *k = Known { weight, node: 0 };
            }
        }
    }
    let parts: Vec<Walked> = {
        let more = processors();
        let span = root.len().div_ceil(more) as u32;
        let range = |i: u32| (root.start + i * span).min(root.end)..(root.start + (i + 1) * span).min(root.end);
        let ranges: Vec<_> = (0..more as u32).map(range).filter(|r| !r.is_empty()).collect();
        match rayon::ThreadPoolBuilder::new().num_threads(more).build() {
            Ok(pool) => pool.install(|| ranges.par_iter().map(|r| walk(table, r.start, r.end, &may_be)).collect()),
            Err(_) => ranges.iter().map(|r| walk(table, r.start, r.end, &may_be)).collect(),
        }
    };
    for (exps, part) in parts {
        // one by one and in the same order as a walk over the whole trie, so that the sum is the same number
        for exp in exps {
            total += exp;
        }
        for (text, k) in part {
            let k0 = known.entry(text).or_insert(k);
            if k0.weight < k.weight {
                *k0 = k;
            }
        }
    }
    let all = total.max(1.0).ln() as f32;

    // The words of each run; what the dictionary does not have divides it. A word is looked for where it begins, not
    // at every place where one could end. Words of one or two characters are known by their characters; of longer ones
    // the first three decide which few come into question, so that a common beginning does not bring a hundred words.
    let key = |chars: &[char]| chars.iter().enumerate().fold(0u64, |k, (i, &c)| k | (c as u64) << (21 * i));
    let mut ones: FxHashMap<char, Known> = FxHashMap::default();
    let mut twos: FxHashMap<u64, Known> = FxHashMap::default();
    let mut threes: FxHashMap<u64, Vec<(&str, Known)>> = FxHashMap::default();
    let mut head = ['\0'; 3];
    for (&text, &k) in &known {
        let mut len = 0;
        for c in text.chars() {
            head[len] = c;
            len += 1;
            if len == 3 {
                break;
            }
        }
        match len {
            0 => {}
            1 => {
                ones.insert(head[0], k);
            }
            2 => {
                twos.insert(key(&head[..2]), k);
            }
            _ => threes.entry(key(&head)).or_default().push((text, k)),
        }
    }
    /// Rooms that each thread keeps for the runs that it cuts, so that none of them has to be made anew.
    #[derive(Default)]
    struct Room {
        at: Vec<usize>,
        chars: Vec<char>,
        best: Vec<Cut>,
    }
    /// The words of many runs in a row, and where those of each run are.
    #[derive(Default)]
    struct Words {
        list: Vec<u64>,
        runs: Vec<(u32, u32)>,
    }
    /// The words of a run: where each begins and how many bytes it is, or 0 where the dictionary has none.
    struct Beginnings<'a> {
        ones: &'a FxHashMap<char, Known>,
        twos: &'a FxHashMap<u64, Known>,
        threes: &'a FxHashMap<u64, Vec<(&'a str, Known)>>,
    }
    let beginnings = Beginnings { ones: &ones, twos: &twos, threes: &threes };
    fn cut(run: &str, beginnings: &Beginnings, all: f32, room: &mut Room, into: &mut Words) {
        let Beginnings { ones, twos, threes } = beginnings;
        let Room { at, chars, best } = room;
        at.clear();
        at.extend(run.char_indices().map(|c| c.0));
        at.push(run.len());
        chars.clear();
        chars.extend(run.chars());
        let n = chars.len();
        best.clear();
        best.resize(n + 1, Cut { cost: f32::MAX, len: 1, known: false });
        best[0] = Cut { cost: 0.0, len: 0, known: true };
        let offer = |place: &mut Cut, cost: f32, len: usize, known: bool| {
            // the same order as before: of equally cheap ways the one with the shortest last word counts
            if cost < place.cost || (cost == place.cost && (len as u8) < place.len) {
                *place = Cut { cost, len: len as u8, known };
            }
        };
        let bytes = run.as_bytes();
        for s in 0..n {
            let before = best[s].cost;
            let first = chars[s];
            let second = chars.get(s + 1).copied();
            let third = chars.get(s + 2).copied();
            let mut single = false;
            if let Some(k) = ones.get(&first) {
                single = true;
                offer(&mut best[s + 1], before + all - k.weight, 1, true);
            }
            if let Some(second) = second
                && let Some(k) = twos.get(&((first as u64) | (second as u64) << 21))
            {
                offer(&mut best[s + 2], before + all - k.weight, 2, true);
            }
            if let (Some(second), Some(third)) = (second, third)
                && let Some(list) = threes.get(&((first as u64) | (second as u64) << 21 | (third as u64) << 42))
            {
                for &(text, k) in list {
                    let end = at[s] + text.len();
                    if end <= bytes.len() && &bytes[at[s]..end] == text.as_bytes() {
                        let length = text.chars().count();
                        // no word of the dictionary is longer, but the texts say so and this is not to change
                        if length > LONGEST {
                            continue;
                        }
                        offer(&mut best[s + length], before + all - k.weight, length, true);
                    }
                }
            }
            if !single {
                offer(&mut best[s + 1], before + all + 10.0, 1, false);
            }
        }
        let first = into.list.len() as u32;
        let mut end = n;
        while end > 0 {
            let start = end - best[end].len as usize;
            if best[end].known {
                let (from, to) = (at[start], at[end]);
                into.list.push((from as u64) << 8 | (to - from) as u64);
            } else {
                into.list.push(0);
            }
            end = start;
        }
        into.list[first as usize..].reverse();
        into.runs.push((first, into.list.len() as u32 - first));
    }
    // Runs are cut beside each other, in a few stretches of about the same length; the words are then numbered in
    // the order of the texts, as before.
    let chunks = {
        let total: usize = runs.iter().map(|r| r.len()).sum();
        let mut chunks = Vec::new();
        let mut start = 0;
        let mut sum = 0;
        let more = processors();
        for (i, run) in runs.iter().enumerate() {
            sum += run.len();
            if sum >= total / more * (chunks.len() + 1) && i + 1 < runs.len() && chunks.len() + 1 < more {
                chunks.push(start..i + 1);
                start = i + 1;
            }
        }
        chunks.push(start..runs.len());
        chunks
    };
    let cut_runs: Vec<Words> = match rayon::ThreadPoolBuilder::new().num_threads(processors()).build() {
        Ok(pool) => pool.install(|| {
            chunks.par_iter().map_init(Room::default, |room, range| {
                let mut into = Words::default();
                for run in &runs[range.clone()] {
                    cut(run, &beginnings, all, room, &mut into);
                }
                into
            }).collect()
        }),
        Err(_) => {
            let mut room = Room::default();
            let mut into = Words::default();
            for run in &runs {
                cut(run, &beginnings, all, &mut room, &mut into);
            }
            vec![into]
        }
    };
    let mut words: Vec<&str> = Vec::new();
    let mut numbers: FxHashMap<&str, u32> = FxHashMap::default();
    let mut chains: Vec<Vec<u32>> = Vec::new();
    let mut chains_in: Vec<u16> = Vec::new();
    let mut word_in: Vec<u64> = Vec::new();
    let mut chain: Vec<u32> = Vec::new();
    let mut at_run = 0;
    for part in &cut_runs {
        for &(from, len) in &part.runs {
            let run = runs[at_run];
            let text = runs_in[at_run] as usize;
            at_run += 1;
            for &w in &part.list[from as usize..][..len as usize] {
                if w == 0 {
                    if !chain.is_empty() {
                        chains.push(std::mem::take(&mut chain));
                        chains_in.push(text as u16);
                    }
                    continue;
                }
                let (start, bytes) = ((w >> 8) as usize, (w & 0xFF) as usize);
                let word = &run[start..start + bytes];
                let id = *numbers.entry(word).or_insert_with(|| {
                    words.push(word);
                    word_in.push(0);
                    words.len() as u32 - 1
                });
                if text < 64 {
                    word_in[id as usize] |= 1 << text;
                }
                chain.push(id);
            }
            if !chain.is_empty() {
                chains.push(std::mem::take(&mut chain));
                chains_in.push(text as u16);
            }
        }
    }

    let n: usize = chains.iter().map(Vec::len).sum();
    let mut counts = vec![0u32; words.len()];
    chains.iter().flatten().for_each(|&w| counts[w as usize] += 1);
    let part = |count: u32| count as f64 / n.max(1) as f64;
    let weight = |w: u32| known.get(words[w as usize]).map_or(0.0, |k| (k.weight as f64).exp());
    let little: Vec<bool> = (0..words.len() as u32)
        .map(|w| {
            let mut chars = words[w as usize].chars();
            let single = chars.next().filter(|_| chars.next().is_none());
            let usual = weight(w) / total.max(1.0);
            single.is_some_and(|c| LITTLE.contains(c)) || (single.is_none() && usual > COMMON && part(counts[w as usize]) < TYPICAL * usual)
        })
        .collect();
    let code = |w: u32| {
        let mut node = known.get(words[w as usize]).map_or(0, |k| k.node);
        let mut code = Vec::new();
        while node != 0 {
            code.push(table.trie.label(node));
            node = table.trie.parent(node);
        }
        code.reverse();
        code
    };

    let mut found: Vec<Term> = Vec::new();
    for w in 0..words.len() as u32 {
        let (count, usual) = (counts[w as usize], weight(w));
        let here = SHARE * part(count) * total;
        if words[w as usize].chars().count() > 1 && here > usual && (count > 1 || n < SHORT) {
            found.push(Term {
                text: words[w as usize].into(),
                code: code(w),
                count,
                weight: here + usual,
                new: false,
                best: 0,
                best_text: usize::MAX,
                mask: word_in[w as usize],
            });
        }
    }

    // Chains of 2, 3 ... words. One can be frequent only if both parts of it are that are shorter by a word.
    let least = if n < SHORT { 2 } else { 3 };
    let mut levels: Vec<FxHashMap<&[u32], Stat>> = Vec::new();
    for size in 2..=WORDS + 1 {
        let mut now: FxHashMap<&[u32], Stat> = FxHashMap::default();
        for (c, &text) in chains.iter().zip(&chains_in) {
            for w in c.windows(size) {
                let frequent = |part: &[u32]| match levels.last() {
                    Some(shorter) => shorter.contains_key(part),
                    None => counts[part[0] as usize] >= least,
                };
                if !frequent(&w[1..]) || !frequent(&w[..size - 1]) {
                    continue;
                }
                let e = now.entry(w).or_default();
                e.count += 1;
                // the texts are read one after the other, so what stands in this one stands in it without a gap
                if e.count == 1 {
                    (e.best, e.best_text, e.run, e.last) = (1, text, 1, text);
                } else if e.last == text {
                    e.run += 1;
                    if e.run > e.best {
                        (e.best, e.best_text) = (e.run, text);
                    }
                } else {
                    (e.run, e.last) = (1, text);
                }
                if (text as usize) < 64 {
                    e.mask |= 1 << text;
                }
            }
        }
        now.retain(|_, s| s.count >= least);
        let last = now.is_empty();
        levels.push(now);
        if last {
            break;
        }
    }
    let good = |c: &[u32]| !little[c[0] as usize] && !little[c[c.len() - 1] as usize];
    for (i, level) in levels.iter().enumerate() {
        // how often each of them is in something longer that is a term as well
        let mut inside: FxHashMap<&[u32], u32> = FxHashMap::default();
        for (c, stat) in levels.get(i + 1).into_iter().flatten().filter(|(c, _)| good(c)) {
            for part in [&c[1..], &c[..c.len() - 1]] {
                let most = inside.entry(part).or_default();
                *most = stat.count.max(*most);
            }
        }
        for (&c, stat) in level {
            let count = stat.count;
            let always = inside.get(c).is_some_and(|&i| i as f64 >= ALWAYS * count as f64);
            if c.len() > WORDS || always || !good(c) {
                continue;
            }
            let text: String = c.iter().map(|&w| words[w as usize]).collect();
            // the words may stand for one that the dictionary has
            if text.chars().count() <= CHARACTERS && !known.contains_key(text.as_str()) {
                found.push(Term {
                    text,
                    code: c.iter().flat_map(|&w| code(w)).collect(),
                    count,
                    weight: SHARE * part(count) * total,
                    new: true,
                    best: stat.best,
                    best_text: stat.best_text as usize,
                    mask: stat.mask,
                });
            }
        }
    }
    // The code breaks ties, so that the order does not depend on the order in which the words were looked at.
    found.sort_by(|a, b| b.count.cmp(&a.count).then(a.text.cmp(&b.text)).then(a.code.cmp(&b.code)));
    // different chains can make the same text
    let mut seen: FxHashSet<String> = FxHashSet::default();
    found.retain(|t| seen.insert(t.text.clone()));
    found.truncate(MOST);

    let chars: Vec<usize> = texts.iter().map(|t| t.chars().filter(|c| is_han(*c)).count()).collect();
    let (in_text, typical) = at_home(&found, &chars);
    Terms { found, in_text, typical }
}

/// How many of the words and terms stand in each text, and which new terms belong to one text much more than to all
/// the others together, so that what is merely frequent everywhere is not among them.
fn at_home(found: &[Term], chars: &[usize]) -> (Vec<usize>, Vec<(String, u32)>) {
    let in_text: Vec<usize> = (0..chars.len().min(64)).map(|i| found.iter().filter(|t| t.mask >> i & 1 == 1).count()).collect();
    let all: usize = chars.iter().sum();
    let mut typical: Vec<(String, u32, f64)> = found
        .iter()
        .filter(|t| t.new && t.best > 1 && t.best_text < chars.len())
        .filter_map(|t| {
            let here = t.best as f64 / chars[t.best_text].max(1) as f64;
            let elsewhere = (t.count - t.best) as f64 / all.saturating_sub(chars[t.best_text]).max(1) as f64;
            let share = here / elsewhere.max(1e-9);
            (share > TYPICAL).then_some((t.text.clone(), t.best, share))
        })
        .collect();
    typical.sort_by(|a, b| b.2.total_cmp(&a.2).then(b.1.cmp(&a.1)).then(a.0.cmp(&b.0)));
    typical.truncate(TYPICALS);
    (in_text, typical.into_iter().map(|(text, count, _)| (text, count)).collect())
}

/// The contents of a text file, whatever program has written it. `None` if it is none.
pub fn read_text(bytes: &[u8]) -> Option<String> {
    let wide = |of: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes[2..].chunks_exact(2).map(|c| of([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units)
    };
    let text = match bytes {
        [0xff, 0xfe, ..] => wide(u16::from_le_bytes),
        [0xfe, 0xff, ..] => wide(u16::from_be_bytes),
        _ => match std::str::from_utf8(bytes) {
            Ok(text) => text.trim_start_matches('\u{feff}').to_string(),
            Err(_) => crate::system::from_gb18030(bytes)?,
        },
    };
    // documents of other programs are full of such characters
    (!text.contains('\0')).then_some(text)
}
/// Leaves out what is an order to TeX.
fn without_orders(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek().is_some_and(char::is_ascii_alphabetic) {
            while chars.next_if(char::is_ascii_alphabetic).is_some() {}
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out
}

/// What has been learned from texts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Learned {
    pub texts: usize,
    /// Chinese characters that have been read, and those that were too many.
    pub characters: usize,
    pub left_out: usize,
    /// Words that the dictionary has and that are more likely now, and terms that it does not have.
    pub words: usize,
    pub terms: usize,
    /// The most frequent terms.
    pub examples: Vec<String>,
    /// Each text that was read.
    pub each: Vec<LearnedText>,
    /// New terms that belong to one text much more than to the others, with how often they stand in it.
    pub typical: Vec<(String, u32)>,
}

/// One of the texts that were read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LearnedText {
    pub name: String,
    /// Chinese characters of it that were read.
    pub characters: usize,
    /// How many of the words and terms stand in it.
    pub terms: usize,
}

/// A text that has been read, and the name of its file.
struct Text {
    name: String,
    text: String,
    characters: usize,
}

/// For the calls that have nobody to tell how far it has come, and nobody to stop it.
static NEVER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The first line of a file that is made here.
const MARK: &str = "# 从文章里学来的词，部署的时候自动生成，改了也会重写。想要它忘掉哪篇，就把那篇从文件夹里拿走。";
const EXAMPLES: usize = 6;

/// What a schema says about texts.
struct Place {
    schema: String,
    folder: PathBuf,
    pack: String,
    dict: String,
    /// The language model that the engine will mix the texts with, if the schema names one.
    model: Option<String>,
    /// How much the texts would have in common with any others; part of what is counted, see `word_choice::Measured`.
    smooth: f32,
}

impl Deployer {
    fn places(&self) -> Vec<Place> {
        let default = rime_config::load_deployed(&self.dirs, "default").unwrap_or_default();
        let of = |id: String| {
            let c: Config = rime_config::load_deployed(&self.dirs, &format!("{id}.schema")).unwrap_or_default();
            Some(Place {
                folder: self.dirs.user.join(c.get_string("texts/folder").filter(|f| !f.is_empty())?),
                pack: c.get_string("texts/pack").filter(|p| !p.is_empty())?,
                dict: c.get_string("translator/dictionary")?,
                model: c.get_string("translator/choice/model").filter(|m| !m.is_empty()),
                smooth: c.get_double("translator/choice/texts/same/smooth").unwrap_or(2000.0) as f32,
                schema: id,
            })
        };
        selected_schemas(&default).into_iter().filter_map(of).collect()
    }
    /// The folder for texts to learn from, if one of the selected schemas has any.
    pub fn texts_folder(&self) -> Option<PathBuf> {
        self.places().into_iter().next().map(|p| p.folder)
    }
    /// Brings everything up to date that is made of texts. False if something went wrong.
    pub fn learn_texts(&self) -> bool {
        let never = &|_| {};
        self.places().iter().all(|p| {
            let done = self.learn(p, never, &NEVER);
            if let Err(e) = &done {
                self.log(format!("schema '{}' learns nothing from texts: {e}", p.schema));
            }
            done.is_ok()
        })
    }
    /// The same for the first schema that learns from texts, and what it has learned.
    pub fn learn_texts_now(&self) -> Option<Learned> {
        let done = self.places().first().map(|p| self.learn(p, &|_| {}, &NEVER))?;
        done.map_err(|e| self.log(format!("nothing is learned from texts: {e}"))).ok()
    }
    /// Learns from the texts of the first schema that has any, and says how far it has come: `progress` is called with
    /// 0 at the start and 1 at the end, and `stop` is looked at between the parts, so that a window can give up.
    pub fn learn_texts_with(&self, progress: &dyn Fn(f32), stop: &std::sync::atomic::AtomicBool) -> Result<Learned, String> {
        progress(0.0);
        let places = self.places();
        let p = places.first().ok_or("no selected schema learns from texts")?;
        let done = self.learn(p, progress, stop)?;
        progress(1.0);
        Ok(done)
    }
    fn learn(&self, p: &Place, progress: &dyn Fn(f32), stop: &std::sync::atomic::AtomicBool) -> Result<Learned, String> {
        let source = self.dirs.user.join(format!("{}.dict.yaml", p.pack));
        let (compiled, plain) = (self.dirs.staging.join(format!("{}.table.bin", p.pack)), self.dirs.staging.join(format!("{}.txt", p.pack)));
        let old = std::fs::read_to_string(&source).unwrap_or_default();
        if !old.is_empty() && !old.starts_with(MARK) {
            return Err(format!("{} belongs to somebody else", source.display()));
        }
        let mut done = Learned::default();
        let texts = self.texts_in(&p.folder, &mut done);
        done.each = texts.iter().map(|t| LearnedText { name: t.name.clone(), characters: t.characters, terms: 0 }).collect();
        progress(0.05);
        if texts.is_empty() {
            let counts = self.dirs.staging.join(format!("{}.counts", p.pack));
            let mark = self.mark_file(p);
            for f in [&source, &compiled, &plain, &counts, &mark] {
                remove(f)?;
            }
            if !old.is_empty() {
                self.log(format!("schema '{}': no more texts to learn from", p.schema));
            }
            return Ok(done);
        }
        let file = format!("{}.table.bin", p.dict);
        let table = self.deployed_file(&file).and_then(|f| Table::open(&f)).ok_or_else(|| format!("{file} is missing"))?;
        if stopped(stop) {
            return Err("stopped".into());
        }
        let borrowed: Vec<&str> = texts.iter().map(|t| t.text.as_str()).collect();
        let print = texts_print(&borrowed);
        let dict_print = table.fingerprint();
        // The same texts with the same dictionary were learned the last time: nothing to look for again.
        let mark = self.mark(p);
        let all = borrowed.join("\n");
        let all_print = fingerprint(0, all.as_bytes());
        if !old.is_empty()
            && compiled.exists()
            && mark.is_some_and(|m| m[0] == print && m[1] == dict_print)
            && std::fs::read(&plain).map(|b| fingerprint(0, &b)).ok() == Some(all_print)
        {
            if let Some(c) = self.counting(p, all_print) {
                self.keep_counts(p, &c, c.count(&all));
            }
            progress(1.0);
            return Ok(mark.map_or_else(|| Learned::default(), |m| self.again(p, m, &mut done)));
        }
        // finding the words and counting what follows what have nothing to do with each other
        let counting = self.counting(p, all_print);
        let (terms, counted) = std::thread::scope(|s| {
            let counted = counting.as_ref().map(|c| s.spawn(|| c.count(&all)));
            (terms_of(&table, &borrowed), counted.and_then(|c| c.join().ok().flatten()))
        });
        let words = terms.found;
        progress(0.75);
        done.terms = words.iter().filter(|w| w.new).count();
        done.words = words.len() - done.terms;
        done.examples = words.iter().filter(|w| w.new && w.code.len() > 2).map(|w| w.text.clone()).take(EXAMPLES).collect();
        for (each, count) in done.each.iter_mut().zip(&terms.in_text) {
            each.terms = *count;
        }
        done.typical = terms.typical;
        let mut out = format!("{MARK}\n---\nname: {}\nversion: \"1\"\nsort: by_weight\n...\n\n", p.pack);
        for w in &words {
            let code: Vec<&str> = w.code.iter().map(|&s| table.syllable(s)).collect();
            let _ = writeln!(out, "{}\t{}\t{:.0}", w.text, code.join(" "), w.weight.max(1.0));
        }
        drop(table);
        if out != old {
            write(&source, &out)?;
        }
        if std::fs::read(&plain).map(|b| fingerprint(0, &b)).ok() != Some(all_print) {
            write(&plain, &all)?;
        }
        progress(0.8);
        if stopped(stop) {
            return Err("stopped".into());
        }
        if let Some(c) = &counting {
            self.keep_counts(p, c, counted);
        }
        progress(0.85);
        self.log(format!("schema '{}': {} words and {} terms from {} texts with {} characters", p.schema, done.words, done.terms, done.texts, done.characters));
        if stopped(stop) {
            return Err("stopped".into());
        }
        if let Some(s) = self.source_file(&format!("{}.schema.yaml", p.schema))
            && !self.schema_update(&s)
        {
            return Err("cannot compile the pack".into());
        }
        // Only now is it true that these texts need not be looked at again.
        self.set_mark(p, [print, dict_print, done.words as u64, done.terms as u64]);
        Ok(done)
    }
    /// Where it is written what the words and terms were made from.
    fn mark_file(&self, p: &Place) -> PathBuf {
        self.dirs.staging.join(format!("{}.learned", p.pack))
    }
    /// What the words and terms were made from, and how many there are.
    fn mark(&self, p: &Place) -> Option<[u64; 4]> {
        let text = std::fs::read_to_string(self.mark_file(p)).ok()?;
        let mut parts = text.split_whitespace().map(|x| x.parse::<u64>().ok());
        Some([parts.next()??, parts.next()??, parts.next()??, parts.next()??])
    }
    fn set_mark(&self, p: &Place, mark: [u64; 4]) {
        let text = format!("{} {} {} {}\n", mark[0], mark[1], mark[2], mark[3]);
        if let Err(e) = write(&self.mark_file(p), &text) {
            self.log(format!("schema '{}': {e}", p.schema));
        }
    }
    /// What was learned the last time; the terms are not looked at again.
    fn again(&self, p: &Place, mark: [u64; 4], done: &mut Learned) -> Learned {
        done.words = mark[2] as usize;
        done.terms = mark[3] as usize;
        self.log(format!("schema '{}': nothing new to learn from texts", p.schema));
        std::mem::take(done)
    }
    /// What is needed to count what follows what in the texts, as the engine wants it when it starts; None if these texts
    /// have been counted already, or if there is no model. Nothing here is worth failing the deployment for: without the
    /// file the engine counts the texts itself.
    fn counting(&self, p: &Place, print: u64) -> Option<Counting> {
        let target = self.dirs.staging.join(format!("{}.counts", p.pack));
        let name = p.model.as_ref()?;
        let found = [&self.dirs.user, &self.dirs.shared].into_iter().map(|d| d.join(name)).find(|f| f.exists());
        if found.is_none() {
            self.log(format!("schema '{}': the model '{name}' is not there, so the texts are counted at every start", p.schema));
        }
        let model = found?;
        // the same texts, counted after the model was last written: nothing to count again
        let mut head = [0u8; 40];
        let known = std::fs::File::open(&target).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head));
        let time = |f: &Path| std::fs::metadata(f).and_then(|m| m.modified()).ok();
        if known.is_ok() && head[32..] == print.to_le_bytes() && time(&target) >= time(&model) {
            return None;
        }
        Some(Counting { target, print, model, smooth: p.smooth })
    }
    fn keep_counts(&self, p: &Place, c: &Counting, bytes: Option<Vec<u8>>) {
        let done = bytes.ok_or("the model cannot be opened".to_string()).and_then(|b| write_bytes(&c.target, &b));
        if let Err(e) = done {
            self.log(format!("schema '{}': the texts are counted at every start, {e}", p.schema));
        }
    }
    /// The texts in a folder, the latest first, as far as they are not too much. Always in the same order.
    fn texts_in(&self, folder: &Path, done: &mut Learned) -> Vec<Text> {
        let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
        let mut files: Vec<(SystemTime, PathBuf)> = files
            .filter(|f| is_plain_text(&f.path()))
            .map(|f| (f.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH), f.path()))
            .collect();
        files.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        let mut out = Vec::new();
        for (_, file) in files {
            let text = std::fs::read(&file).ok().and_then(|b| read_text(&b));
            let Some(text) = text else {
                self.log(format!("{} is not a plain text", file.display()));
                continue;
            };
            let mut text = if has_ending(&file, "tex") { without_orders(&text) } else { text };
            let room = ENOUGH - done.characters;
            let n = text.chars().filter(|c| is_han(*c)).count();
            if n > room {
                let end = text.char_indices().filter(|c| is_han(c.1)).nth(room).map_or(text.len(), |c| c.0);
                text.truncate(end);
                done.left_out += n - room;
            }
            done.characters += n.min(room);
            if n > 0 && room > 0 {
                done.texts += 1;
                let name = file.file_name().map_or_else(|| file.display().to_string(), |n| n.to_string_lossy().into_owned());
                out.push(Text { name, text, characters: n.min(room) });
            }
        }
        out
    }
}
/// Where the counts of the texts go, and what they are made with.
struct Counting {
    target: PathBuf,
    print: u64,
    model: PathBuf,
    smooth: f32,
}
impl Counting {
    /// None if the model cannot be opened.
    fn count(&self, texts: &str) -> Option<Vec<u8>> {
        let model = word_choice::open_model(&self.model).ok()?;
        Some(word_choice::Measured::of(&*model, [texts].into_iter()).store(model.fingerprint(), self.print, self.smooth))
    }
}
/// What tells one set of texts from another: their contents, one after the other, and how many they are.
fn texts_print(texts: &[&str]) -> u64 {
    texts.iter().fold(fingerprint(0, b""), |h, t| fingerprint(h ^ t.len() as u64, t.as_bytes()))
}
/// The progress has been stopped: what is learned so far is not written.
fn stopped(stop: &std::sync::atomic::AtomicBool) -> bool {
    stop.load(std::sync::atomic::Ordering::Relaxed)
}
fn has_ending(file: &Path, ending: &str) -> bool {
    file.extension().is_some_and(|e| e.eq_ignore_ascii_case(ending))
}
/// Going by its name.
pub fn is_plain_text(file: &Path) -> bool {
    PLAIN_TEXTS.iter().any(|e| has_ending(file, e))
}
fn write(file: &Path, text: &str) -> Result<(), String> {
    write_bytes(file, text.as_bytes())
}
/// Writes a file beside the one that it will replace, and puts it there at once, so that nobody reads half of it.
fn write_bytes(file: &Path, bytes: &[u8]) -> Result<(), String> {
    let part = file.with_extension("new");
    std::fs::write(&part, bytes).and_then(|_| std::fs::rename(&part, file)).map_err(|e| format!("{}: {e}", file.display()))
}
fn remove(file: &Path) -> Result<(), String> {
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(format!("{}: {e}", file.display())),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_of_all_programs_can_be_read() {
        let text = "蓝莓压路机 a\r\n";
        let units: Vec<u16> = text.encode_utf16().collect();
        let little: Vec<u8> = [0xff, 0xfe].into_iter().chain(units.iter().flat_map(|u| u.to_le_bytes())).collect();
        let big: Vec<u8> = [0xfe, 0xff].into_iter().chain(units.iter().flat_map(|u| u.to_be_bytes())).collect();
        let with_mark = ["\u{feff}", text].concat().into_bytes();
        for bytes in [text.as_bytes(), &with_mark, &little, &big] {
            assert_eq!(read_text(bytes).as_deref(), Some(text));
        }
        // neither a program nor a document of Word
        assert_eq!(read_text(b"PK\x03\x04\x00\x00"), None);
        #[cfg(windows)]
        assert_eq!(read_text(b"\xc0\xb6\xdd\xae a").as_deref(), Some("蓝莓 a"));
    }
    /// A term of two texts at most, as `terms_of` would report it.
    fn term(text: &str, count: u32, best: u32, best_text: usize, texts: u64, new: bool) -> Term {
        Term { text: text.into(), code: vec![1], count, weight: 1.0, new, best, best_text, mask: texts }
    }
    #[test]
    fn what_belongs_to_one_text_is_told_apart() {
        let found = vec![
            // at home in the first text, hardly anywhere else
            term("压路机", 20, 20, 0, 0b1, true),
            // in both texts about as often as the texts are long
            term("因此", 40, 20, 0, 0b11, true),
            // a word of the dictionary, not a new term
            term("已经", 30, 30, 0, 0b1, false),
        ];
        let (in_text, typical) = at_home(&found, &[1000, 1000]);
        assert_eq!(in_text, [3, 1]);
        assert_eq!(typical, vec![("压路机".to_string(), 20)]);
    }
    #[test]
    fn orders_to_tex_are_no_words() {
        assert_eq!(without_orders("\\section{引言}见\\cite{a}，100\\%"), " {引言}见 {a}，100\\%");
    }
    /// How long the parts of learning take, for one set of texts:
    ///   TEXTS_BENCH_TABLE=<compiled dictionary> TEXTS_BENCH_TEXTS=<file>[,<file>...] \
    ///     cargo test --release -p rime-levers --lib bench_learning -- --ignored --nocapture
    #[test]
    #[ignore = "measures; give TEXTS_BENCH_TABLE and TEXTS_BENCH_TEXTS"]
    fn bench_learning() {
        use std::time::Instant;
        use crate::Traits;
        let (Ok(table), Ok(files)) = (std::env::var("TEXTS_BENCH_TABLE"), std::env::var("TEXTS_BENCH_TEXTS")) else { return };
        let t = Instant::now();
        let texts: Vec<String> = files
            .split(',')
            .filter_map(|f| std::fs::read(f).ok())
            .filter_map(|b| read_text(&b))
            .map(|text| if text.contains('\\') { without_orders(&text) } else { text })
            .collect();
        let characters: usize = texts.iter().map(|t| t.chars().filter(|c| is_han(*c)).count()).sum();
        println!("read {} texts, {characters} characters: {:?}", texts.len(), t.elapsed());
        let t = Instant::now();
        let table = Table::open(Path::new(&table)).expect("the dictionary");
        println!("open the dictionary: {:?}", t.elapsed());
        println!("  trie nodes {}, entries {}", table.trie.len(), table.trie.entries(table.trie.len() as u32 - 1).end);
        let t = Instant::now();
        let words = words_of(&table, &texts);
        println!("words_of ({} words): {:?}", words.len(), t.elapsed());
        let t = Instant::now();
        let mut out = format!("{MARK}\n---\nname: x\nversion: \"1\"\nsort: by_weight\n...\n\n");
        for w in &words {
            let code: Vec<&str> = w.code.iter().map(|&s| table.syllable(s)).collect();
            let _ = writeln!(out, "{}\t{}\t{:.0}", w.text, code.join(" "), w.weight.max(1.0));
        }
        println!("the dictionary of terms ({} bytes): {:?}", out.len(), t.elapsed());
        let t = Instant::now();
        let all = texts.join("\n");
        let _ = fingerprint(0, all.as_bytes());
        println!("the texts as one ({} bytes): {:?}", all.len(), t.elapsed());
        let (Ok(shared), Ok(user)) = (std::env::var("TEXTS_BENCH_SHARED"), std::env::var("TEXTS_BENCH_USER")) else { return };
        let traits = Traits {
            shared_data_dir: shared.into(),
            user_data_dir: user.into(),
            prebuilt_data_dir: Some(std::env::var("TEXTS_BENCH_SHARED").unwrap_or_default().into()),
            ..Default::default()
        };
        let mut d = Deployer::new(traits).with_logger(|m| println!("  log: {m}"));
        let t = Instant::now();
        let ok = d.run_task("learn_texts");
        println!("learn_texts, all of it: {:?} success={ok}", t.elapsed());
        let t = Instant::now();
        let ok = d.run_task("learn_texts");
        println!("learn_texts, nothing to do: {:?} success={ok}", t.elapsed());
    }
}
