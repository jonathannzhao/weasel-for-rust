// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of gear/poet, gear/grammar.h and gear/contextual_translation: sentences made from the
//! words of a graph.
//!
//! What official builds do: `poet.cc` has one algorithm for engines without the `grammar`
//! component (every word costs log(1e-6), one best line per position) and another for engines
//! that have it. The released librime 1.19 contains the octagram plugin, and that registers the
//! component even when no language model is installed. So every released engine takes the second
//! way: a beam search in which every word costs -12. `create_grammar` reproduces that.
//! Sources: octagram.cc at the revision named in version-info.txt (57d18b9); and measured with the
//! released DLL: "abc" from the words a, b, c (frequency 1e7) and ab (2.5) becomes a+b+c, which only
//! happens when a word costs less than 12.9.
//!
//! librime searches the whole graph anew for each key. Here the best lines to each position are
//! kept (`Lines`), and one more letter only adds the lines to one more position.
use super::octagram::{Context, Octagram, Settings};
use crate::candidate::*;
use crate::engine::Ticket;
use crate::sym;
use crate::sym::Sym;
use crate::translation::*;
use rime_dict::DictEntry;
use rime_dict::script::ScriptLookup;
use smallvec::SmallVec;
use std::cmp::Ordering;
use std::rc::Rc;

/// Cost of a word in an engine without any `grammar` component: log(1e-6).
pub const NO_GRAMMAR: f64 = -13.815510557964274;

/// The `grammar` component: scores a word that follows some text.
pub enum Grammar {
    /// The octagram plugin when there is no language model.
    Constant(f64),
    Model(Octagram),
}

/// The grammar component of released engines, see above.
pub fn create_grammar(t: &Ticket) -> Rc<Grammar> {
    let c = &t.schema.config;
    // the plugin reads its other settings only after `grammar/language`
    let language = c.get_string("grammar/language");
    let settings = if language.is_some() { Settings::new(c) } else { Settings::default() };
    let db = language.filter(|l| !l.is_empty()).and_then(|l| t.engine.env.gram_db(&l));
    Rc::new(match db {
        Some(db) => Grammar::Model(Octagram::new(db, settings)),
        None => Grammar::Constant(settings.non_collocation_penalty),
    })
}

pub type Words = SmallVec<[DictEntry; 1]>;
pub struct Edge {
    pub start: usize,
    pub end: usize,
    pub words: Words,
}
/// Words between positions of the input. They are sorted by end, then by start: this way a longer
/// input only adds edges after the others.
#[derive(Default)]
pub struct WordGraph {
    edges: Vec<Edge>,
}
impl WordGraph {
    fn locate(&self, start: usize, end: usize) -> Result<usize, usize> {
        match self.edges.last() {
            None => Err(0),
            Some(e) if (e.end, e.start) == (end, start) => Ok(self.edges.len() - 1),
            Some(e) if (e.end, e.start) < (end, start) => Err(self.edges.len()),
            _ => self.edges.binary_search_by_key(&(end, start), |e| (e.end, e.start)),
        }
    }
    /// The words from `start` to `end`; an empty list if there were none.
    pub fn words_mut(&mut self, start: usize, end: usize) -> &mut Words {
        let at = self.locate(start, end).unwrap_or_else(|at| {
            self.edges.insert(at, Edge { start, end, words: Words::new() });
            at
        });
        &mut self.edges[at].words
    }
    pub fn count(&self, start: usize, end: usize) -> usize {
        self.locate(start, end).map_or(0, |at| self.edges[at].words.len())
    }
    pub fn add(&mut self, start: usize, end: usize, word: DictEntry) {
        self.words_mut(start, end).push(word);
    }
    pub fn edges(&self) -> &[Edge] {
        &self.edges
    }
    /// Forgets the words that end after `end`.
    pub fn truncate(&mut self, end: usize) {
        self.edges.truncate(self.edges.partition_point(|e| e.end <= end));
    }
    /// Index of the first word that ends at `end` or later.
    fn first_into(&self, end: usize) -> usize {
        self.edges.partition_point(|e| e.end < end)
    }
}

/// How lines over the same part of the input are compared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preference {
    /// Poet::CompareWeight
    Weight,
    /// Poet::LeftAssociateCompare: with equal weights fewer words, then longer words first.
    LeftAssociate,
}

const NONE: u32 = u32::MAX;
/// kMaxLineCandidates
const BEAM: usize = 7;

/// A partial sentence: its last word and the line before that.
#[derive(Clone, Copy)]
struct Line {
    before: u32,
    edge: u32,
    word: u32,
    weight: f64,
    /// Of the text, for sentences that must be different.
    hash: u64,
}
type Ranking = SmallVec<[u32; 8]>;
/// The lines to one position of a graph.
#[derive(Default)]
struct State {
    /// Where they begin in `Lines::lines`.
    first: usize,
    /// Those that go on, best first.
    ranking: Ranking,
    /// What a language model has to know about them; made when a word follows.
    contexts: Vec<Context>,
}
/// The best lines to every position of a graph. They stay valid when the graph grows at its end.
#[derive(Default)]
pub struct Lines {
    lines: Vec<Line>,
    states: Vec<State>,
    preceding_text: String,
}
impl Lines {
    /// Forgets the lines that end after `end`.
    pub fn truncate(&mut self, end: usize) {
        if let Some(s) = self.states.get(end + 1) {
            self.lines.truncate(s.first);
            self.states.truncate(end + 1);
        }
    }
    pub fn clear(&mut self) {
        self.lines.clear();
        self.states.clear();
    }
}

/// Which lines to a position go on.
#[derive(Clone, Copy)]
enum Beam {
    /// Poet::MakeSentence: the best line for each last word, and of those the best seven.
    LastWords,
    /// Poet::MakeSentences: so many lines with different texts.
    Texts(usize),
}

struct Search<'g> {
    graph: &'g WordGraph,
    lines: Vec<Line>,
}
impl<'g> Search<'g> {
    fn text(&self, line: u32) -> &'g str {
        match self.lines.get(line as usize) {
            Some(l) => &self.graph.edges[l.edge as usize].words[l.word as usize].text,
            None => "",
        }
    }
    fn weight(&self, line: u32) -> f64 {
        self.lines.get(line as usize).map_or(0.0, |l| l.weight)
    }
    /// The line's words, last one first.
    fn chain(&self, line: u32) -> impl Iterator<Item = &Line> + '_ {
        std::iter::successors(self.lines.get(line as usize), |l| self.lines.get(l.before as usize))
    }
    fn word_lengths(&self, line: u32) -> SmallVec<[usize; 16]> {
        let mut v: SmallVec<[usize; 16]> =
            self.chain(line).map(|l| self.graph.edges[l.edge as usize].end - self.graph.edges[l.edge as usize].start).collect();
        v.reverse();
        v
    }
    /// `Less` when `a` is the worse line.
    fn compare(&self, preference: Preference, a: u32, b: u32) -> Ordering {
        let (x, y) = (self.lines[a as usize].weight, self.lines[b as usize].weight);
        if x < y {
            return Ordering::Less;
        }
        if x != y || preference == Preference::Weight {
            return if y < x { Ordering::Greater } else { Ordering::Equal };
        }
        let (p, q) = (self.word_lengths(a), self.word_lengths(b));
        q.len().cmp(&p.len()).then_with(|| p.cmp(&q))
    }
    /// The last two words are looked back at.
    fn context(&self, model: &Octagram, line: u32, preceding_text: &str) -> Context {
        match self.lines.get(line as usize) {
            Some(l) => model.context(&[self.text(l.before), self.text(line)]),
            None => model.context(&[preceding_text]),
        }
    }
    /// Lines of one position, best first. The C++ keeps them in a boost::unordered_map keyed by
    /// the last word, and lines of the same rank stay in the order of its iteration.
    fn ranked(&self, preference: Preference, state: Ranking) -> Ranking {
        if state.len() < 2 {
            return state;
        }
        let mut v = state.clone();
        v.sort_by(|&a, &b| self.compare(preference, b, a));
        // what comes after the first one that drops out does not matter
        if v[..v.len().min(BEAM + 1)].windows(2).any(|w| self.compare(preference, w[0], w[1]) == Ordering::Equal) {
            v = boost_order::iteration(state.iter().map(|&l| self.text(l))).into_iter().map(|i| state[i]).collect();
            v.sort_by(|&a, &b| self.compare(preference, b, a));
        }
        v
    }
    fn sentence(&self, line: u32) -> Phrase {
        let mut words: SmallVec<[&Line; 16]> = self.chain(line).collect();
        words.reverse();
        let mut entry = DictEntry { weight: self.lines[line as usize].weight, ..Default::default() };
        let mut s = Sentence::default();
        for l in words {
            let e = &self.graph.edges[l.edge as usize];
            let w = &e.words[l.word as usize];
            entry.text.push_str(&w.text);
            entry.code.extend(w.code.iter().copied());
            s.components.push(w.clone());
            s.word_lengths.push(e.end - e.start);
        }
        Phrase { sentence: Some(Box::new(s)), ..Phrase::new(None, entry) }
    }

    /// Adds the lines that consist of a line of `source` and a word of edge `i` to `target`.
    /// `slots`: where in `target` the lines with these last words are.
    fn extend(&mut self, by: &Judge, i: usize, source: &State, is_rear: bool, target: &mut Ranking) {
        let words = &self.graph.edges[i].words;
        let mut slots: SmallVec<[usize; 8]> = SmallVec::new();
        // the model looks at the beginning of each word again for each line
        let prepared: SmallVec<[_; 8]> = match by.grammar {
            Some(Grammar::Model(m)) => words
                .iter()
                .map(|w| {
                    let word = m.word(&w.text);
                    let rear = if is_rear { m.at_the_end(&word) } else { f64::NEG_INFINITY };
                    (word, rear)
                })
                .collect(),
            _ => SmallVec::new(),
        };
        for (n, &before) in source.ranking.iter().enumerate() {
            let old = self.lines.get(before as usize);
            let (weight, hash) = old.map_or((0.0, 0), |l| (l.weight, l.hash));
            for (k, w) in words.iter().enumerate() {
                let cost = match by.grammar {
                    None => NO_GRAMMAR,
                    Some(Grammar::Constant(c)) => *c,
                    // without a context the model is not asked at all
                    Some(Grammar::Model(m)) if before == NONE && by.preceding_text.is_empty() => m.first(),
                    Some(Grammar::Model(m)) => {
                        let (word, rear) = &prepared[k];
                        m.query(&source.contexts[n], word).max(*rear)
                    }
                };
                let mut new = Line { before, edge: i as u32, word: k as u32, weight: weight + (w.weight + cost), hash };
                match by.beam {
                    Beam::LastWords => {
                        if slots.len() == k {
                            let known = match by.grammar {
                                Some(_) => target.iter().position(|&l| self.text(l) == w.text),
                                // engines without a grammar have one best line for each position
                                None => (!target.is_empty()).then_some(0),
                            };
                            slots.push(known.unwrap_or(target.len()));
                            if known.is_none() {
                                target.push(self.lines.len() as u32);
                                self.lines.push(new);
                                continue;
                            }
                        }
                        let (slot, at) = (slots[k], self.lines.len() as u32);
                        self.lines.push(new);
                        if self.compare(by.preference, target[slot], at) == Ordering::Less {
                            target[slot] = at;
                        } else {
                            self.lines.pop();
                        }
                    }
                    Beam::Texts(width) => {
                        // a full beam keeps earlier ties
                        if target.len() == width && target.last().is_some_and(|&l| new.weight <= self.weight(l)) {
                            continue;
                        }
                        // char is signed in the C++
                        new.hash = w.text.bytes().fold(hash, |h, b| h.wrapping_mul(31).wrapping_add(b as i8 as u64));
                        if let Some(d) = target.iter().position(|&l| self.lines[l as usize].hash == new.hash) {
                            if new.weight > self.weight(target[d]) {
                                target.remove(d);
                            } else {
                                continue;
                            }
                        }
                        let at = target.iter().position(|&l| self.weight(l) < new.weight).unwrap_or(target.len());
                        target.insert(at, self.lines.len() as u32);
                        target.truncate(width);
                        self.lines.push(new);
                    }
                }
            }
        }
    }
}
struct Judge<'a> {
    grammar: Option<&'a Grammar>,
    preference: Preference,
    beam: Beam,
    preceding_text: &'a str,
}

pub struct Poet {
    language: Option<Sym>,
    grammar: Option<Rc<Grammar>>,
    preference: Preference,
}
impl Poet {
    pub fn new(language: Option<Sym>, grammar: Option<Rc<Grammar>>, preference: Preference) -> Poet {
        Poet { language, grammar, preference }
    }
    /// The cost of a word, if it is the same for all.
    pub fn constant(&self) -> Option<f64> {
        match self.grammar.as_deref() {
            None => Some(NO_GRAMMAR),
            Some(Grammar::Constant(c)) => Some(*c),
            Some(Grammar::Model(_)) => None,
        }
    }
    /// The best sentence for [0, total_length) that has more than one word. The result has the
    /// language of this poet, no preedit, comment or syllabifier yet.
    pub fn make_sentence(&self, graph: &WordGraph, total_length: usize, preceding_text: &str) -> Option<Phrase> {
        self.continue_sentence(graph, &mut Lines::default(), total_length, preceding_text)
    }
    /// The same when `lines` come from an earlier call with the beginning of this graph.
    pub fn continue_sentence(
        &self,
        graph: &WordGraph,
        lines: &mut Lines,
        total_length: usize,
        preceding_text: &str,
    ) -> Option<Phrase> {
        let s = self.search(graph, lines, total_length, preceding_text, Beam::LastWords);
        let best = lines.states.last().and_then(|s| s.ranking.first()).copied().filter(|&l| l != NONE);
        let sentence = best.map(|l| Phrase { language: self.language, ..s.sentence(l) });
        lines.lines = s.lines;
        sentence
    }
    /// Several sentences, best first; the last ones are cut off when they are much worse than
    /// those before.
    pub fn make_sentences(
        &self,
        graph: &WordGraph,
        total_length: usize,
        preceding_text: &str,
        max_sentences: usize,
        cutoff_threshold: f64,
    ) -> Vec<Phrase> {
        self.continue_sentences(graph, &mut Lines::default(), total_length, preceding_text, max_sentences, cutoff_threshold)
    }
    /// The same when `lines` come from an earlier call with the beginning of this graph.
    pub fn continue_sentences(
        &self,
        graph: &WordGraph,
        lines: &mut Lines,
        total_length: usize,
        preceding_text: &str,
        max_sentences: usize,
        mut cutoff_threshold: f64,
    ) -> Vec<Phrase> {
        let s = self.search(graph, lines, total_length, preceding_text, Beam::Texts(max_sentences * 3));
        let mut out = Vec::new();
        let mut last = 0.0;
        let acceleration = 1.0 - 1.0 / max_sentences as f64;
        let ranking = lines.states.last().map_or(&[][..], |s| &s.ranking);
        for &line in ranking.iter().filter(|&&l| l != NONE).take(max_sentences) {
            let current = s.weight(line);
            if !out.is_empty() {
                if (current - last).abs() / last.abs() > cutoff_threshold {
                    break;
                }
                cutoff_threshold *= acceleration;
            }
            last = current;
            out.push(Phrase { language: self.language, ..s.sentence(line) });
        }
        lines.lines = s.lines;
        out
    }
    /// Brings `lines` up to date, but leaves them in the result for the moment.
    fn search<'g>(&self, graph: &'g WordGraph, lines: &mut Lines, total_length: usize, preceding_text: &str, beam: Beam) -> Search<'g> {
        let model = match self.grammar.as_deref() {
            Some(Grammar::Model(m)) => Some(m),
            _ => None,
        };
        if model.is_some() && lines.preceding_text != preceding_text {
            lines.clear();
            lines.preceding_text = preceding_text.into();
        }
        // Words that end at the end of the input are judged in another way, so what used to be the
        // last position has to be done again.
        let from = total_length.min(lines.states.len().saturating_sub(1));
        if let Some(s) = lines.states.get(from) {
            lines.lines.truncate(s.first);
            lines.states.truncate(from);
        }
        let judge = Judge { grammar: self.grammar.as_deref(), preference: self.preference, beam, preceding_text };
        let mut s = Search { graph, lines: std::mem::take(&mut lines.lines) };
        let states = &mut lines.states;
        let mut i = graph.first_into(from);
        for end in from..=total_length {
            let first = s.lines.len();
            let mut state = Ranking::new();
            if end == 0 {
                state.push(NONE);
            }
            while let Some(e) = graph.edges.get(i).filter(|e| e.end <= end) {
                let is_word_alone = e.start == 0 && end == total_length; // is not a sentence
                if let Some(source) = states.get_mut(e.start).filter(|s| !is_word_alone && e.start < end && !s.ranking.is_empty()) {
                    if let Some(m) = model.filter(|_| source.contexts.is_empty()) {
                        source.contexts = source.ranking.iter().map(|&l| s.context(m, l, preceding_text)).collect();
                    }
                    s.extend(&judge, i, source, end == total_length, &mut state);
                }
                i += 1;
            }
            if matches!(beam, Beam::LastWords) && end > 0 {
                state = s.ranked(self.preference, state);
                state.truncate(BEAM);
            }
            states.push(State { first, ranking: state, contexts: Vec::new() });
        }
        s
    }

    /// Reorders words of the same kind and length by how well they follow `preceding_text`.
    /// `input_length` is that of the segment.
    pub fn contextual_weighted(&self, t: BoxTranslation, input_length: usize, preceding_text: Str) -> BoxTranslation {
        let Some(grammar) = self.grammar.clone().filter(|_| !preceding_text.is_empty()) else { return t };
        let context = match &*grammar {
            Grammar::Model(m) => m.context(&[&preceding_text]),
            Grammar::Constant(_) => Context::default(),
        };
        Box::new(PrefetchTranslation::new(t, move |inner, cache| {
            const SEARCH_LIMIT: usize = 32;
            let mut queue: Vec<(f64, CandRef)> = Vec::new();
            let mut group: Option<(usize, Sym)> = None;
            let flush = |queue: &mut Vec<(f64, CandRef)>, cache: &mut std::collections::VecDeque<CandRef>| {
                // std::sort in the C++, which is stable for this few elements
                queue.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal));
                cache.extend(queue.drain(..).map(|q| q.1));
            };
            while !inner.exhausted() && cache.len() + queue.len() < SEARCH_LIMIT {
                if let Some(c) = inner.peek() {
                    let ty = c.ty.get();
                    let is_word = [sym!("phrase"), sym!("user_phrase"), sym!("table"), sym!("user_table"), sym!("completion")];
                    match c.as_phrase().filter(|_| is_word.contains(&ty)) {
                        Some(p) => {
                            if group != Some((c.end.get(), ty)) {
                                group = Some((c.end.get(), ty));
                                flush(&mut queue, cache);
                            }
                            let cost = match &*grammar {
                                Grammar::Constant(c) => *c,
                                Grammar::Model(m) => {
                                    let word = m.word(&p.entry.text);
                                    let cost = m.query(&context, &word);
                                    // sic: compares a position in the whole input with the length of a segment
                                    if c.end.get() == input_length { cost.max(m.at_the_end(&word)) } else { cost }
                                }
                            };
                            queue.push((p.entry.weight + cost, c.clone()));
                        }
                        None => {
                            flush(&mut queue, cache);
                            cache.push_back(c);
                        }
                    }
                }
                if !inner.next() {
                    break;
                }
            }
            flush(&mut queue, cache);
            !cache.is_empty()
        }))
    }
}

/// The words in the input of a script translator and the lines made of them, kept from one key to
/// the next. The input can be read in three ways, depending on whether it has to be abbreviated (see
/// `ScriptLookup::changes`); while somebody types, it changes from one to the other and back.
#[derive(Default)]
pub struct Lattice {
    readings: [(WordGraph, Lines); 3],
}
impl Lattice {
    /// Brings the words up to date. `homophones`: so many for each stretch of the input.
    pub fn update(&mut self, lookup: &mut ScriptLookup, homophones: usize) -> (&WordGraph, &mut Lines) {
        let (reading, changed) = lookup.changes();
        let (graph, lines) = &mut self.readings[reading];
        if changed == 0 {
            // everything may be different, even at the beginning
            graph.edges.clear();
            lines.clear();
        } else {
            graph.truncate(changed - 1);
            lines.truncate(changed - 1);
        }
        for end in changed.max(1)..=lookup.interpreted() {
            if lookup.is_joint(end) {
                for start in (0..end).filter(|&s| lookup.is_joint(s)).collect::<SmallVec<[usize; 32]>>() {
                    let mut words = Words::new();
                    lookup.words_between(start, end, homophones, |w| words.push(w));
                    if !words.is_empty() {
                        graph.edges.push(Edge { start, end, words });
                    }
                }
            }
        }
        (graph, lines)
    }
}

/// In which order a `boost::unordered_map<std::string, T>` (1.92, 64 bits) hands out its
/// elements. It decides between lines of equal weight, so it is part of the behaviour.
mod boost_order {
    fn mulx(x: u64, y: u64) -> u64 {
        let r = x as u128 * y as u128;
        r as u64 ^ (r >> 64) as u64
    }
    /// boost::hash<std::string>
    pub fn hash(s: &[u8]) -> u64 {
        const Q: u64 = 0x9e37_79b9_7f4a_7c15;
        const K: u64 = 0xdf44_2d22_ce48_59b9;
        let mut w = mulx(Q, K);
        let mut h = w ^ s.len() as u64;
        let mut chunks = s.chunks_exact(8);
        let read = |b: &[u8]| b.iter().rev().fold(0u64, |v, &x| v << 8 | x as u64);
        for c in &mut chunks {
            w = w.wrapping_add(Q);
            h ^= mulx(read(c).wrapping_add(w), K);
        }
        // the C++ reads the rest in overlapping pieces, which comes to the same number
        w = w.wrapping_add(Q);
        h ^= mulx(read(chunks.remainder()).wrapping_add(w), K);
        mulx(h.wrapping_add(w), K)
    }
    const SIZES: [usize; 12] = [13, 29, 53, 97, 193, 389, 769, 1543, 3079, 6151, 12289, 24593];
    fn position(hash: u64, size: usize) -> usize {
        (hash as u32).wrapping_add((hash >> 32) as u32) as usize % size
    }
    /// Buckets, and the groups of 64 buckets in the order they are visited.
    struct Table {
        buckets: Vec<Vec<usize>>,
        groups: Vec<usize>,
    }
    impl Table {
        fn new(size: usize) -> Table {
            Table { buckets: vec![Vec::new(); size], groups: Vec::new() }
        }
        fn insert(&mut self, item: usize, hash: u64) {
            let b = position(hash, self.buckets.len());
            // the last group always comes last; of the others, the one that was filled last comes first
            let g = b / 64;
            if g != self.buckets.len() / 64 && !self.groups.contains(&g) {
                self.groups.insert(0, g);
            }
            self.buckets[b].insert(0, item);
        }
        fn iterate(&self) -> impl Iterator<Item = usize> + '_ {
            let last = self.buckets.len() / 64;
            self.groups.iter().copied().chain([last]).flat_map(move |g| {
                self.buckets[g * 64..((g + 1) * 64).min(self.buckets.len())].iter().flatten().copied()
            })
        }
    }
    /// Keys are given in the order of insertion; the result refers to them by number.
    pub fn iteration<'a>(keys: impl Iterator<Item = &'a str>) -> Vec<usize> {
        let hashes: Vec<u64> = keys.map(|k| hash(k.as_bytes())).collect();
        let mut size = 0;
        let mut t = Table::new(SIZES[0]);
        for (i, &h) in hashes.iter().enumerate() {
            if i >= SIZES[size] && size + 1 < SIZES.len() {
                size += 1;
                let mut bigger = Table::new(SIZES[size]);
                for b in &t.buckets {
                    b.iter().for_each(|&k| bigger.insert(k, hashes[k]));
                }
                t = bigger;
            }
            t.insert(i, h);
        }
        t.iterate().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn graph(words: &[(usize, usize, &str, f64)]) -> WordGraph {
        let mut g = WordGraph::default();
        for &(start, end, text, weight) in words {
            g.add(start, end, DictEntry { text: text.into(), weight, ..Default::default() });
        }
        g
    }
    fn lengths(p: &Phrase) -> &[usize] {
        &p.sentence.as_ref().unwrap().word_lengths
    }
    // the cases of librime/test/poet_test.cc
    #[test]
    fn full_beam_keeps_earlier_ties_and_accepts_better_duplicates() {
        let mut w = vec![(0, 1, "A", 0.0)];
        // two sentences make a beam of six lines
        w.extend(["a", "b", "c", "d", "e", "f", "g"].map(|t| (1, 2, t, -1.0)));
        w.extend([(1, 2, "a", -2.0), (1, 2, "f", 0.0)]);
        let s = Poet::new(None, None, Preference::Weight).make_sentences(&graph(&w), 2, "", 2, 1.0);
        assert_eq!(s.iter().map(|p| p.entry.text.as_str()).collect::<Vec<_>>(), ["Af", "Aa"]);
    }
    #[test]
    fn equal_weight_duplicate_keeps_earlier_segmentation() {
        let g = graph(&[(0, 1, "a", 0.0), (0, 2, "ab", 0.0), (1, 3, "bc", 0.0), (2, 3, "c", 0.0), (2, 3, "d", -1.0)]);
        let s = Poet::new(None, None, Preference::Weight).make_sentences(&g, 3, "", 2, 1.0);
        assert_eq!(s.iter().map(|p| p.entry.text.as_str()).collect::<Vec<_>>(), ["abc", "abd"]);
        assert_eq!(lengths(&s[0]), [1, 2]);
    }

    #[test]
    fn cost_of_a_word_decides_how_many_there_are() {
        // the dictionary of the experiment described at the top of this file
        let ln = |w: f64| w.ln() - rime_dict::dictionary::WEIGHT_BASE;
        let g = graph(&[(0, 1, "a", ln(1e7)), (0, 2, "D", ln(2.5)), (1, 2, "b", ln(1e7)), (2, 3, "c", ln(1e7))]);
        let make = |grammar| Poet::new(None, grammar, Preference::LeftAssociate).make_sentence(&g, 3, "").unwrap();
        assert_eq!(make(None).entry.text, "Dc");
        let released = make(Some(Rc::new(Grammar::Constant(-12.0))));
        assert_eq!(released.entry.text, "abc");
        assert_eq!(released.sentence.unwrap().components.len(), 3);
    }
    #[test]
    fn no_sentence_of_a_single_word_or_with_gaps() {
        let p = Poet::new(None, Some(Rc::new(Grammar::Constant(-12.0))), Preference::LeftAssociate);
        assert!(p.make_sentence(&graph(&[(0, 2, "ab", 0.0)]), 2, "").is_none());
        assert!(p.make_sentence(&graph(&[(0, 1, "a", 0.0), (2, 3, "c", 0.0)]), 3, "").is_none());
        assert!(p.make_sentence(&WordGraph::default(), 3, "").is_none());
        // an edge without words does not make its end reachable
        let mut g = graph(&[(0, 1, "a", 0.0), (2, 3, "c", 0.0)]);
        g.words_mut(1, 2);
        assert!(p.make_sentence(&g, 3, "").is_none());
        assert!(p.make_sentences(&g, 3, "", 3, 1.0).is_empty());
    }
    #[test]
    fn left_associate_prefers_few_words_then_long_ones_first() {
        for grammar in [None, Some(Rc::new(Grammar::Constant(0.0)))] {
            let p = Poet::new(None, grammar.clone(), Preference::LeftAssociate);
            let c = if grammar.is_some() { 0.0 } else { -NO_GRAMMAR };
            let g = graph(&[(0, 1, "a", c), (0, 2, "ab", c), (1, 3, "bc", c), (2, 3, "c", c), (1, 2, "b", c)]);
            let s = p.make_sentence(&g, 3, "").unwrap();
            assert_eq!((s.entry.text.as_str(), lengths(&s)), ("abc", &[2usize, 1][..]));
        }
    }
    fn texts(s: &[Phrase]) -> Vec<&str> {
        s.iter().map(|p| p.entry.text.as_str()).collect()
    }
    /// Three ways to read each of five positions, and words of two.
    fn ambiguous() -> Vec<(usize, usize, &'static str, f64)> {
        let mut words = Vec::new();
        for (i, w) in ["今金斤", "天田甜", "天填田", "气汽器", "好号耗"].iter().enumerate() {
            for (k, c) in w.char_indices() {
                words.push((i, i + 1, &w[k..k + c.len_utf8()], -(k as f64)));
            }
        }
        words.extend([(0, 2, "今天", -3.0), (2, 4, "天气", -2.0), (2, 4, "天器", -2.0), (3, 5, "器号", -2.5), (1, 3, "天天", -1.0)]);
        words.sort_by_key(|w| (w.1, w.0));
        words
    }
    fn with_model() -> Poet {
        let keys = [("今天", 4.0), ("天天气", 6.0), ("气好", 5.0), ("天气好", 9.0), ("好$", 8.0), ("器号$", 11.0), ("就今天", 30.0), ("田气", 20.0)];
        let m = super::super::octagram::testing::model("poet", &keys, Settings::default());
        Poet::new(None, Some(Rc::new(Grammar::Model(m))), Preference::Weight)
    }
    #[test]
    fn a_language_model_sees_two_words_of_context() {
        let p = with_model();
        let s = p.make_sentence(&graph(&ambiguous()), 5, "").unwrap();
        // costs: 今天 12, 天气 after it 12 - 6, 好 after them 12 - 9
        assert_eq!((s.entry.text.as_str(), s.entry.weight), ("今天天气好", -3.0 - 12.0 - 2.0 - 6.0 - 3.0));
        // the text before the sentence counts only for its first word
        let s = p.make_sentence(&graph(&[(0, 1, "今", 0.0), (0, 1, "金", 9.0), (1, 2, "天", 0.0)]), 2, "就").unwrap();
        assert_eq!((s.entry.text.as_str(), s.entry.weight), ("金天", 9.0 - 12.0 - 12.0));
        let s = p.make_sentence(&graph(&[(0, 2, "今天", 0.0), (0, 2, "金田", 9.0), (2, 3, "气", 0.0)]), 3, "就").unwrap();
        assert_eq!((s.entry.text.as_str(), s.entry.weight), ("今天气", 30.0 - 12.0 - 12.0));
    }
    #[test]
    fn sentences_grow_and_shrink_as_if_made_at_once() {
        let words = ambiguous();
        let p = with_model();
        let (mut one, mut several) = (Lines::default(), Lines::default());
        let mut g = WordGraph::default();
        let mut known = 0;
        for (len, before) in [(1, ""), (2, ""), (3, ""), (2, ""), (3, ""), (4, ""), (5, ""), (4, "就"), (5, "就"), (5, ""), (1, ""), (5, "")] {
            g.truncate(len);
            one.truncate(len);
            several.truncate(len);
            known = known.min(len);
            words.iter().filter(|w| (known + 1..=len).contains(&w.1)).for_each(|w| {
                g.add(w.0, w.1, DictEntry { text: w.2.into(), weight: w.3, ..Default::default() });
            });
            known = len;
            let kept = p.continue_sentence(&g, &mut one, len, before);
            let fresh = p.make_sentence(&g, len, before);
            assert_eq!(kept.map(|s| (s.entry.text.clone(), s.entry.weight)), fresh.map(|s| (s.entry.text.clone(), s.entry.weight)), "{len}");
            let kept = p.continue_sentences(&g, &mut several, len, before, 3, 0.5);
            let fresh = p.make_sentences(&g, len, before, 3, 0.5);
            assert_eq!(texts(&kept), texts(&fresh), "{len}");
        }
    }
    #[test]
    fn boost_hash_reads_the_tail_like_the_original() {
        // n >= 4: read32le(end - 4) << (n - 4) * 8 | read32le(begin); n < 4: three overlapping bytes
        let tail = |p: &[u8]| -> u64 {
            let n = p.len();
            let r32 = |a: usize| u32::from_le_bytes(p[a..a + 4].try_into().unwrap()) as u64;
            match n {
                0 => 0,
                1..=3 => {
                    let (x1, x2) = ((n - 1) & 2, n >> 1);
                    (p[x1] as u64) << (x1 * 8) | (p[x2] as u64) << (x2 * 8) | p[0] as u64
                }
                _ => r32(n - 4) << ((n - 4) * 8) | r32(0),
            }
        };
        let b = [0x81u8, 0x92, 0xa3, 0xb4, 0xc5, 0xd6, 0xe7];
        for n in 0..=7 {
            assert_eq!(tail(&b[..n]), b[..n].iter().rev().fold(0u64, |v, &x| v << 8 | x as u64), "{n}");
        }
        assert_eq!(boost_order::iteration(["", "a", "b"].into_iter()).len(), 3);
        let many: Vec<String> = (0..500).map(|i| format!("w{i}")).collect();
        let mut order = boost_order::iteration(many.iter().map(|s| s.as_str()));
        order.sort_unstable();
        assert!(order.into_iter().eq(0..500));
    }
}
