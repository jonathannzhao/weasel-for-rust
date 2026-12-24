// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! What can be made of a string of letters, remembered.
//!
//! Which words are possible between two positions depends on the letters between them only. So
//! the partial matches are kept in a tree of typed letters, like the states of an automaton that
//! is built while it runs: each node has the ways to read all its letters as syllables that begin
//! some word, and lists of the words that are complete there, best first. Typing something that
//! was typed before, or a syllable that occurred elsewhere, follows existing nodes.
//!
//! Words that were committed since the dictionary was opened are put into the lists when these are
//! looked at the next time, unless their codes are new (see `Extras`).
use super::Found;
use super::graph::*;
use crate::dictionary::{Dictionary, EAGER};
use crate::hash::{FxHashMap, FxHashSet};
use crate::trie::{NONE, Trie};
use crate::user::{Present, UserDb, UserIndex, Value};
use smallvec::SmallVec;
use std::cmp::Ordering;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Syllables that index codes in librime's table; the rest of a code is matched differently.
pub(super) const INDEX_LEN: u8 = 3;
/// Words are predicted from this many syllables on.
pub(super) const PREDICT_FROM: u8 = 4;
/// Partial matches to remember before starting all over again; 48 bytes each.
const ENOUGH: usize = 700_000;
/// User words are sorted again after so many commits. The older the order is, the more words
/// have to be looked at to find the best ones.
const SORT_AGAIN: f64 = 200.0;

/// Keys of the tree besides letters.
const STRICT: u32 = 1 << 8;
const COMPLETIONS: u32 = 1 << 16;

/// The dictionaries.
pub(super) struct Source {
    pub dict: Rc<Dictionary>,
    pub user: Option<(Rc<UserDb>, Rc<UserIndex>)>,
    /// Words of the system dictionary that must not appear.
    pub exclude: Rc<FxHashSet<String>>,
}
impl Source {
    fn excluded(&self, text: &str) -> bool {
        !self.exclude.is_empty() && self.exclude.contains(text)
    }
}

const ABBREVIATED: u8 = 1;
/// Goes through a spelling that is only allowed in a graph where its end is reached otherwise.
const UNSURE: u8 = 2;
/// Its last syllable is abbreviated.
const SHORT: u8 = 4;

/// A partial match: one way to read all letters as syllables that begin some word.
#[derive(Clone, Copy, Debug)]
pub(super) struct State {
    /// Node in the primary table and in the user dictionary.
    pub node: u32,
    pub user: u32,
    pub parent: u32,
    pub syllable: u32,
    /// Where the last syllable ends, in letters from the start.
    pub end: u16,
    /// Letters of normal spellings: in the first three syllables, as librime's table query has it,
    /// and in all.
    pub full: u16,
    pub user_full: u16,
    pub depth: u8,
    flags: u8,
    /// Sums over the same.
    pub credibility: f64,
    pub user_credibility: f64,
    /// exp(user_credibility)
    pub factor: f64,
}
impl State {
    #[inline]
    pub fn abbreviated(&self) -> bool {
        self.flags & ABBREVIATED != 0
    }
    #[inline]
    pub fn unsure(&self) -> bool {
        self.flags & UNSURE != 0
    }
    #[inline]
    pub fn short(&self) -> bool {
        self.flags & SHORT != 0
    }
}

#[derive(Clone, Copy, Debug)]
struct Node {
    parent: u32,
    len: u32,
    /// The greatest length up to this one at which there are partial matches.
    last: u32,
    states: (u32, u32),
    words: u32,
}

/// Which word: enough to find it again.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Word {
    System { table: u32, entry: u32 },
    User(u32),
    /// A changed record of the user dictionary.
    Changed(u32),
    /// The same if its code is new; then the state is an `Extra`.
    Added(u32),
}
/// A word, and the rest of the list it stands in.
#[derive(Clone, Copy, Debug)]
pub(super) struct Head {
    /// The greater, the earlier. System: weight with credibility. User: probability times
    /// exp(credibility); in lists of words that are no longer decaying, commits instead of
    /// probability.
    pub key: f64,
    pub word: Word,
    pub state: u32,
    /// Non-zero for a prediction: number of syllables typed.
    pub typed: u32,
    /// User: the group and the next place in its order. System: the end of the entries.
    group: u32,
    next: u32,
}
impl Head {
    pub fn new(key: f64, word: Word, state: u32, typed: u32) -> Head {
        Head { key, word, state, typed, group: 0, next: 0 }
    }
}
/// A list of words that is sorted as far as it has been read.
#[derive(Default, Debug)]
pub(super) struct List {
    done: Vec<Found>,
    rest: Vec<Head>,
    heap: bool,
}
/// A user word whose weight still changes from commit to commit.
#[derive(Clone, Copy, Debug)]
pub(super) struct Warm {
    pub word: Word,
    pub state: u32,
    pub typed: u32,
    pub commits: i32,
    /// As of the reference time; NaN if it has to be calculated in full.
    pub dee: f64,
    pub factor: f64,
    /// What its key was at most when the list was sorted.
    pub limit: f64,
}
#[derive(Default, Debug)]
pub(super) struct UserWords {
    /// Words whose order does not change any more.
    pub cold: List,
    /// Sorted by `limit`, for the time `sorted`.
    pub warm: Vec<Warm>,
    pub sorted: Present,
    /// Changes of the dictionary that are taken into account.
    seen: u32,
    /// Where the words come from: node of the user dictionary, state, `typed`.
    homes: Vec<(u32, u32, u32)>,
    /// The least and the greatest of these nodes.
    range: (u32, u32),
    /// Needed growth for words that were used to go before those that never were.
    needs: f64,
}
impl Warm {
    /// `dee` is that of the record, `tick` its time.
    fn new(word: Word, state: u32, typed: u32, v: &Value, reference: u64, factor: f64) -> Warm {
        let age = v.tick as f64 - reference as f64;
        let dee = if age < 100_000.0 { v.dee * (age / 200.0).exp() } else { f64::NAN };
        Warm { word, state, typed, commits: v.commits, dee, factor, limit: 0.0 }
    }
    fn set_limit(&mut self, now: &Present, decay: f64) {
        let d = self.dee * decay;
        // the bound for the growth is not made for words that are used all the time
        self.limit = if d < 20.0 {
            let p = now.estimate(self.commits, d);
            (if self.commits > 0 { p } else { p.max(f64::EPSILON) }) * self.factor
        } else {
            f64::INFINITY
        };
    }
}
impl UserWords {
    fn sort(&mut self, now: &Present, reference: u64) {
        let decay = ((reference as f64 - now.tick) / 200.0).exp();
        for w in &mut self.warm {
            w.set_limit(now, decay);
        }
        self.warm.sort_unstable_by(|a, b| b.limit.total_cmp(&a.limit));
        self.sorted = *now;
    }
    /// A record has changed.
    fn update(&mut self, mut new: Warm, base: Option<u32>, now: &Present, reference: u64) {
        let old = |w: &Warm| w.state == new.state && (w.word == new.word || base.is_some_and(|b| w.word == Word::User(b)));
        let old = self.warm.iter().position(old);
        if new.commits < 0 {
            if let Some(i) = old {
                self.warm.remove(i);
            }
            return;
        }
        new.set_limit(now, ((reference as f64 - now.tick) / 200.0).exp());
        // as of the time of the order: commits may have weighed more then
        new.limit *= self.sorted.weight_of_commits_since(now);
        // often it is near the beginning and stays there
        let mut i = old.unwrap_or_else(|| {
            self.warm.push(new);
            self.warm.len() - 1
        });
        while i > 0 && self.warm[i - 1].limit < new.limit {
            self.warm[i] = self.warm[i - 1];
            i -= 1;
        }
        while i + 1 < self.warm.len() && self.warm[i + 1].limit > new.limit {
            self.warm[i] = self.warm[i + 1];
            i += 1;
        }
        self.warm[i] = new;
    }
}
#[derive(Default)]
struct Words {
    system: Option<List>,
    predicted: Option<List>,
    user: Option<UserWords>,
    user_predicted: Option<UserWords>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Kind {
    Exact,
    /// System: only words that go on. User: those and the exact ones.
    Predicted,
}

pub(super) struct Automaton {
    /// Different for each.
    pub id: u64,
    nodes: Vec<Node>,
    children: FxHashMap<u64, u32>,
    states: Vec<State>,
    /// Matches in further tables (packs): so many numbers per state.
    packs: usize,
    pack_nodes: Vec<u32>,
    words: Vec<Words>,
    completions: FxHashMap<Box<[u8]>, u32>,
    /// Time for which `Warm::dee` is given.
    pub reference: u64,
    scratch: Vec<[u32; 2]>,
}

pub(super) type Path = SmallVec<[(u32, u32); 8]>;

impl Automaton {
    pub fn new(source: &Source) -> Automaton {
        let root = Node { parent: NONE, len: 0, last: 0, states: (0, 0), words: NONE };
        static COUNT: AtomicU64 = AtomicU64::new(0);
        Automaton {
            id: COUNT.fetch_add(1, Relaxed),
            // one root for inputs without abbreviations, one for the others
            nodes: vec![root; 2],
            children: Default::default(),
            states: Vec::new(),
            packs: source.dict.tables.len() - 1,
            pack_nodes: Vec::new(),
            words: Vec::new(),
            completions: Default::default(),
            reference: source.user.as_ref().map_or(0, |u| u.0.tick()) + 1,
            scratch: Vec::new(),
        }
    }
    pub fn is_full(&self, tick: u64) -> bool {
        self.states.len() > ENOUGH || tick.abs_diff(self.reference) > 90_000
    }
    #[inline]
    pub fn len_of(&self, node: u32) -> usize {
        self.nodes[node as usize].len as usize
    }
    #[inline]
    pub fn last_of(&self, node: u32) -> usize {
        self.nodes[node as usize].last as usize
    }
    /// The node for the first `len` letters.
    #[inline]
    pub fn climb(&self, mut node: u32, len: usize) -> u32 {
        while self.nodes[node as usize].len as usize > len {
            node = self.nodes[node as usize].parent;
        }
        node
    }
    #[inline]
    pub fn states(&self, node: u32) -> std::ops::Range<u32> {
        let r = self.nodes[node as usize].states;
        r.0..r.1
    }
    #[inline]
    pub fn state(&self, i: u32) -> &State {
        &self.states[i as usize]
    }
    /// The path of a state: (syllable, end), first syllable first.
    pub fn path(&self, state: u32) -> Path {
        let mut out = Path::new();
        let mut s = state;
        while s != NONE {
            let x = &self.states[s as usize];
            out.push((x.syllable, x.end as u32));
            s = x.parent;
        }
        out.reverse();
        out
    }

    /// The letters from `from` to `end` of the input, where `node` stands for those before the last.
    /// `end` must be next to it, or be reached by completing a syllable.
    pub fn child(&mut self, source: &Source, g: &Graph, node: u32, from: usize, end: usize) -> u32 {
        let key = if g.completed && end == g.input.len() {
            let rest = &g.input[g.farthest..];
            let new = self.completions.len() as u32;
            COMPLETIONS + match self.completions.get(rest) {
                Some(&i) => i,
                None => *self.completions.entry(rest.into()).or_insert(new),
            }
        } else {
            // a single spelling for all of the input is read differently then
            let strict = from == 0 && end == g.input.len() && g.is_strict();
            g.input[end - 1] as u32 | if strict { STRICT } else { 0 }
        };
        let k = (node as u64) << 32 | key as u64;
        match self.children.get(&k) {
            Some(&n) => n,
            None => self.make(source, g, node, from, end, k),
        }
    }
    #[cold]
    fn make(&mut self, source: &Source, g: &Graph, node: u32, from: usize, end: usize, key: u64) -> u32 {
        let len = (end - from) as u32;
        let mode = self.climb(node, 0) as usize;
        let first = self.states.len() as u32;
        for e in &g.positions[end].edges {
            let items = g.readings(e.readings, mode);
            let Some(at) = (e.from as usize).checked_sub(from) else { continue };
            if items.is_empty() {
                continue;
            }
            let letters = len - at as u32;
            let flags = if g.best(e.readings) > WORST[mode] { UNSURE } else { 0 };
            if at == 0 {
                self.step(source, None, len, letters, items, flags);
                continue;
            }
            let n = self.climb(node, at);
            if self.len_of(n) == at {
                for s in self.states(n) {
                    self.step(source, Some(s), len, letters, items, flags);
                }
            }
        }
        let last = if self.states.len() as u32 > first { len } else { self.nodes[node as usize].last };
        let n = self.nodes.len() as u32;
        self.nodes.push(Node { parent: node, len, last, states: (first, self.states.len() as u32), words: NONE });
        self.children.insert(key, n);
        n
    }
    /// Follows one edge from one partial match (or from the start itself).
    fn step(&mut self, source: &Source, from: Option<u32>, end: u32, letters: u32, items: &[Item], flags: u8) {
        const ROOT: State = State {
            node: 0,
            user: 0,
            parent: NONE,
            syllable: 0,
            end: 0,
            full: 0,
            user_full: 0,
            depth: 0,
            flags: 0,
            credibility: 0.0,
            user_credibility: 0.0,
            factor: 1.0,
        };
        let s = from.map_or(ROOT, |i| self.states[i as usize]);
        let mut found = std::mem::take(&mut self.scratch);
        found.clear();
        found.resize(items.len(), [NONE; 2]);
        follow(&source.dict.primary().trie, s.node, items, |k, n| found[k][0] = n);
        if let Some((_, index)) = &source.user {
            follow(&index.trie, s.user, items, |k, n| found[k][1] = n);
        }
        for (i, &[node, user]) in items.iter().zip(&found) {
            let mut any = node & user != NONE;
            if self.packs > 0 {
                for t in 0..self.packs {
                    let from = from.map_or(0, |i| self.pack_nodes[i as usize * self.packs + t]);
                    let n = if from == NONE { NONE } else { source.dict.tables[t + 1].trie.find(from, i.id) };
                    any |= n != NONE;
                    self.pack_nodes.push(n);
                }
                if !any {
                    self.pack_nodes.truncate(self.states.len() * self.packs);
                }
            }
            if !any {
                continue;
            }
            let full = if i.ty == NORMAL { letters as u16 } else { 0 };
            let indexed = s.depth < INDEX_LEN;
            self.states.push(State {
                node,
                user,
                parent: from.unwrap_or(NONE),
                syllable: i.id,
                end: end as u16,
                full: if indexed { s.full + full } else { s.full },
                user_full: s.user_full + full,
                depth: s.depth.saturating_add(1),
                flags: s.flags & !SHORT | flags | if i.ty >= ABBREVIATION { ABBREVIATED | SHORT } else { 0 },
                credibility: if indexed { s.credibility + i.credibility } else { s.credibility },
                user_credibility: s.user_credibility + i.credibility,
                factor: s.factor * i.factor,
            });
        }
        self.scratch = found;
    }
    pub fn table_node(&self, state: u32, table: usize) -> u32 {
        match table {
            0 => self.states[state as usize].node,
            t => self.pack_nodes[state as usize * self.packs + t - 1],
        }
    }

    // ---- order ----
    pub fn compare_paths(&self, a: u32, b: u32) -> Ordering {
        if a == b { Ordering::Equal } else { compare(&self.path(a), &self.path(b)) }
    }
    /// Does system word `a` come before `b`?
    fn system_before(&self, source: &Source, a: &Head, b: &Head) -> bool {
        if a.key != b.key {
            return a.key > b.key;
        }
        let (Word::System { table: s, entry: i }, Word::System { table: t, entry: j }) = (a.word, b.word) else {
            return false;
        };
        if s != t {
            return s < t;
        }
        // librime first adds the words of more than three syllables, by the end of the third
        let (x, y) = (self.path(a.state), self.path(b.state));
        let k = INDEX_LEN as usize;
        match (x.len() > k, y.len() > k) {
            (true, false) => true,
            (false, true) => false,
            (true, true) => {
                let rank = |e| source.dict.tables[s as usize].rank(e);
                x[k - 1].1.cmp(&y[k - 1].1).then_with(|| compare(&x[..k], &y[..k])).then_with(|| rank(i).cmp(&rank(j))).is_lt()
            }
            (false, false) => x.len().cmp(&y.len()).then_with(|| compare(&x, &y)).then(i.cmp(&j)).is_lt(),
        }
    }
    /// The same among user words that are no longer decaying.
    fn cold_before(&self, source: &Source, now: &Present, a: &Head, b: &Head) -> bool {
        let gap = a.key - b.key;
        if gap.abs() > 1e-12 * a.key.max(b.key) {
            return gap > 0.0;
        }
        let (Some((db, _)), Word::User(i), Word::User(j)) = (&source.user, a.word, b.word) else { return false };
        let weight = |h: &Head, i| now.likelihood(&db.snapshot().value(i)).ln() + self.states[h.state as usize].user_credibility;
        let (x, y) = (weight(a, i), weight(b, j));
        if x != y {
            return x > y;
        }
        self.compare_paths(a.state, b.state).then(i.cmp(&j)).is_lt()
    }

    // ---- lists ----
    fn words(&mut self, node: u32) -> &mut Words {
        if self.nodes[node as usize].words == NONE {
            self.nodes[node as usize].words = self.words.len() as u32;
            self.words.push(Words::default());
        }
        &mut self.words[self.nodes[node as usize].words as usize]
    }
    /// Place `i` of the system words of a node.
    pub fn system_word(&mut self, source: &Source, node: u32, kind: Kind, i: usize) -> Option<Found> {
        fn slot(w: &mut Words, kind: Kind) -> &mut Option<List> {
            if kind == Kind::Exact { &mut w.system } else { &mut w.predicted }
        }
        let known = slot(self.words(node), kind);
        if let Some(h) = known.as_ref().and_then(|l| l.done.get(i)) {
            return Some(*h);
        }
        let mut l = match known.take() {
            Some(l) => l,
            None => self.system_list(source, node, kind),
        };
        while l.done.len() <= i && !l.rest.is_empty() {
            self.read(&mut l, |a, x, y| a.system_before(source, x, y), |h| {
                let Word::System { table, mut entry } = h.word else { return false };
                let t = &source.dict.tables[table as usize];
                entry += 1;
                while entry < h.next && source.excluded(t.text(entry)) {
                    entry += 1;
                }
                if entry >= h.next {
                    return false;
                }
                h.key = t.weight(entry) as f64 + self.states[h.state as usize].credibility;
                h.word = Word::System { table, entry };
                true
            });
        }
        let h = l.done.get(i).copied();
        *slot(self.words(node), kind) = Some(l);
        h
    }
    fn system_list(&self, source: &Source, node: u32, kind: Kind) -> List {
        let mut l = List::default();
        for i in self.states(node) {
            let s = &self.states[i as usize];
            for (table, t) in source.dict.tables.iter().enumerate() {
                let n = self.table_node(i, table);
                if n == NONE {
                    continue;
                }
                let head = |entry: u32, end: u32, typed: u8| Head {
                    key: t.weight(entry) as f64 + s.credibility,
                    word: Word::System { table: table as u32, entry },
                    state: i,
                    typed: typed as u32,
                    group: 0,
                    next: end,
                };
                if kind == Kind::Exact {
                    let mut r = t.trie.entries(n);
                    while !r.is_empty() && source.excluded(t.text(r.start)) {
                        r.start += 1;
                    }
                    if !r.is_empty() {
                        l.rest.push(head(r.start, r.end, 0));
                    }
                } else if s.depth > INDEX_LEN || (source.dict.eager == Some(table) && s.depth >= EAGER) {
                    let mut level = t.trie.children(n);
                    while !level.is_empty() {
                        let entries = t.trie.entries(level.start).start..t.trie.entries(level.end - 1).end;
                        l.rest.extend(entries.filter(|&e| !source.excluded(t.text(e))).map(|e| head(e, e + 1, s.depth)));
                        level = t.trie.children(level.start).start..t.trie.children(level.end - 1).end;
                    }
                }
            }
        }
        l
    }
    /// Reads one more word of a list. `next` moves a head on and tells whether there was more.
    fn read(&self, l: &mut List, before: impl Fn(&Automaton, &Head, &Head) -> bool, next: impl Fn(&mut Head) -> bool) {
        let n = l.rest.len();
        let at = if l.heap {
            0
        } else if l.done.is_empty() {
            // often nobody asks for a second one
            (1..n).fold(0, |a, b| if before(self, &l.rest[b], &l.rest[a]) { b } else { a })
        } else {
            for i in (0..n / 2).rev() {
                sift(&mut l.rest, i, |x, y| before(self, x, y));
            }
            l.heap = true;
            0
        };
        l.done.push(Found::new(&l.rest[at]));
        if !next(&mut l.rest[at]) {
            l.rest.swap_remove(at);
        }
        if l.heap {
            sift(&mut l.rest, at, |x, y| before(self, x, y));
        }
    }
    /// The user words of a node as of the time the dictionary was opened.
    pub fn user_words(&mut self, source: &Source, now: &Present, node: u32, kind: Kind) -> &UserWords {
        fn slot(w: &mut Words, kind: Kind) -> &mut Option<UserWords> {
            if kind == Kind::Exact { &mut w.user } else { &mut w.user_predicted }
        }
        let reference = self.reference;
        let known = slot(self.words(node), kind);
        match known {
            Some(w) if w.needs <= now.estimate(1, 0.0) => {
                if !(0.0..SORT_AGAIN).contains(&(now.tick - w.sorted.tick)) {
                    w.sort(now, reference); // time goes back when a commit is taken back
                }
                if let Some((_, index)) = &source.user
                    && w.seen < index.changes.borrow().count
                {
                    self.look_at_changes(source, now, node, kind);
                }
            }
            _ => {
                let mut new = self.user_list(source, node, kind);
                new.sort(now, reference);
                *slot(self.words(node), kind) = Some(new);
            }
        }
        slot(self.words(node), kind).as_ref().expect("just made")
    }
    /// Brings the words of a node up to date.
    fn look_at_changes(&mut self, source: &Source, now: &Present, node: u32, kind: Kind) {
        let Some((db, index)) = &source.user else { return };
        let words = self.words(node);
        let slot = if kind == Kind::Exact { &mut words.user } else { &mut words.user_predicted };
        let Some(mut w) = slot.take() else { return };
        let changes = index.changes.borrow();
        // the nodes of single syllables are side by side
        let near = w.homes.len() > 4 && w.range.1 - w.range.0 < 128;
        if near && changes.last[w.range.0 as usize..=w.range.1 as usize].iter().fold(0, |a, &b| a.max(b)) <= w.seen {
            w.seen = changes.count;
        }
        for h in 0..if w.seen < changes.count { w.homes.len() } else { 0 } {
            let (home, state, typed) = w.homes[h];
            if changes.last[home as usize] <= w.seen {
                continue;
            }
            let factor = self.states[state as usize].factor;
            for &item in changes.at.get(&home).into_iter().flatten() {
                if changes.records[item as usize].1 > w.seen {
                    db.with_changed(item, |c| {
                        w.update(Warm::new(Word::Changed(item), state, typed, &c.value, self.reference, factor), c.base, now, self.reference);
                    });
                }
            }
        }
        w.seen = changes.count;
        drop(changes);
        let words = self.words(node);
        *(if kind == Kind::Exact { &mut words.user } else { &mut words.user_predicted }) = Some(w);
    }
    /// The same when `user_words` has been called for this moment.
    #[inline]
    pub fn known_user_words(&self, node: u32, kind: Kind) -> &UserWords {
        let w = &self.words[self.nodes[node as usize].words as usize];
        (if kind == Kind::Exact { &w.user } else { &w.user_predicted }).as_ref().expect("asked for before")
    }
    /// Place `i` of those that no longer decay. Its key is for sorting; see `cold_likelihood`.
    #[inline]
    pub fn cold_word(&mut self, source: &Source, now: &Present, node: u32, kind: Kind, i: usize) -> Option<Found> {
        let w = self.known_user_words(node, kind);
        if let Some(h) = w.cold.done.get(i) {
            return Some(*h);
        }
        if w.cold.rest.is_empty() {
            return None;
        }
        self.read_cold(source, now, node, kind, i)
    }
    #[cold]
    fn read_cold(&mut self, source: &Source, now: &Present, node: u32, kind: Kind, i: usize) -> Option<Found> {
        let words = self.words(node);
        let slot = if kind == Kind::Exact { &mut words.user } else { &mut words.user_predicted };
        let mut w = slot.take()?;
        let l = &mut w.cold;
        let db = &source.user.as_ref()?.0;
        while l.done.len() <= i && !l.rest.is_empty() {
            self.read(l, |a, x, y| a.cold_before(source, now, x, y), |h| {
                let (_, cold) = db.snapshot().group(h.group);
                let Some(&n) = cold.get(h.next as usize) else { return false };
                h.next += 1;
                h.word = Word::User(n);
                h.key = cold_key(db.snapshot().commits(n), self.states[h.state as usize].factor);
                true
            });
        }
        let h = l.done.get(i).copied();
        let words = self.words(node);
        *(if kind == Kind::Exact { &mut words.user } else { &mut words.user_predicted }) = Some(w);
        h
    }
    fn user_list(&self, source: &Source, node: u32, kind: Kind) -> UserWords {
        let mut w = UserWords::default();
        let Some((db, index)) = &source.user else { return w };
        let snapshot = db.snapshot();
        let changes = index.changes.borrow();
        w.seen = changes.count;
        let (mut used, mut never, mut lowest) = (false, false, 1f64);
        let mut homes: Vec<(u32, u32, u32)> = Vec::new();
        let mut add = |g: u32, i: u32, s: &State, typed: u8| {
            let (warm, cold) = snapshot.group(g);
            for &word in warm.iter().filter(|w| !db.is_replaced(**w)) {
                w.warm.push(Warm::new(Word::User(word), i, typed as u32, &snapshot.value(word), self.reference, s.factor));
            }
            if let Some(&first) = cold.first() {
                let c = snapshot.commits(first);
                if c > 0 {
                    used = true;
                    lowest = lowest.min(s.factor);
                }
                never |= cold.last().is_some_and(|&l| snapshot.commits(l) == 0);
                w.cold.rest.push(Head { key: cold_key(c, s.factor), word: Word::User(first), state: i, typed: typed as u32, group: g, next: 1 });
            }
        };
        for i in self.states(node) {
            let s = &self.states[i as usize];
            if s.user == NONE {
                continue;
            }
            for &g in index.groups(s.user) {
                add(g, i, s, 0);
            }
            homes.push((s.user, i, 0));
            if kind == Kind::Predicted && s.depth >= PREDICT_FROM {
                let mut level = index.trie.children(s.user);
                while !level.is_empty() {
                    for n in level.clone() {
                        for &g in index.groups(n) {
                            add(g, i, s, s.depth);
                        }
                        homes.push((n, i, s.depth as u32));
                    }
                    level = index.trie.children(level.start).start..index.trie.children(level.end - 1).end;
                }
            }
        }
        if used && never {
            w.needs = f64::EPSILON * 2.0 / lowest;
        }
        for &(home, state, typed) in &homes {
            for &item in changes.at.get(&home).into_iter().flatten() {
                let v = db.with_changed(item, |c| c.value);
                if v.commits >= 0 {
                    w.warm.push(Warm::new(Word::Changed(item), state, typed, &v, self.reference, self.states[state as usize].factor));
                }
            }
        }
        w.range = homes.iter().fold((NONE, 0), |r, h| (r.0.min(h.0), r.1.max(h.0)));
        w.homes = homes;
        w
    }
}

/// Orders words that no longer decay: more commits first; those without any come last.
fn cold_key(commits: i32, factor: f64) -> f64 {
    if commits > 0 { commits as f64 * factor } else { factor * 1e-40 }
}
/// Paths in the order in which librime comes across them: by syllables, and the longer
/// spelling of the same syllable first.
pub(super) fn compare(a: &[(u32, u32)], b: &[(u32, u32)]) -> Ordering {
    a.iter().map(|s| (s.0, u32::MAX - s.1)).cmp(b.iter().map(|s| (s.0, u32::MAX - s.1)))
}
#[inline]
pub(super) fn sift(heap: &mut [Head], mut i: usize, before: impl Fn(&Head, &Head) -> bool) {
    loop {
        let l = 2 * i + 1;
        if l >= heap.len() {
            return;
        }
        let c = if l + 1 < heap.len() && before(&heap[l + 1], &heap[l]) { l + 1 } else { l };
        if !before(&heap[c], &heap[i]) {
            return;
        }
        heap.swap(i, c);
        i = c;
    }
}

/// Finds the children of `node` that `items` lead to.
#[inline]
fn follow(trie: &Trie, node: u32, items: &[Item], mut found: impl FnMut(usize, u32)) {
    if node == NONE {
        return;
    }
    if node == 0 || items.len() == 1 {
        for (k, i) in items.iter().enumerate() {
            found(k, trie.find(node, i.id));
        }
        return;
    }
    let r = trie.children(node);
    let labels = &trie.labels()[r.start as usize..r.end as usize];
    let (Some(first), Some(last), false) = (items.first(), items.last(), labels.is_empty()) else { return };
    let mut c = labels.partition_point(|&l| l < first.id);
    let mut k = 0;
    while c < labels.len() && k < items.len() && labels[c] <= last.id {
        match labels[c].cmp(&items[k].id) {
            Ordering::Less => c += 1,
            Ordering::Greater => k += 1,
            Ordering::Equal => {
                found(k, r.start + c as u32);
                c += 1;
                k += 1;
            }
        }
    }
}
