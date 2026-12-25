// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Looking up words by phonetic input, incrementally.
//!
//! librime rebuilds everything for each key: the syllable graph, all dictionary queries from
//! all positions, and the word graph for making a sentence. Here
//! - the graph grows and shrinks letter by letter (`graph`),
//! - what a string of letters can mean is found out once and remembered (`automaton`),
//! - a sentence is extended from the best ones for shorter inputs, and only from positions that
//!   can still lead to a better one.
use crate::algebra::Projection;
use crate::boost_order;
use crate::dictionary::{Dictionary, WEIGHT_BASE};
use crate::entry::{Code, DictEntry};
use crate::hash::FxHashSet;
use crate::trie::NONE;
use crate::user::{Present, UserDictionary};
use compact_str::CompactString;
use smallvec::SmallVec;
use std::cell::RefCell;
use std::cmp::Ordering;
use std::rc::Rc;

mod automaton;
mod graph;
use automaton::*;
use graph::*;

/// Added for every word of a sentence (gear/grammar.h).
/// librime itself takes log(1e-6), but the official Windows builds contain the octagram plugin,
/// which without a language model charges this much for every word.
pub const WORD_PENALTY: f64 = -12.0;
/// Longest user phrase that takes part in a sentence.
const MAX_SENTENCE_WORD: u8 = 5;

pub struct ScriptOptions {
    pub delimiters: String,
    pub enable_completion: bool,
    pub strict_spelling: bool,
    pub canonicalizer: Option<Projection>,
    /// Words of the system dictionary that must not appear.
    pub exclude: Rc<FxHashSet<String>>,
}

/// A word on a stretch of the input.
#[derive(Clone, Copy, Debug)]
pub struct Found {
    word: Word,
    state: u32,
    typed: u32,
}
impl Found {
    fn new(h: &Head) -> Found {
        Found { word: h.word, state: h.state, typed: h.typed }
    }
    /// Does it go on after the end of the input?
    pub fn is_prediction(&self) -> bool {
        self.typed != 0
    }
    /// How many of its syllables are there if it does.
    pub fn typed(&self) -> usize {
        self.typed as usize
    }
}

#[derive(Clone, Copy, Debug)]
struct Line {
    weight: f64,
    /// Where its last word starts, and which word that is.
    from: u32,
    word: Found,
}
/// Best sentences up to a position: any, and those of at least two words.
#[derive(Clone, Copy, Debug, Default)]
struct Best {
    any: Option<Line>,
    several: Option<Line>,
    /// Has `several` been looked for?
    complete: bool,
}

/// A partial match with words that were committed since the dictionary was opened.
#[derive(Clone, Copy, Debug)]
struct Extra {
    /// Node among the recent changes.
    node: u32,
    parent: u32,
    start: u32,
    end: u32,
    syllable: u32,
    depth: u8,
    abbreviated: bool,
    full: u32,
    credibility: f64,
    factor: f64,
}
#[derive(Default)]
struct Extras {
    list: Vec<Extra>,
    /// How many of them end at each position or before.
    ends: Vec<u32>,
}
impl Extras {
    fn at(&self, end: usize) -> std::ops::Range<usize> {
        if end == 0 || end >= self.ends.len() { 0..0 } else { self.ends[end - 1] as usize..self.ends[end] as usize }
    }
}

/// What is remembered from key to key in one mode.
#[derive(Default)]
struct Store {
    lines: Vec<Best>,
    /// By start position: the node for the letters from there, as far as they were followed.
    nodes: Vec<u32>,
    extras: Extras,
    /// See `ScriptLookup::changes`.
    changed: usize,
}

/// The parts that lookups for the same dictionaries have in common.
struct Shared {
    source: Source,
    spellings: Rc<Spellings>,
    options: Rc<ScriptOptions>,
    /// See `ScriptLookup::correcting`.
    corrects: bool,
    /// Replaced by a new one when it gets too big.
    automaton: RefCell<Rc<RefCell<Automaton>>>,
    /// Greatest weight of a system word that so many letters can stand for.
    system_bound: Vec<f64>,
    /// Most commits of a user word, and greatest `dee` as of the reference time.
    commits: i32,
    dee: f64,
    reference: u64,
}

pub struct ScriptLookup {
    shared: Rc<Shared>,
    automaton: Rc<RefCell<Automaton>>,
    graph: Graph,
    stores: [Store; 3],
    use_user: bool,
    version: u64,
    now: Present,
    /// Factor from the reference time to now.
    decay: f64,
    /// Logarithm of a probability that no user word exceeds.
    user_bound: f64,
    /// Taken out while it is worked on.
    listing: Option<Box<Listing>>,
    spare: Option<Box<UserGroup>>,
}

/// User words between two positions, best first.
#[derive(Default)]
struct UserGroup {
    start: usize,
    end: usize,
    node: Option<(u32, Kind)>,
    /// Longest word, in syllables.
    longest: u8,
    /// Comes before everything else, and is left out later.
    front: Option<Head>,
    skip: Option<Head>,
    /// Those that were evaluated for this moment, best first, and how many were read.
    current: Vec<Head>,
    read: usize,
    /// The next one to be evaluated, and by which factor its key may have grown.
    warm: usize,
    growth: f64,
    /// The next one of those that no longer decay, and its place in their list.
    cold: Option<Head>,
    at: usize,
    /// The best of all, and whether it is `cold`.
    top: Option<Head>,
    top_is_cold: bool,
}
impl UserGroup {
    #[inline]
    fn top(&self) -> Option<Head> {
        self.front.or(self.top)
    }
}
#[derive(Default)]
struct SystemGroup {
    start: usize,
    end: usize,
    node: Option<(u32, Kind)>,
    /// Predictions follow after all exact matches.
    predict: bool,
    /// Are there predictions at the end of the input, in this group or another one?
    completing: bool,
    next: Option<Found>,
    at: usize,
}
/// A running enumeration of words from the beginning of the input, longest first.
#[derive(Default)]
struct Listing {
    user: UserGroup,
    system: SystemGroup,
    next_user: Option<(usize, Found)>,
    next_system: Option<(usize, Found)>,
    /// If not 0, user words that end before this position have not been looked for yet: no system
    /// word that ends there has come up.
    user_below: usize,
    predict: bool,
}
/// A sentence: words with the positions where they end.
pub struct SentenceFound {
    pub words: SmallVec<[(DictEntry, usize); 8]>,
    pub weight: f64,
}

impl Shared {
    fn new(dict: Rc<Dictionary>, user: Option<&UserDictionary>, options: ScriptOptions, corrects: bool) -> Shared {
        let source = Source { user: user.and_then(|u| Some((u.db.clone(), u.index.clone()?))), exclude: options.exclude.clone(), dict };
        let spellings = Rc::new(Spellings::new(source.dict.prism.clone(), source.dict.primary().num_syllables()));
        // a word cannot stand for more letters than its longest spelling has
        let mut bound = vec![f64::NEG_INFINITY; 64];
        for t in &source.dict.tables {
            let trie = &t.trie;
            let mut letters: Vec<u8> = Vec::with_capacity(trie.len());
            letters.push(0);
            for n in 1..trie.len() as u32 {
                let l = letters[trie.parent(n) as usize].saturating_add(spellings.longest[trie.label(n) as usize]);
                letters.push(l);
                let e = trie.entries(n);
                if !e.is_empty() {
                    let b = &mut bound[(l as usize).min(63)];
                    *b = b.max(t.weight(e.start) as f64 - WEIGHT_BASE);
                }
            }
        }
        for i in (0..63).rev() {
            bound[i] = bound[i].max(bound[i + 1]);
        }
        if options.canonicalizer.is_some() {
            bound.fill(f64::INFINITY); // lengths mean nothing then
        }
        let automaton = Automaton::new(&source);
        let reference = automaton.reference;
        let (mut commits, mut dee) = (0, 0f64);
        if let Some((db, _)) = &source.user {
            let s = db.snapshot();
            commits = s.most_commits();
            for i in s.all_warm() {
                let v = s.value(i);
                dee = dee.max(v.dee * ((v.tick as f64 - reference as f64) / 200.0).exp());
            }
        }
        Shared {
            source,
            spellings,
            options: Rc::new(options),
            corrects,
            automaton: RefCell::new(Rc::new(RefCell::new(automaton))),
            system_bound: bound,
            commits,
            dee,
            reference,
        }
    }
}

impl ScriptLookup {
    pub fn new(dict: Rc<Dictionary>, user: Option<&UserDictionary>, options: ScriptOptions) -> ScriptLookup {
        Self::with(Rc::new(Shared::new(dict, user, options, false)))
    }
    /// One that also finds what was meant if keys beside the right ones were hit: see `corrector`.
    pub fn correcting(dict: Rc<Dictionary>, user: Option<&UserDictionary>, options: ScriptOptions) -> ScriptLookup {
        Self::with(Rc::new(Shared::new(dict, user, options, true)))
    }
    fn with(shared: Rc<Shared>) -> ScriptLookup {
        let automaton = shared.automaton.borrow().clone();
        ScriptLookup {
            automaton,
            graph: Graph::new(shared.spellings.clone(), shared.options.clone(), shared.corrects),
            stores: Default::default(),
            use_user: true,
            version: u64::MAX,
            now: Present::new(1),
            decay: 1.0,
            user_bound: f64::INFINITY,
            listing: Some(Default::default()),
            spare: Some(Default::default()),
            shared,
        }
    }
    /// Another lookup that shares what has been found out about the dictionaries.
    pub fn sibling(&self) -> ScriptLookup {
        Self::with(self.shared.clone())
    }

    pub fn set_input(&mut self, input: &str, use_user: bool) {
        let user = self.shared.source.user.as_ref();
        let version = user.map_or(0, |u| u.0.version());
        let tick = user.map_or(0, |u| u.0.tick());
        if self.automaton.borrow().is_full(tick) {
            let current = self.shared.automaton.borrow().clone();
            if current.borrow().is_full(tick) {
                *self.shared.automaton.borrow_mut() = Rc::new(RefCell::new(Automaton::new(&self.shared.source)));
            }
            self.automaton = self.shared.automaton.borrow().clone();
            self.version = u64::MAX;
        }
        if version != self.version || use_user != self.use_user {
            if self.version == u64::MAX {
                self.graph.clear();
            }
            for s in &mut self.stores {
                s.lines.clear();
                s.extras = Extras::default();
                s.changed = 0;
                if self.version == u64::MAX {
                    s.nodes.clear();
                }
            }
            self.version = version;
            self.use_user = use_user;
            self.now = Present::new(user.map_or(0, |u| u.0.tick()) + 1);
            self.decay = ((self.automaton.borrow().reference as f64 - self.now.tick) / 200.0).exp();
            self.user_bound = match user.filter(|_| use_user) {
                Some((db, _)) => {
                    let q = ((self.shared.reference as f64 - self.now.tick) / 200.0).exp();
                    let (commits, dee) = db.peak(&self.now);
                    self.now.bound(self.shared.commits.max(commits), (self.shared.dee * q).max(dee)).ln() + 1e-9
                }
                None => f64::NEG_INFINITY,
            };
        }
        let before = self.graph.input.len();
        self.graph.set_input(input.as_bytes());
        let (kept, void) = (self.graph.kept, self.graph.void);
        let a = self.automaton.borrow();
        for (s, void) in self.stores.iter_mut().zip(void) {
            s.lines.truncate((kept + 1).min(void));
            s.changed = s.changed.min(kept + 1).min(void);
            s.extras.ends.truncate(kept + 1);
            s.extras.list.truncate(s.extras.ends.last().map_or(0, |&n| n as usize));
            if kept < before {
                s.nodes.truncate(kept);
                for (p, n) in s.nodes.iter_mut().enumerate().filter(|x| *x.1 != NONE) {
                    *n = a.climb(*n, kept - p);
                }
            }
        }
        drop(a);
    }

    /// Length of the input that could be interpreted.
    pub fn interpreted(&self) -> usize {
        self.graph.interpreted()
    }
    /// Can it be read the way people type: whole syllables, and after them the first letters of others, or one that is
    /// not finished?
    pub fn is_regular(&self) -> bool {
        self.graph.is_regular()
    }
    /// Number of positions where a syllable may begin.
    pub fn joints(&self) -> usize {
        self.graph.joints()
    }
    /// Is any corrected spelling possible before `end`? Cheap.
    pub fn has_corrections(&self, end: usize) -> bool {
        self.graph.has_corrections(end)
    }
    pub fn is_correction(&self, code: &[i32], end: usize) -> bool {
        self.graph.is_correction(code, end)
    }
    pub fn syllabify(&self, code: &[i32], end: usize) -> Option<SmallVec<[u32; 8]>> {
        self.graph.syllabify(code, end)
    }
    pub fn input_len(&self) -> usize {
        self.graph.input.len()
    }
    /// How many letters `input` begins with that are there already.
    pub fn common(&self, input: &str) -> usize {
        self.graph.input.iter().zip(input.as_bytes()).take_while(|(a, b)| a == b).count()
    }
    pub fn input(&self) -> &str {
        std::str::from_utf8(&self.graph.input).unwrap_or("")
    }
    pub fn dictionary(&self) -> &Rc<Dictionary> {
        &self.shared.source.dict
    }

    // ---- partial matches ----
    /// The node for the letters from `p` to `e`, if any match can end there.
    fn node(&mut self, a: &mut Automaton, p: usize, e: usize) -> Option<u32> {
        let g = &self.graph;
        let nodes = &mut self.stores[g.mode].nodes;
        if nodes.len() <= p {
            nodes.resize(p + 1, NONE);
        }
        let mut n = nodes[p];
        if n == NONE {
            n = g.mode.min(1) as u32;
        }
        let completing = g.completed && e == g.input.len();
        let to = if completing { g.farthest } else { e } - p;
        let mut len = a.len_of(n);
        if len < to {
            while len < to {
                if a.last_of(n) + g.reach <= len {
                    break; // no spelling is long enough to go on from the last match
                }
                n = a.child(&self.shared.source, g, n, p, p + len + 1);
                len += 1;
            }
            nodes[p] = n;
        } else if len > to {
            n = a.climb(n, to);
        } else {
            nodes[p] = n;
        }
        if a.len_of(n) != to {
            return None;
        }
        if completing {
            n = a.child(&self.shared.source, g, n, p, e);
        }
        (!a.states(n).is_empty()).then_some(n)
    }
    /// Finds the partial matches among recent changes that end at `to` or before.
    fn find_extras(&mut self, to: usize) {
        let Some((_, index)) = self.shared.source.user.as_ref().filter(|_| self.use_user) else { return };
        let added = index.added.borrow();
        let g = &self.graph;
        let x = &mut self.stores[g.mode].extras;
        if added.is_empty() || x.ends.len() > to {
            return;
        }
        if x.ends.is_empty() {
            x.ends.push(0);
        }
        for e in x.ends.len()..=to {
            if g.is_vertex(e, g.mode) {
                for edge in &g.positions[e].edges {
                    let from = edge.from as usize;
                    if !g.is_vertex(from, g.mode) {
                        continue;
                    }
                    let items = g.readings(edge.readings, g.mode);
                    let follow = |list: &mut Vec<Extra>, source: Option<u32>| {
                        let s = source.map(|i| list[i as usize]);
                        let node = s.map_or(0, |s| s.node);
                        let children = &added.nodes[node as usize].children;
                        let (Some(first), Some(last)) = (items.first(), items.last()) else { return };
                        let at = if children.len() > 8 { children.partition_point(|c| c.0 < first.id) } else { 0 };
                        for &(id, n) in children[at..].iter().take_while(|c| c.0 <= last.id) {
                            let Some(i) = contains(items, id) else { continue };
                            list.push(Extra {
                                node: n,
                                parent: source.unwrap_or(NONE),
                                start: s.map_or(edge.from, |s| s.start),
                                end: e as u32,
                                syllable: id,
                                depth: s.map_or(1, |s| s.depth.saturating_add(1)),
                                abbreviated: s.is_some_and(|s| s.abbreviated) || i.ty >= ABBREVIATION,
                                full: s.map_or(0, |s| s.full) + if i.ty == NORMAL { (e - from) as u32 } else { 0 },
                                credibility: s.map_or(0.0, |s| s.credibility) + i.credibility,
                                factor: s.map_or(1.0, |s| s.factor) * i.factor,
                            });
                        }
                    };
                    follow(&mut x.list, None);
                    for i in x.at(from) {
                        follow(&mut x.list, Some(i as u32));
                    }
                }
            }
            x.ends.push(x.list.len() as u32);
        }
    }
    fn extras(&self) -> &Extras {
        &self.stores[self.graph.mode].extras
    }
    /// The syllables of a match and where they end, counted from its start.
    fn path(&self, a: &Automaton, word: Word, state: u32) -> Path {
        if !matches!(word, Word::Added(_)) {
            return a.path(state);
        }
        let list = &self.extras().list;
        let mut out = Path::new();
        let mut s = state;
        while s != NONE {
            let x = &list[s as usize];
            out.push((x.syllable, x.end - x.start));
            s = x.parent;
        }
        out.reverse();
        out
    }

    // ---- which matches count ----
    /// Are all vertices on the way good in this graph?
    fn is_sure(&self, a: &Automaton, start: usize, state: u32) -> bool {
        !a.state(state).unsure() || a.path(state).iter().all(|s| self.graph.is_vertex(start + s.1 as usize, self.graph.mode))
    }
    /// librime ignores an abbreviated reading in user dictionaries if the same syllable can be
    /// read from a longer stretch: "zh" for "zhong" rules out "z".
    fn allowed_for_user(&self, a: &Automaton, start: usize, h: &Head) -> bool {
        let abbreviated = match h.word {
            Word::Added(_) => self.extras().list[h.state as usize].abbreviated,
            _ => {
                if !self.is_sure(a, start, h.state) {
                    return false;
                }
                a.state(h.state).abbreviated()
            }
        };
        if !abbreviated {
            return true;
        }
        let g = &self.graph;
        if !matches!(h.word, Word::Added(_)) {
            // only an abbreviation can be shorter than another reading of the same syllable
            // and count as one
            let mut s = a.state(h.state);
            loop {
                let (id, end, short) = (s.syllable, start + s.end as usize, s.short());
                let parent = s.parent;
                if parent != NONE {
                    s = a.state(parent);
                }
                let from = if parent == NONE { start } else { start + s.end as usize };
                if short && g.is_superseded(id, from, end) {
                    return false;
                }
                if parent == NONE {
                    return true;
                }
            }
        }
        let mut from = start;
        for (id, end) in self.path(a, h.word, h.state) {
            let end = start + end as usize;
            let edge = g.outs[from].iter().find(|o| o.0 as usize == end);
            let ty = edge.and_then(|o| contains(g.readings(o.1, g.mode), id)).map_or(NORMAL, |i| i.ty);
            if ty >= ABBREVIATION && g.is_superseded(id, from, end) {
                return false;
            }
            from = end;
        }
        true
    }
    /// Of a word with more than three syllables librime finds only one match (see `follow`).
    fn allowed_for_system(&self, a: &Automaton, g: &SystemGroup, h: &Found) -> bool {
        if !self.is_sure(a, g.start, h.state) {
            return false;
        }
        let depth = a.state(h.state).depth as usize;
        let k = INDEX_LEN as usize;
        if depth <= k || (g.end >= self.graph.interpreted() && !g.completing) {
            return true;
        }
        let path = a.path(h.state);
        let mut code: SmallVec<[u32; 8]> = path[k..].iter().map(|x| x.0).collect();
        if let (true, Word::System { table, entry }) = (h.typed != 0, h.word) {
            let trie = &self.shared.source.dict.tables[table as usize].trie;
            let mut whole = Code::new();
            trie.code_into(trie.node_of_entry(entry), &mut whole);
            code = whole[k..].iter().map(|&x| x as u32).collect();
        }
        self.graph.follow(&code, g.start + path[k - 1].1 as usize, g.completing) == Some((depth - k, g.end))
    }

    // ---- user words ----
    /// The weight as librime computes it, to the last bit: it decides between words that were
    /// used equally often a long time ago.
    #[cold]
    fn user_weight(&self, a: &Automaton, h: &Head) -> f64 {
        let Some((db, _)) = &self.shared.source.user else { return 0.0 };
        let (likelihood, credibility) = match h.word {
            Word::Added(i) => {
                (db.with_changed(i, |c| self.now.likelihood(&c.value)), self.extras().list[h.state as usize].credibility)
            }
            Word::User(i) => (self.now.likelihood(&db.snapshot().value(i)), a.state(h.state).user_credibility),
            Word::Changed(i) => (db.with_changed(i, |c| self.now.likelihood(&c.value)), a.state(h.state).user_credibility),
            Word::System { .. } => (1.0, 0.0),
        };
        likelihood.ln() + credibility
    }
    fn user_key(&self, w: Word) -> (String, String) {
        let Some((db, _)) = &self.shared.source.user else { return Default::default() };
        match w {
            Word::User(i) => (db.snapshot().code(db.snapshot().group_of(i)).into(), db.snapshot().text(i).into()),
            Word::Changed(i) | Word::Added(i) => db.with_changed(i, |c| (c.code.to_string(), c.text.to_string())),
            Word::System { .. } => Default::default(),
        }
    }
    /// Does user word `x` come before `y`?
    fn user_before(&self, a: &Automaton, x: &Head, y: &Head) -> bool {
        let gap = x.key - y.key;
        if gap.abs() > 1e-12 * x.key.max(y.key) {
            return gap > 0.0;
        }
        let (v, w) = (self.user_weight(a, x), self.user_weight(a, y));
        if v != w {
            return v > w;
        }
        // equal weights: the order in which librime comes across them
        compare(&self.path(a, x.word, x.state), &self.path(a, y.word, y.state))
            .then_with(|| match (x.word, y.word) {
                (Word::User(i), Word::User(j)) => i.cmp(&j),
                (i, j) => self.user_key(i).cmp(&self.user_key(j)),
            })
            .is_lt()
    }
    /// Puts a word into its place among those that were evaluated.
    fn insert(&self, a: &Automaton, g: &mut UserGroup, h: Head) {
        let mut i = g.current.len();
        g.current.push(h);
        while i > g.read && self.user_before(a, &h, &g.current[i - 1]) {
            g.current[i] = g.current[i - 1];
            i -= 1;
        }
        g.current[i] = h;
    }
    /// Calculates the keys of more words until none of the others can come first.
    fn settle(&self, a: &Automaton, g: &mut UserGroup) {
        let (Some((node, kind)), Some((db, _))) = (g.node, &self.shared.source.user) else { return };
        let words = a.known_user_words(node, kind);
        while let Some(w) = words.warm.get(g.warm) {
            let best = g.current.get(g.read).map_or(0.0, |h| h.key).max(g.cold.map_or(0.0, |h| h.key));
            if w.limit * g.growth < best * (1.0 - 1e-11) {
                return;
            }
            g.warm += 1;
            if a.state(w.state).depth > g.longest {
                continue;
            }
            let value = || match w.word {
                Word::Changed(i) => db.with_changed(i, |c| c.value),
                Word::User(i) => db.snapshot().value(i),
                _ => Default::default(),
            };
            let d = w.dee * self.decay;
            let p = if d < 20.0 { self.now.estimate(w.commits, d) } else { self.now.likelihood(&value()) };
            if db.discard_aged() && !(d > 1e-190) && !db.visible(&self.now, &value()) {
                continue;
            }
            let h = Head::new(if p > 0.0 { p } else { f64::EPSILON } * w.factor, w.word, w.state, w.typed);
            if self.allowed_for_user(a, g.start, &h) {
                self.insert(a, g, h);
            }
        }
    }
    /// Words that changed since the dictionary was opened.
    fn add_recent(&self, a: &Automaton, g: &mut UserGroup) {
        let Some((db, index)) = &self.shared.source.user else { return };
        let x = self.extras();
        let range = x.at(g.end);
        if range.is_empty() {
            return;
        }
        let added = index.added.borrow();
        let predict = g.node.is_some_and(|n| n.1 == Kind::Predicted);
        for i in range {
            let s = &x.list[i];
            if s.start as usize != g.start || s.depth > g.longest {
                continue;
            }
            let mut allowed = None;
            let mut add = |items: &[u32], typed: u32| {
                for &c in items {
                    let v = db.with_changed(c, |c| c.value);
                    if !db.visible(&self.now, &v) {
                        continue;
                    }
                    let h = Head::new(self.now.likelihood(&v) * s.factor, Word::Added(c), i as u32, typed);
                    if *allowed.get_or_insert_with(|| self.allowed_for_user(a, g.start, &h)) {
                        g.current.push(h);
                    }
                }
            };
            add(&added.nodes[s.node as usize].items, 0);
            if predict && s.depth >= PREDICT_FROM {
                let mut todo: SmallVec<[u32; 8]> = added.nodes[s.node as usize].children.iter().map(|c| c.1).collect();
                while let Some(n) = todo.pop() {
                    let n = &added.nodes[n as usize];
                    todo.extend(n.children.iter().map(|c| c.1));
                    add(&n.items, s.depth as u32);
                }
            }
        }
        if g.current.len() > 1 {
            g.current.sort_unstable_by(|x, y| if self.user_before(a, x, y) { Ordering::Less } else { Ordering::Greater });
        }
    }
    /// The next word that no longer decays, as a head that can be compared with the others.
    fn next_cold(&self, a: &mut Automaton, g: &mut UserGroup) -> Option<Head> {
        let ((node, kind), (db, _)) = (g.node?, self.shared.source.user.as_ref()?);
        loop {
            let f = a.cold_word(&self.shared.source, &self.now, node, kind, g.at)?;
            let mut h = Head::new(0.0, f.word, f.state, f.typed);
            g.at += 1;
            let Word::User(i) = h.word else { return None };
            if db.is_replaced(i) || a.state(h.state).depth > g.longest || !self.allowed_for_user(a, g.start, &h) {
                continue;
            }
            let c = db.snapshot().commits(i);
            h.key = if c > 0 { self.now.estimate(c, 0.0) } else { f64::EPSILON } * a.state(h.state).factor;
            return Some(h);
        }
    }
    /// Begins to enumerate the user words of a stretch.
    fn open_user(&mut self, a: &mut Automaton, g: &mut UserGroup, start: usize, end: usize, longest: u8, predict: bool) {
        let mut current = std::mem::take(&mut g.current);
        current.clear();
        *g = UserGroup { start, end, longest, current, ..Default::default() };
        if self.shared.source.user.is_none() || !self.use_user {
            return;
        }
        self.find_extras(end);
        let kind = if predict { Kind::Predicted } else { Kind::Exact };
        let node = self.node(a, start, end);
        g.node = node.map(|n| (n, kind)).or(predict.then_some((NONE, kind)));
        self.add_recent(a, g);
        g.node = node.map(|n| (n, kind));
        if let Some(n) = node {
            let sorted = a.user_words(&self.shared.source, &self.now, n, kind).sorted;
            g.growth = self.now.growth_since(&sorted);
            g.cold = self.next_cold(a, g);
        }
        self.find_top(a, g);
        // an exact match goes to the front if there is any
        if predict && g.top.is_some_and(|h| h.typed != 0) {
            let mut exact = UserGroup::default();
            self.open_user(a, &mut exact, start, end, longest, false);
            g.front = exact.top;
            g.skip = g.front;
        }
    }
    #[inline]
    fn find_top(&self, a: &Automaton, g: &mut UserGroup) {
        self.settle(a, g);
        let first = g.current.get(g.read);
        g.top_is_cold = match (first, &g.cold) {
            (Some(x), Some(y)) => !self.user_before(a, x, y),
            (None, Some(_)) => true,
            _ => false,
        };
        g.top = if g.top_is_cold { g.cold } else { first.copied() };
    }
    fn user_next(&self, a: &mut Automaton, g: &mut UserGroup) {
        loop {
            if g.front.take().is_none() {
                if g.top.is_none() {
                    return;
                }
                if g.top_is_cold {
                    g.cold = self.next_cold(a, g);
                } else {
                    g.read += 1;
                }
                self.find_top(a, g);
            }
            let Some(skip) = g.skip else { return };
            match g.top {
                Some(t) if skip.word == t.word && skip.state == t.state && skip.typed == t.typed => g.skip = None,
                _ => return,
            }
        }
    }

    // ---- system words ----
    fn system_group(&mut self, a: &mut Automaton, start: usize, end: usize, completing: bool) -> SystemGroup {
        let node = self.node(a, start, end).map(|n| (n, Kind::Exact));
        let predict = completing && end == self.graph.interpreted();
        let mut g = SystemGroup { start, end, node, predict, completing, ..Default::default() };
        self.system_next(a, &mut g);
        g
    }
    fn system_next(&self, a: &mut Automaton, g: &mut SystemGroup) {
        g.next = None;
        while let Some((node, kind)) = g.node {
            match a.system_word(&self.shared.source, node, kind, g.at) {
                Some(h) => {
                    g.at += 1;
                    if self.allowed_for_system(a, g, &h) {
                        g.next = Some(h);
                        return;
                    }
                }
                None if g.predict && kind == Kind::Exact => {
                    g.node = Some((node, Kind::Predicted));
                    g.at = 0;
                }
                None => return,
            }
        }
    }

    // ---- candidates ----
    /// Logarithm of the probability, with penalties for how it was spelled.
    pub fn weight(&self, f: &Found) -> f64 {
        self.weigh(&self.automaton.borrow(), f)
    }
    fn weigh(&self, a: &Automaton, f: &Found) -> f64 {
        match f.word {
            Word::System { table, entry } => {
                self.shared.source.dict.tables[table as usize].weight(entry) as f64 - WEIGHT_BASE + a.state(f.state).credibility
            }
            _ => self.user_weight(a, &Head::new(0.0, f.word, f.state, f.typed)),
        }
    }
    /// Starts listing words from the beginning of the input. `predict`: also longer words that
    /// begin with all of the input.
    pub fn begin(&mut self, predict: bool) {
        let mut l = self.listing.take().unwrap_or_default();
        let automaton = self.automaton.clone();
        let a = &mut *automaton.borrow_mut();
        l.predict = predict;
        let end = self.interpreted() + 1;
        self.open_system(a, &mut l, end);
        self.find_user(a, &mut l, end);
        self.listing = Some(l);
    }
    /// The next word of the user dictionary, and where it ends.
    #[inline]
    pub fn user(&self) -> Option<(usize, Found)> {
        self.listing.as_ref()?.next_user
    }
    #[inline]
    pub fn system(&self) -> Option<(usize, Found)> {
        self.listing.as_ref()?.next_system
    }
    pub fn next_user(&mut self) {
        let mut l = self.listing.take().unwrap_or_default();
        let automaton = self.automaton.clone();
        let a = &mut *automaton.borrow_mut();
        self.user_next(a, &mut l.user);
        let end = l.user.end;
        match l.user.top() {
            Some(h) => l.next_user = Some((end, Found::new(&h))),
            None => self.find_user(a, &mut l, end),
        }
        self.listing = Some(l);
    }
    pub fn next_system(&mut self) {
        let mut l = self.listing.take().unwrap_or_default();
        let automaton = self.automaton.clone();
        let a = &mut *automaton.borrow_mut();
        self.system_next(a, &mut l.system);
        let end = l.system.end;
        match l.system.next {
            Some(f) => l.next_system = Some((end, f)),
            None => {
                self.open_system(a, &mut l, end);
                if l.user_below != 0 {
                    let below = l.user_below;
                    self.find_user(a, &mut l, below);
                }
            }
        }
        self.listing = Some(l);
    }
    /// Goes on with words that end before `below`, unless system words that end there come first.
    fn find_user(&mut self, a: &mut Automaton, l: &mut Listing, below: usize) {
        l.next_user = None;
        l.user_below = 0;
        for end in (1..below).rev() {
            if self.graph.good(end) {
                if l.next_system.is_some_and(|s| s.0 > end) {
                    l.user_below = end + 1;
                    return;
                }
                self.open_user(a, &mut l.user, 0, end, u8::MAX, l.predict && end == self.graph.interpreted());
                if let Some(h) = l.user.top() {
                    l.next_user = Some((end, Found::new(&h)));
                    return;
                }
            }
        }
    }
    fn open_system(&mut self, a: &mut Automaton, l: &mut Listing, below: usize) {
        l.next_system = None;
        for end in (1..below).rev() {
            if self.graph.good(end) {
                l.system = self.system_group(a, 0, end, l.predict);
                if let Some(f) = l.system.next {
                    l.next_system = Some((end, f));
                    return;
                }
            }
        }
    }

    // ---- sentences ----
    /// The word that stands for a stretch of the input in a sentence, and its weight: the best
    /// one of the user dictionary if it has any, else the best one of the system dictionary.
    fn best_word(&mut self, a: &mut Automaton, start: usize, end: usize) -> Option<(Found, f64)> {
        let mut top: Option<Found> = None;
        if self.shared.source.user.is_some() && self.use_user {
            let mut g = self.spare.take().unwrap_or_default();
            self.open_user(a, &mut g, start, end, MAX_SENTENCE_WORD, false);
            top = g.top().map(|h| Found::new(&h));
            self.spare = Some(g);
        }
        if top.is_none() {
            top = self.system_group(a, start, end, false).next;
        }
        let f = top?;
        Some((f, self.weigh(a, &f)))
    }
    fn find_lines(&mut self, a: &mut Automaton, to: usize) {
        let mode = self.graph.mode;
        self.find_extras(to);
        let first = self.stores[mode].lines.len().min(to);
        for e in first..=to {
            if self.stores[mode].lines.get(e).is_some_and(|b| b.complete || e < to) {
                continue;
            }
            let b = if e > 0 && self.graph.good(e) { self.find_line(a, e, e == to) } else { Best { complete: true, ..Default::default() } };
            let lines = &mut self.stores[mode].lines;
            if e < lines.len() { lines[e] = b } else { lines.push(b) }
        }
    }
    /// The best sentences up to `e`. Positions off the complete paths are left for later: if
    /// they get on one, they count as changed. They cannot be part of a sentence now.
    fn find_line(&mut self, a: &mut Automaton, e: usize, several: bool) -> Best {
        let mode = self.graph.mode;
        let mut b = Best { complete: several, ..Default::default() };
        // no word can be better than this
        let letters = |p: usize| (e - p).saturating_sub(self.graph.delimiters);
        let bound = |p: usize| self.shared.system_bound[letters(p).min(63)].max(self.user_bound);
        let mut starts: SmallVec<[(f64, u32); 32]> = SmallVec::new();
        for p in 1..e {
            if let Some(l) = &self.stores[mode].lines[p].any
                && self.graph.is_vertex(p, mode)
            {
                starts.push((l.weight + (bound(p) + WORD_PENALTY), p as u32));
            }
        }
        let better = |old: &Option<Line>, new: &Line| old.is_none_or(|o| new.weight > o.weight || (new.weight == o.weight && new.from < o.from));
        if let Some((word, weight)) = self.best_word(a, 0, e) {
            b.any = Some(Line { weight: 0.0 + (weight + WORD_PENALTY), from: 0, word });
        }
        let mut tie = [false; 2];
        // the most promising start first; none after it can be better than its bound
        while let Some(i) = (0..starts.len()).reduce(|x, y| if starts[y].0 > starts[x].0 { y } else { x }) {
            let (limit, p) = starts.swap_remove(i);
            let goal = if several { &b.several } else { &b.any };
            if goal.is_some_and(|g| limit < g.weight) {
                break;
            }
            let Some((word, weight)) = self.best_word(a, p as usize, e) else { continue };
            let before = self.stores[mode].lines[p as usize].any.map_or(0.0, |l| l.weight);
            let new = Line { weight: before + (weight + WORD_PENALTY), from: p, word };
            tie[0] |= b.any.is_some_and(|o| o.weight == new.weight);
            tie[1] |= b.several.is_some_and(|o| o.weight == new.weight);
            if better(&b.any, &new) {
                b.any = Some(new);
            }
            if better(&b.several, &new) {
                b.several = Some(new);
            }
        }
        if tie[0] {
            b.any = self.first_of_equals(a, e, false);
        }
        if tie[1] {
            b.several = self.first_of_equals(a, e, true);
        }
        b
    }
    /// librime keeps one line for each last word in a hash map, and takes the first one of the best.
    #[cold]
    fn first_of_equals(&mut self, a: &mut Automaton, e: usize, several: bool) -> Option<Line> {
        let mode = self.graph.mode;
        let mut lines: Vec<(CompactString, Line)> = Vec::new();
        for p in several as usize..e {
            let before = match &self.stores[mode].lines[p].any {
                _ if p == 0 => 0.0,
                Some(l) if self.graph.is_vertex(p, mode) => l.weight,
                _ => continue,
            };
            let Some((word, weight)) = self.best_word(a, p, e) else { continue };
            let new = Line { weight: before + (weight + WORD_PENALTY), from: p as u32, word };
            let text = self.text(&word);
            match lines.iter_mut().find(|l| l.0 == text) {
                Some(l) if new.weight > l.1.weight => l.1 = new,
                Some(_) => {}
                None => lines.push((text, new)),
            }
        }
        let order = boost_order::iteration(lines.iter().map(|l| l.0.as_str()));
        order.into_iter().map(|i| lines[i].1).reduce(|best, l| if l.weight > best.weight { l } else { best })
    }
    /// The best way to read the whole input as at least two words.
    pub fn sentence(&mut self) -> Option<SentenceFound> {
        let total = self.interpreted();
        let automaton = self.automaton.clone();
        let a = &mut *automaton.borrow_mut();
        self.find_lines(a, total);
        let lines = &self.stores[self.graph.mode].lines;
        let mut line = lines.get(total)?.several?;
        let weight = line.weight;
        let mut words: SmallVec<[(DictEntry, usize); 8]> = SmallVec::new();
        let mut end = total;
        loop {
            words.push((self.make_entry(a, &line.word), end));
            end = line.from as usize;
            if end == 0 {
                break;
            }
            line = lines[end].any?;
        }
        words.reverse();
        Some(SentenceFound { words, weight })
    }
    /// For sentences that are made elsewhere, by somebody who keeps the words from key to key.
    /// Returns in which of three ways the input is read now (see `graph`), and the first end position
    /// where words may be different from what they were when this was asked in the same way before.
    /// The caller has to look at all words from there on.
    pub fn changes(&mut self) -> (usize, usize) {
        let mode = self.graph.mode;
        (mode, std::mem::replace(&mut self.stores[mode].changed, usize::MAX))
    }
    /// May words begin and end there?
    pub fn is_joint(&self, at: usize) -> bool {
        at <= self.interpreted() && self.graph.good(at)
    }
    /// The best words from `start` to `end`, at most `limit`: first those of the user dictionary,
    /// then those of the system dictionary, whether they are the same or not.
    pub fn words_between(&mut self, start: usize, end: usize, limit: usize, mut add: impl FnMut(DictEntry)) {
        let automaton = self.automaton.clone();
        let a = &mut *automaton.borrow_mut();
        let mut n = 0;
        if self.shared.source.user.is_some() && self.use_user {
            let mut g = self.spare.take().unwrap_or_default();
            self.open_user(a, &mut g, start, end, MAX_SENTENCE_WORD, false);
            while n < limit
                && let Some(h) = g.top()
            {
                add(self.make_entry(a, &Found::new(&h)));
                n += 1;
                self.user_next(a, &mut g);
            }
            self.spare = Some(g);
        }
        if n < limit {
            let mut g = self.system_group(a, start, end, false);
            while n < limit
                && let Some(f) = g.next
            {
                add(self.make_entry(a, &f));
                n += 1;
                self.system_next(a, &mut g);
            }
        }
    }

    // ---- for other ways to choose ----
    /// The syllables that can be read from a position on, if the rest of the input can be read
    /// after them: where each one ends, its number, and the penalty for how it is spelled.
    pub fn readings_from(&self, start: usize, mut f: impl FnMut(usize, u32, f64)) {
        let g = &self.graph;
        if start >= g.interpreted() || !g.good(start) {
            return;
        }
        for &(end, r) in g.outs[start].iter().filter(|o| g.good(o.0 as usize)) {
            g.readings(r, g.mode).iter().for_each(|i| f(end as usize, i.id, i.credibility));
        }
    }
    /// The same for all positions, as it will be if an abbreviated syllable follows the input:
    /// `f` gets the start as well. Returns the length of the input, or 0 if nothing can follow.
    pub fn readings_ahead(&self, mut f: impl FnMut(usize, usize, u32, f64)) -> usize {
        let good = self.graph.good_ahead();
        for start in (0..good.len()).filter(|&i| good[i]) {
            for &(end, r) in self.graph.outs[start].iter().filter(|o| good.get(o.0 as usize) == Some(&true)) {
                self.graph.readings(r, 1).iter().for_each(|i| f(start, end as usize, i.id, i.credibility));
            }
        }
        good.len().saturating_sub(1)
    }
    /// For following any letters: the node after one more of them, where 0 is before the first one. None if nothing is
    /// spelled that way.
    pub fn next_letter(&self, node: u32, letter: u8) -> Option<u32> {
        let n = self.shared.spellings.prism.step(node, letter);
        (n != NONE).then_some(n)
    }
    /// The syllables that the letters on the way to a node stand for: number, penalty, and whether it is spelled as a
    /// whole, without a correction.
    pub fn spelled(&self, node: u32, mut f: impl FnMut(u32, f64, bool)) {
        let v = self.shared.spellings.prism.value(node);
        if v != NONE {
            self.graph.readings(Readings::Spelling(v), 1).iter().for_each(|i| f(i.id, i.credibility, i.ty <= FUZZY && !i.correction));
        }
    }
    /// The penalty for how the letters of a word are spelled.
    pub fn spelling(&self, f: &Found) -> f64 {
        match f.word {
            Word::Added(_) => self.extras().list[f.state as usize].credibility,
            _ => self.automaton.borrow().state(f.state).credibility,
        }
    }
    /// Logarithm of the frequency of a word in the system dictionary.
    pub fn frequency(&self, f: &Found) -> Option<f64> {
        match f.word {
            Word::System { table, entry } => Some(self.shared.source.dict.tables[table as usize].weight(entry) as f64 - WEIGHT_BASE),
            _ => None,
        }
    }
    /// How often the user has chosen a word.
    pub fn commits(&self, f: &Found) -> i32 {
        match (f.word, &self.shared.source.user) {
            (Word::User(i), Some((db, _))) => db.snapshot().commits(i),
            (Word::Changed(i) | Word::Added(i), Some((db, _))) => db.with_changed(i, |c| c.value.commits),
            _ => 0,
        }
    }

    // ---- results ----
    /// The text of a word and whether it stays where it is as long as the dictionaries are open.
    #[inline]
    pub fn with_text<R>(&self, f: &Found, then: impl FnOnce(&str, bool) -> R) -> R {
        let source = &self.shared.source;
        match (f.word, &source.user) {
            (Word::System { table, entry }, _) => then(source.dict.tables[table as usize].text(entry), true),
            (Word::User(i), Some((db, _))) => then(db.snapshot().text(i), true),
            (Word::Changed(i) | Word::Added(i), Some((db, _))) => db.with_changed(i, |c| then(&c.text, false)),
            _ => then("", true),
        }
    }
    /// A number for the way the letters of a word were read; the same letters read in the same
    /// way always have the same one.
    pub fn reading(&self, f: &Found) -> Option<u64> {
        (!matches!(f.word, Word::Added(_))).then(|| self.automaton.borrow().id << 32 | f.state as u64)
    }
    pub fn text(&self, f: &Found) -> CompactString {
        let source = &self.shared.source;
        match (f.word, &source.user) {
            (Word::System { table, entry }, _) => source.dict.tables[table as usize].text(entry).into(),
            (Word::User(i), Some((db, _))) => db.snapshot().text(i).into(),
            (Word::Changed(i) | Word::Added(i), Some((db, _))) => db.with_changed(i, |c| c.text.clone()),
            _ => CompactString::default(),
        }
    }
    /// The syllables of a word as far as they were typed.
    pub fn typed_code(&self, f: &Found) -> Code {
        self.path(&self.automaton.borrow(), f.word, f.state).iter().map(|s| s.0 as i32).collect()
    }
    /// All syllables of a word.
    pub fn code(&self, f: &Found) -> Code {
        if f.typed == 0 {
            return self.path(&self.automaton.borrow(), f.word, f.state).iter().map(|s| s.0 as i32).collect();
        }
        self.entry(f).code
    }
    pub fn entry(&self, f: &Found) -> DictEntry {
        self.make_entry(&self.automaton.borrow(), f)
    }
    fn make_entry(&self, a: &Automaton, f: &Found) -> DictEntry {
        let mut e = DictEntry { weight: self.weigh(a, f), matching_code_size: f.typed, ..Default::default() };
        e.quality_len = match f.word {
            Word::System { .. } => a.state(f.state).full as f64,
            Word::User(_) | Word::Changed(_) => a.state(f.state).user_full as f64,
            Word::Added(_) => self.extras().list[f.state as usize].full as f64,
        };
        if f.typed == 0 {
            e.code = self.path(a, f.word, f.state).iter().map(|s| s.0 as i32).collect();
        }
        match f.word {
            Word::System { table, entry } => {
                let t = &self.shared.source.dict.tables[table as usize];
                e.text = t.text(entry).into();
                if f.typed != 0 {
                    t.trie.code_into(t.trie.node_of_entry(entry), &mut e.code);
                }
            }
            Word::User(i) => {
                if let Some((db, _)) = &self.shared.source.user {
                    let sn = db.snapshot();
                    e.text = sn.text(i).into();
                    e.commit_count = sn.commits(i);
                    if f.typed != 0 {
                        e.code = self.code_of(sn.code(sn.group_of(i)));
                    }
                }
            }
            Word::Changed(i) | Word::Added(i) => {
                if let Some((db, _)) = &self.shared.source.user {
                    db.with_changed(i, |c| {
                        e.text = c.text.clone();
                        e.commit_count = c.value.commits;
                        if f.typed != 0 {
                            e.code = self.code_of(&c.code);
                        }
                    });
                }
            }
        }
        e
    }
    fn code_of(&self, code: &str) -> Code {
        let t = self.shared.source.dict.primary();
        code.split(' ').filter(|s| !s.is_empty()).filter_map(|s| t.syllable_id(s)).map(|i| i as i32).collect()
    }
}
