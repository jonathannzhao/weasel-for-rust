// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! The syllable graph (algo/syllabifier), brought up to date letter by letter.
//!
//! A *vertex* is a position that some path of spellings reaches from the start; an *edge* is a
//! spelling between two vertices and stands for one or more syllables. Everything is filed under
//! the position where it ENDS, so one more letter only adds things and BackSpace only drops them.
//!
//! The best path to the farthest vertex decides which spellings are allowed: if it needs no
//! abbreviation, abbreviations are disregarded everywhere. That gives three *modes*.
//!
//! If wrong letters are to be corrected, everything is made anew for each input. A path that needs a correction is the
//! worst of all, so corrections alone never rule out anything.
use super::ScriptOptions;
use crate::algebra::SpellingType;
use crate::corrector;
use crate::prism::{self, Prism};
use smallvec::SmallVec;
use std::rc::Rc;

const COMPLETION_PENALTY: f64 = -2.995732273553991; // log(0.05)
const EXPAND_LIMIT: usize = 512;

pub(super) const NORMAL: u8 = SpellingType::Normal as u8;
pub(super) const FUZZY: u8 = SpellingType::Fuzzy as u8;
pub(super) const ABBREVIATION: u8 = SpellingType::Abbreviation as u8;
const COMPLETION: u8 = SpellingType::Completion as u8;
const INVALID: u8 = SpellingType::Invalid as u8;
const NO_VERTEX: u8 = 0xff;

/// Worst type of path allowed in each mode.
pub(super) const WORST: [u8; 3] = [FUZZY, ABBREVIATION, INVALID];
pub(super) type Mode = usize;

/// One reading of a spelling.
#[derive(Clone, Copy, Debug)]
pub(super) struct Item {
    pub id: u32,
    pub ty: u8,
    pub correction: bool,
    pub credibility: f64,
    /// exp(credibility)
    pub factor: f64,
}
type Range = (u32, u32);

#[derive(Clone, Copy, Debug, Default)]
struct Spell {
    /// Readings allowed in the first mode, and in the others.
    items: [Range; 2],
    normal: Range,
    /// Best type among readings that are not corrections.
    best: u8,
    corrections: bool,
    /// Lengths of proper prefixes that are spellings of a common syllable, one bit each.
    shares: [u32; 2],
}

/// The prism with the readings laid out for each mode.
pub(super) struct Spellings {
    pub prism: Rc<Prism>,
    spells: Vec<Spell>,
    items: Vec<Item>,
    /// Longest spelling of each syllable.
    pub longest: Vec<u8>,
}
impl Spellings {
    pub fn new(prism: Rc<Prism>, num_syllables: usize) -> Spellings {
        let p = &prism;
        let (mut spells, mut items) = (Vec::with_capacity(p.num_spellings()), Vec::new());
        for s in 0..p.num_spellings() as u32 {
            let all: Vec<Item> = p
                .syllables(s)
                .iter()
                .enumerate()
                .map(|(i, &id)| {
                    let q = p.props(s, i);
                    Item { id, ty: q.ty as u8, correction: q.is_correction, credibility: q.credibility, factor: q.credibility.exp() }
                })
                .collect();
            let mut add = |f: &dyn Fn(&&Item) -> bool| {
                let from = items.len() as u32;
                items.extend(all.iter().filter(f).copied());
                (from, items.len() as u32)
            };
            spells.push(Spell {
                items: [add(&|i| i.ty <= FUZZY || i.correction), add(&|_| true)],
                normal: add(&|i| i.ty == NORMAL),
                best: all.iter().filter(|i| !i.correction).map(|i| i.ty).min().unwrap_or(INVALID),
                corrections: all.iter().any(|i| i.correction),
                shares: [0; 2],
            });
        }
        let mut s = Spellings { spells, items, longest: vec![0; num_syllables], prism };
        s.walk();
        s
    }
    fn get(&self, r: Range) -> &[Item] {
        &self.items[r.0 as usize..r.1 as usize]
    }
    /// Walks the prism once to relate each spelling to the shorter ones it begins with.
    fn walk(&mut self) {
        let mut stack: Vec<(u32, u32, Vec<(u32, u32)>)> = vec![(0, 0, Vec::new())];
        while let Some((node, len, mut before)) = stack.pop() {
            let v = self.prism.value(node);
            if v != prism::NONE && len > 0 {
                let mut shares = [0u32; 2];
                for &(short, l) in &before {
                    for (k, share) in shares.iter_mut().enumerate() {
                        let long = self.get(self.spells[v as usize].items[k]);
                        if l < 32 && self.get(self.spells[short as usize].items[k]).iter().any(|i| contains(long, i.id).is_some()) {
                            *share |= 1 << l;
                        }
                    }
                }
                self.spells[v as usize].shares = shares;
                before.push((v, len));
                for &id in self.prism.syllables(v) {
                    if let Some(l) = self.longest.get_mut(id as usize) {
                        *l = (*l).max(len.min(255) as u8);
                    }
                }
            }
            for b in 0..=255u8 {
                let n = self.prism.step(node, b);
                if n != prism::NONE {
                    stack.push((n, len + 1, before.clone()));
                }
            }
        }
    }
}

pub(super) fn contains(items: &[Item], id: u32) -> Option<&Item> {
    if let [i] = items {
        return (i.id == id).then_some(i);
    }
    items.binary_search_by_key(&id, |i| i.id).ok().map(|i| &items[i])
}

/// Where the readings of an edge are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Readings {
    Spelling(u32),
    /// Normal spellings only.
    Strict(u32),
    /// The list made for completing this input.
    Own,
    /// Several spellings, or one that was typed with wrong letters: see `Graph::mix`.
    Mixed(u32),
}
#[derive(Clone, Copy, Debug)]
pub(super) struct Edge {
    pub from: u32,
    pub readings: Readings,
}

/// What is known about a position.
#[derive(Clone, Debug, Default)]
pub(super) struct Position {
    /// Type of the best path that ends here, or NO_VERTEX.
    vertex: u8,
    pub edges: SmallVec<[Edge; 4]>,
    /// Spellings that are still being matched here: (start vertex, prism node).
    cursors: SmallVec<[(u32, u32); 6]>,
    /// Delimiters follow, so spellings do not end here but after them.
    absorbed: bool,
    /// Shortest end whose words depend on whether this position is on a complete path.
    affects: [u32; 2],
    corrections: bool,
}

pub(super) struct Graph {
    pub spellings: Rc<Spellings>,
    options: Rc<ScriptOptions>,
    /// Try the keys beside those that were typed as well.
    corrects: bool,
    /// Longest edge seen, in letters.
    pub reach: usize,
    pub input: Vec<u8>,
    pub positions: Vec<Position>,
    /// Edges by start: (end, readings), shorter first.
    pub outs: Vec<SmallVec<[(u32, Readings); 4]>>,
    own: Vec<Item>,
    /// For `Readings::Mixed`.
    mixed: Vec<Spell>,
    mixed_items: Vec<Item>,
    /// Number of delimiters at the beginning, and altogether.
    leading: u32,
    pub delimiters: usize,
    /// The last position was filled by completing an unfinished syllable.
    pub completed: bool,
    empty_completion: bool,
    pub farthest: usize,
    pub mode: Mode,
    /// Is the position on a path to the farthest vertex? For each mode.
    good: [Vec<bool>; 3],
    /// What ends at positions up to this one is as it was before the last change of the input.
    pub kept: usize,
    /// For each mode: conclusions about words that end here or later are void even so, because
    /// other readings of the same letters have come or gone (see `affects`).
    pub void: [usize; 3],
}

impl Graph {
    pub fn new(spellings: Rc<Spellings>, options: Rc<ScriptOptions>, corrects: bool) -> Graph {
        let mut g = Graph {
            spellings,
            options,
            corrects,
            reach: 1,
            input: Vec::new(),
            positions: Vec::new(),
            outs: Vec::new(),
            own: Vec::new(),
            mixed: Vec::new(),
            mixed_items: Vec::new(),
            leading: 0,
            delimiters: 0,
            completed: false,
            empty_completion: false,
            farthest: 0,
            mode: 0,
            good: Default::default(),
            kept: 0,
            void: [0; 3],
        };
        g.clear();
        g
    }
    pub fn clear(&mut self) {
        self.input.clear();
        self.positions.clear();
        self.positions.push(Position { vertex: NORMAL, affects: [u32::MAX; 2], ..Default::default() });
        self.outs.clear();
        self.outs.push(SmallVec::new());
        self.mixed.clear();
        self.mixed_items.clear();
        self.leading = 0;
        self.delimiters = 0;
        self.completed = false;
        self.empty_completion = false;
        self.farthest = 0;
        self.good.iter_mut().for_each(|g| g.clear());
        self.kept = 0;
        self.void = [0; 3];
    }
    fn is_delimiter(&self, b: u8) -> bool {
        self.options.delimiters.as_bytes().contains(&b)
    }
    /// Can edges be found letter by letter? The first two options make them depend on what follows; corrections do not,
    /// but few people want them, and it is fast enough without.
    fn incremental(&self) -> bool {
        !self.options.strict_spelling && self.options.canonicalizer.is_none() && !self.corrects
    }
    pub fn is_strict(&self) -> bool {
        self.options.strict_spelling
    }
    #[inline]
    pub fn is_vertex(&self, at: usize, mode: Mode) -> bool {
        let p = &self.positions[at];
        !p.absorbed && p.vertex <= WORST[mode]
    }
    /// To be called before positions are dropped.
    fn keep(&mut self, len: usize) {
        self.kept = self.kept.min(len);
        for (m, good) in self.good.iter_mut().enumerate() {
            for i in (len + 1..good.len()).filter(|&i| good[i]) {
                self.void[m] = self.void[m].min(self.positions[i].affects[m.min(1)] as usize);
            }
            good.truncate(len + 1);
        }
    }
    fn drop_edges_after(&mut self, len: usize) {
        for o in &mut self.outs {
            while o.last().is_some_and(|e| e.0 as usize > len) {
                o.pop();
            }
        }
    }
    /// Forgets everything after the first `len` letters.
    fn truncate(&mut self, len: usize) {
        self.delimiters -= self.input[len..].iter().filter(|&&b| self.is_delimiter(b)).count();
        self.keep(len);
        self.input.truncate(len);
        self.positions.truncate(len + 1);
        self.outs.truncate(len + 1);
        self.drop_edges_after(len);
        self.leading = self.leading.min(len as u32);
        self.completed = false;
        self.empty_completion = false;
        if self.positions[len].absorbed {
            // the delimiter is gone: spellings end here again
            self.keep(len - 1);
            self.positions[len].absorbed = false;
            for e in self.positions[len].edges.clone() {
                self.outs[e.from as usize].push((len as u32, e.readings));
            }
        }
        self.farthest = (0..=len).rev().find(|&i| self.positions[i].vertex != NO_VERTEX && !self.positions[i].absorbed).unwrap_or(0);
    }
    pub fn readings(&self, r: Readings, mode: Mode) -> &[Item] {
        let range = match r {
            Readings::Spelling(s) => self.spellings.spells[s as usize].items[mode.min(1)],
            Readings::Strict(s) => self.spellings.spells[s as usize].normal,
            _ => return self.made(r, mode),
        };
        self.spellings.get(range)
    }
    /// The same for those that were made for this input.
    fn made(&self, r: Readings, mode: Mode) -> &[Item] {
        let Readings::Mixed(i) = r else { return &self.own };
        let range = self.mixed[i as usize].items[mode.min(1)];
        &self.mixed_items[range.0 as usize..range.1 as usize]
    }
    /// Best type of an edge, corrections aside.
    pub fn best(&self, r: Readings) -> u8 {
        match r {
            Readings::Spelling(s) => self.spellings.spells[s as usize].best,
            Readings::Mixed(i) => self.mixed[i as usize].best,
            _ => self.readings(r, 1).iter().filter(|i| !i.correction).map(|i| i.ty).min().unwrap_or(INVALID),
        }
    }
    fn add_edge(&mut self, from: u32, end: u32, readings: Readings) {
        self.reach = self.reach.max((end - from) as usize);
        let corrections = match readings {
            Readings::Spelling(s) => self.spellings.spells[s as usize].corrections,
            _ => self.readings(readings, 1).iter().any(|i| i.correction),
        };
        let ty = self.best(readings).max(self.positions[from as usize].vertex);
        self.outs[from as usize].push((end, readings));
        let p = &mut self.positions[end as usize];
        p.vertex = if p.vertex == NO_VERTEX { ty } else { p.vertex.min(ty) };
        p.edges.push(Edge { from, readings });
        p.corrections |= corrections;
    }
    fn new_position(&mut self) {
        self.positions.push(Position { vertex: NO_VERTEX, affects: [u32::MAX; 2], ..Default::default() });
        self.outs.push(SmallVec::new());
    }
    /// Adds one letter.
    fn push(&mut self, b: u8) {
        let at = self.input.len();
        self.input.push(b);
        if self.is_delimiter(b) {
            self.delimiters += 1;
            if at as u32 == self.leading {
                self.leading += 1;
                self.new_position();
                return;
            }
            let ends_here = self.positions[at].vertex != NO_VERTEX;
            if ends_here {
                // spellings that ended here take the delimiter with them
                self.keep(at - 1);
                self.drop_edges_after(at - 1);
                self.positions[at].absorbed = true;
            }
            self.new_position();
            if ends_here {
                for e in self.positions[at].edges.clone() {
                    self.add_edge(e.from, at as u32 + 1, e.readings);
                }
                self.positions[at + 1].affects = self.positions[at].affects;
                self.farthest = at + 1;
            }
            return;
        }
        self.new_position();
        let end = at as u32 + 1;
        let spellings = self.spellings.clone();
        let before = std::mem::take(&mut self.positions[at].cursors);
        let start = if at as u32 == self.leading { Some(0) } else { (self.positions[at].vertex != NO_VERTEX).then_some(at as u32) };
        let mut cursors: SmallVec<[(u32, u32); 6]> = SmallVec::new();
        for (from, node) in before.iter().copied().chain(start.map(|s| (s, 0))) {
            let node = spellings.prism.step(node, b);
            if node == prism::NONE {
                continue;
            }
            cursors.push((from, node));
            let v = spellings.prism.value(node);
            if v == prism::NONE {
                continue;
            }
            self.add_edge(from, end, Readings::Spelling(v));
            let begin = if from == 0 { self.leading } else { from };
            let shares = spellings.spells[v as usize].shares;
            let p = &mut self.positions[end as usize];
            for (a, s) in p.affects.iter_mut().zip(shares).filter(|x| x.1 != 0) {
                *a = (*a).min(begin + s.trailing_zeros());
            }
        }
        self.positions[at].cursors = before;
        self.positions[end as usize].cursors = cursors;
        if self.positions[end as usize].vertex != NO_VERTEX {
            self.farthest = end as usize;
        }
    }
    /// The straightforward way: from each vertex, find all spellings. For options under which
    /// the reading of a letter depends on what comes after it, and for corrections.
    fn rebuild(&mut self, input: &[u8]) {
        self.clear();
        self.input.extend_from_slice(input);
        for &b in input {
            self.new_position();
            self.delimiters += self.is_delimiter(b) as usize;
        }
        let (n, spellings, options) = (input.len(), self.spellings.clone(), self.options.clone());
        for at in 0..n {
            if self.positions[at].vertex == NO_VERTEX {
                continue;
            }
            self.farthest = at;
            let begin = at + input[at..].iter().take_while(|&&b| self.is_delimiter(b)).count();
            let mut matches: SmallVec<[(u32, usize); 8]> = SmallVec::new();
            let rest = std::str::from_utf8(&input[begin..]).unwrap_or("");
            if let Some(c) = &options.canonicalizer {
                for len in 1..=rest.len().min(spellings.prism.max_key_length()) {
                    let Some(part) = rest.get(..len) else { continue };
                    let key = c.apply(part);
                    if let Some(s) = spellings.prism.find(key.as_deref().unwrap_or(part)) {
                        matches.push((s, len));
                    }
                }
            } else {
                let mut node = 0;
                for (i, b) in rest.bytes().enumerate() {
                    node = spellings.prism.step(node, b);
                    if node == prism::NONE {
                        break;
                    }
                    if spellings.prism.value(node) != prism::NONE {
                        matches.push((spellings.prism.value(node), i + 1));
                    }
                }
            }
            if self.corrects {
                self.add_corrected(at, begin, &matches);
                continue;
            }
            for (s, len) in matches {
                let mut end = begin + len;
                while end < n && self.is_delimiter(input[end]) {
                    // what is read from the letters before a delimiter is true all the same
                    self.positions[end].edges.push(Edge { from: at as u32, readings: Readings::Spelling(s) });
                    self.positions[end].absorbed = true;
                    end += 1;
                }
                let whole = options.strict_spelling && at == 0 && end == n;
                let r = if whole { Readings::Strict(s) } else { Readings::Spelling(s) };
                if !self.readings(r, 1).is_empty() {
                    self.add_edge(at as u32, end as u32, r);
                }
            }
        }
        if n > 0 && self.positions[n].vertex != NO_VERTEX {
            self.farthest = n;
        }
        for p in &mut self.positions {
            p.affects = [0; 2]; // no conclusions are kept from one input to the next
        }
    }
    /// Adds the edges from a vertex if keys beside the right ones may have been hit. `exact` are the spellings without
    /// such a mistake: numbers and lengths.
    fn add_corrected(&mut self, at: usize, begin: usize, exact: &[(u32, usize)]) {
        let (n, spellings) = (self.input.len(), self.spellings.clone());
        // where it ends, which spelling, is it corrected
        let mut matches: SmallVec<[(usize, u32, bool); 32]> = SmallVec::new();
        let mut add = |s: u32, len: usize, corrected: bool| {
            let mut end = begin + len;
            matches.push((end, s, corrected));
            while end < n && self.is_delimiter(self.input[end]) {
                end += 1;
                matches.push((end, s, corrected));
            }
        };
        exact.iter().for_each(|&(s, len)| add(s, len, false));
        // sic: a delimiter counts as a letter here, it is beside the semicolon
        corrector::search(&spellings.prism, &self.input[begin..], |s, len| {
            // sic: one syllable that is spelled like this as a whole is enough to let in all others, abbreviated or not
            if !exact.contains(&(s, len)) && spellings.get(spellings.spells[s as usize].normal).iter().any(|i| !i.correction) {
                add(s, len, !exact.iter().any(|e| e.0 == s));
            }
        });
        matches.sort_by_key(|m| m.0); // stable: the exact ones stay in front
        for same in matches.chunk_by(|a, b| a.0 == b.0) {
            let end = same[0].0;
            let whole = self.options.strict_spelling && at == 0 && end == n;
            let r = match same {
                [(_, s, false)] if whole => Readings::Strict(*s),
                [(_, s, false)] => Readings::Spelling(*s),
                _ => self.mix(same, whole),
            };
            if self.readings(r, 1).is_empty() {
                continue;
            }
            if end < n && self.is_delimiter(self.input[end]) {
                // as in `rebuild`
                self.positions[end].edges.push(Edge { from: at as u32, readings: r });
                self.positions[end].absorbed = true;
            } else {
                self.add_edge(at as u32, end as u32, r);
            }
        }
    }
    /// Makes one list of the readings of spellings that end at the same place. A syllable that several of them stand
    /// for gets the penalty of the first one, and is a correction if that is one, but it has the best type of all.
    fn mix(&mut self, spellings: &[(usize, u32, bool)], strict: bool) -> Readings {
        let (all, factor) = (self.spellings.clone(), corrector::CREDIBILITY.exp());
        let mut best = INVALID;
        let mut list: SmallVec<[Item; 64]> = SmallVec::new();
        for &(_, s, corrected) in spellings {
            for &i in all.get(all.spells[s as usize].items[1]).iter().filter(|i| !strict || i.ty == NORMAL) {
                if corrected {
                    list.push(Item { correction: true, credibility: corrector::CREDIBILITY, factor, ..i });
                } else {
                    // the types of corrections do not make the path any better
                    best = if i.correction { best } else { best.min(i.ty) };
                    list.push(i);
                }
            }
        }
        list.sort_by_key(|i| i.id); // stable
        list.dedup_by(|i, first| {
            let same = i.id == first.id;
            first.ty = if same { first.ty.min(i.ty) } else { first.ty };
            same
        });
        let from = self.mixed_items.len() as u32;
        self.mixed_items.extend(list.iter().filter(|i| i.ty <= FUZZY || i.correction).copied());
        let first = (from, self.mixed_items.len() as u32);
        self.mixed_items.extend_from_slice(&list);
        let any = (first.1, self.mixed_items.len() as u32);
        self.mixed.push(Spell { items: [first, any], best, ..Default::default() });
        Readings::Mixed(self.mixed.len() as u32 - 1)
    }
    /// Sets the input and finds out which vertices and edges count.
    pub fn set_input(&mut self, input: &[u8]) {
        self.kept = self.input.len();
        self.void = [usize::MAX; 3];
        if self.incremental() {
            let mut keep = self.input.iter().zip(input).take_while(|(a, b)| a == b).count();
            if self.completed || self.empty_completion {
                keep = keep.min(self.input.len() - 1);
            }
            if keep < self.input.len() {
                self.truncate(keep);
            }
            for &b in &input[keep..] {
                self.push(b);
            }
        } else {
            self.rebuild(input);
        }
        let ty = self.positions[self.farthest].vertex;
        self.mode = if ty <= FUZZY { 0 } else { (ty > ABBREVIATION) as usize + 1 };
        self.complete();
        self.find_good();
    }
    /// If the input ends with the beginning of a syllable, supposes that it will be one.
    fn complete(&mut self) {
        let n = self.input.len();
        if !self.options.enable_completion || self.farthest >= n {
            return;
        }
        let Ok(rest) = std::str::from_utf8(&self.input[self.farthest..]) else { return };
        let keys = self.spellings.prism.expand(rest, EXPAND_LIMIT);
        if keys.is_empty() {
            return;
        }
        let mut list: Vec<Item> = Vec::new();
        for m in &keys {
            for i in self.spellings.get(self.spellings.spells[m.spelling as usize].items[1]) {
                if i.ty < ABBREVIATION && !list.iter().any(|x| x.id == i.id) {
                    let credibility = i.credibility + COMPLETION_PENALTY;
                    list.push(Item { ty: COMPLETION, credibility, factor: credibility.exp(), ..*i });
                }
            }
        }
        if list.is_empty() {
            self.empty_completion = true;
            return;
        }
        list.sort_unstable_by_key(|i| i.id);
        self.own = list;
        let from = self.farthest as u32;
        self.keep(n - 1); // nothing ended here so far
        self.add_edge(from, n as u32, Readings::Own);
        self.positions[n].vertex = self.positions[from as usize].vertex;
        self.completed = true;
    }
    /// Marks the vertices from which the farthest one can be reached in the present mode.
    /// Going backwards, it stops as soon as nothing changes any more.
    fn find_good(&mut self) {
        let (mode, n, last) = (self.mode, self.input.len(), self.farthest);
        let mut good = std::mem::take(&mut self.good[mode]);
        let known = good.len();
        good.resize(n + 1, false);
        let mut void = self.void[mode];
        let mut unchanged = 0;
        for i in (0..=n).rev() {
            let now = if i > last {
                self.completed && i == n
            } else if i == last {
                true
            } else {
                self.is_vertex(i, mode)
                    && self.outs[i].iter().any(|o| good[o.0 as usize] && (o.0 as usize) <= last && !self.readings(o.1, mode).is_empty())
            };
            if i >= known || good[i] != now {
                void = void.min(i).min(self.positions[i].affects[mode.min(1)] as usize);
                unchanged = 0;
            } else {
                unchanged += 1;
            }
            good[i] = now;
            if unchanged > self.reach && i < last {
                break;
            }
        }
        self.good[mode] = good;
        self.void[mode] = void;
    }

    /// The positions that will be on a path if an abbreviated syllable follows the input: then
    /// abbreviations count everywhere, and nothing is completed. Empty if nothing can follow.
    pub fn good_ahead(&self) -> Vec<bool> {
        let last = self.farthest;
        if last == 0 || last < self.input.len() || !self.is_vertex(last, 1) {
            return Vec::new();
        }
        let mut good = vec![false; last + 1];
        good[last] = true;
        for i in (0..last).rev() {
            good[i] = self.is_vertex(i, 1) && self.outs[i].iter().any(|o| good[o.0 as usize] && !self.readings(o.1, 1).is_empty());
        }
        good
    }
    #[inline]
    pub fn good(&self, at: usize) -> bool {
        self.good[self.mode][at]
    }
    /// Length of the input that could be interpreted.
    #[inline]
    pub fn interpreted(&self) -> usize {
        if self.completed { self.input.len() } else { self.farthest }
    }
    /// Can it be read the way people type: whole syllables, and after them the first letters of others, or one that is
    /// not finished? Not if something abbreviated stands before a whole syllable.
    pub fn is_regular(&self) -> bool {
        let n = self.input.len();
        // from where only first letters lead to the end
        let mut initials = vec![false; n + 1];
        initials[n] = true;
        for i in (0..n).rev() {
            initials[i] = self.outs[i].iter().any(|o| initials[o.0 as usize] && self.best(o.1) == ABBREVIATION);
        }
        let begins = |i: usize| {
            let node = self.input[i..].iter().try_fold(0, |node, &b| Some(self.spellings.prism.step(node, b)).filter(|&n| n != prism::NONE));
            node.is_some()
        };
        (0..=n).rev().any(|i| self.positions[i].vertex <= FUZZY && !self.positions[i].absorbed && (initials[i] || begins(i)))
    }
    /// Number of positions where a syllable may begin.
    pub fn joints(&self) -> usize {
        self.good[self.mode][..self.farthest].iter().filter(|g| **g).count() + (self.completed || self.empty_completion) as usize
    }
    /// Is any corrected spelling possible before `end`? Cheap.
    pub fn has_corrections(&self, end: usize) -> bool {
        self.positions[1..=end].iter().any(|p| p.corrections)
    }
    /// Can `id` be read from `at` over a stretch longer than up to `end`?
    pub fn is_superseded(&self, id: u32, at: usize, end: usize) -> bool {
        self.outs[at]
            .iter()
            .rev()
            .take_while(|o| o.0 as usize > end)
            .any(|o| self.good(o.0 as usize) && contains(self.readings(o.1, self.mode), id).is_some())
    }
    /// How librime follows a long word from its fourth syllable on: `code` are the syllables, `at`
    /// is where they begin. Returns how many of them there are in the input, and where the last
    /// one ends. Of several ways the one that gets farthest counts; of those, the first one, with
    /// long spellings tried before short ones.
    pub fn follow(&self, code: &[u32], at: usize, predict: bool) -> Option<(usize, usize)> {
        let Some((&id, rest)) = code.split_first() else { return Some((0, at)) };
        if at >= self.interpreted() {
            return predict.then_some((0, at));
        }
        let mut best: Option<(usize, usize)> = None;
        for o in self.outs[at].iter().rev() {
            if self.good(o.0 as usize)
                && contains(self.readings(o.1, self.mode), id).is_some()
                && let Some((n, end)) = self.follow(rest, o.0 as usize, predict)
                && best.is_none_or(|b| end > b.1)
            {
                best = Some((n + 1, end));
            }
        }
        best
    }
    /// Where each syllable of `code` ends if it is to fill the input from 0 to `end`, longer
    /// spellings preferred.
    pub fn syllabify(&self, code: &[i32], end: usize) -> Option<SmallVec<[u32; 8]>> {
        let mut ends = SmallVec::new();
        self.syllabify_from(code, 0, end, &mut ends).then_some(ends)
    }
    fn syllabify_from(&self, code: &[i32], at: usize, end: usize, ends: &mut SmallVec<[u32; 8]>) -> bool {
        let Some((&id, rest)) = code.split_first() else { return at == end };
        if at >= self.outs.len() || !self.good(at) {
            return false;
        }
        for o in self.outs[at].iter().rev() {
            if o.0 as usize > end || !self.good(o.0 as usize) || contains(self.readings(o.1, self.mode), id as u32).is_none() {
                continue;
            }
            ends.push(o.0);
            if self.syllabify_from(rest, o.0 as usize, end, ends) {
                return true;
            }
            ends.pop();
        }
        false
    }
    /// Does reading the input as `code` involve a correction of the spelling?
    pub fn is_correction(&self, code: &[i32], end: usize) -> bool {
        let Some(ends) = self.syllabify(code, end) else { return false };
        let mut at = 0u32;
        for (&id, &e) in code.iter().zip(&ends) {
            let edge = self.outs[at as usize].iter().find(|o| o.0 == e);
            if edge.is_some_and(|o| contains(self.readings(o.1, self.mode), id as u32).is_some_and(|i| i.correction)) {
                return true;
            }
            at = e;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::algebra::{Projection, Script};

    /// Of syllables in alphabetical order.
    fn graph(syllables: &[&str], rules: &[&str], strict_spelling: bool, corrects: bool) -> Graph {
        let mut s = Script::from_syllables(syllables.iter().copied());
        Projection::load(rules.iter().copied()).unwrap().apply_script(&mut s);
        let prism = Prism::from_bytes(&Prism::build(&s, [1, 2])).unwrap();
        let (delimiters, exclude) = (" '".into(), Default::default());
        let options = ScriptOptions { delimiters, enable_completion: true, strict_spelling, canonicalizer: None, exclude };
        Graph::new(Rc::new(Spellings::new(Rc::new(prism), syllables.len())), Rc::new(options), corrects)
    }
    /// What can be read from one position to another: syllable, type, is it corrected.
    fn read(g: &Graph, from: usize, to: usize) -> Vec<(u32, u8, bool)> {
        let edges = g.outs[from].iter().filter(|o| o.0 as usize == to && g.good(from) && g.good(to));
        edges.flat_map(|o| g.readings(o.1, g.mode)).map(|i| (i.id, i.ty, i.correction)).collect()
    }
    const ABBREVIATE: &str = "abbrev/^([a-z]).+$/$1/";

    #[test]
    fn corrections_are_additions() {
        let names = ["a", "an", "sa", "si"];
        let mut g = graph(&names, &[ABBREVIATE], false, false);
        g.set_input(b"s");
        assert_eq!((read(&g, 0, 1), g.has_corrections(1)), (vec![(2, ABBREVIATION, false), (3, ABBREVIATION, false)], false));
        // "a" is beside "s" and a syllable as it is, so it is tried; and then it may be the beginning of "an" as well
        let mut g = graph(&names, &[ABBREVIATE], false, true);
        g.set_input(b"s");
        let all = vec![(0, NORMAL, true), (1, ABBREVIATION, true), (2, ABBREVIATION, false), (3, ABBREVIATION, false)];
        assert_eq!((read(&g, 0, 1), g.mode), (all.clone(), 1));
        assert!(g.has_corrections(1) && g.is_correction(&[0], 1) && !g.is_correction(&[2], 1));
        // "sb" was meant to be "an"; nothing but a correction leads to the end, so everything is allowed
        g.set_input(b"sasb");
        assert_eq!((read(&g, 0, 2), read(&g, 2, 4), g.mode), (vec![(2, NORMAL, false)], vec![(1, NORMAL, true)], 2));
        assert_eq!(read(&g, 0, 1), all);
        // whole syllables lead to the end: no abbreviations, and what follows a correction only is gone with them
        g.set_input(b"sasa");
        assert_eq!((read(&g, 0, 1), read(&g, 2, 4), g.mode), (vec![], vec![(2, NORMAL, false)], 0));
        g.set_input(b"");
        assert_eq!((g.outs.len(), g.interpreted(), g.mixed.len() + g.mixed_items.len()), (1, 0, 0));
        // but where a whole syllable ends as well, corrections stay, the abbreviated ones too
        let mut g = graph(&["a", "an", "s", "sa"], &[ABBREVIATE], false, true);
        g.set_input(b"s");
        assert_eq!((read(&g, 0, 1), g.mode), (vec![(0, NORMAL, true), (1, ABBREVIATION, true), (2, NORMAL, false)], 0));
    }
    #[test]
    fn the_first_spelling_decides_and_the_best_type_counts() {
        // "d" stands for "da", and so does "s" beside it, as a whole
        let mut g = graph(&["da"], &["derive/^da$/s/", ABBREVIATE], false, true);
        g.set_input(b"d");
        assert_eq!((read(&g, 0, 1), g.positions[1].vertex, g.mode), (vec![(0, NORMAL, false)], ABBREVIATION, 1));
        g.set_input(b"f");
        // "f" is nothing itself; "d" beside it is only an abbreviation, which is not tried
        assert_eq!(g.interpreted(), 0);
        g.set_input(b"a");
        assert_eq!((read(&g, 0, 1), g.positions[1].vertex, g.mode), (vec![(0, NORMAL, true)], INVALID, 2));
        assert_eq!(g.readings(g.outs[0][0].1, 0)[0].credibility, corrector::CREDIBILITY);
        // abbreviated for all of the input: only the correction is left
        let mut g = graph(&["da"], &["derive/^da$/s/", ABBREVIATE], true, true);
        g.set_input(b"d");
        assert_eq!((read(&g, 0, 1), g.mode), (vec![(0, NORMAL, true)], 2));
    }
    #[test]
    fn a_delimiter_may_be_a_wrong_letter() {
        let mut g = graph(&["a", "x;", "xa"], &[ABBREVIATE], false, true);
        g.set_input(b"x'a");
        // "x" with the delimiter after it, and "x;"
        assert_eq!(read(&g, 0, 2), [(1, NORMAL, false), (2, ABBREVIATION, false)]);
        assert_eq!((read(&g, 0, 1), read(&g, 2, 3), g.interpreted()), (vec![], vec![(0, NORMAL, false)], 3));
        g.set_input(b"x''a");
        assert_eq!((read(&g, 0, 3), read(&g, 0, 2)), (vec![(1, NORMAL, false), (2, ABBREVIATION, false)], vec![]));
    }
}
