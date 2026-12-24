// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Finds sentences: the model writes, token by token, but only what the typed letters can stand
//! for. Many beginnings are followed at the same time; at each position of the input the best
//! ones are kept.
use crate::habits::{Habits, Place};
use crate::hash::TextHash;
use crate::pieces::{Pieces, Reading};
use crate::{LanguageModel, State};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edge {
    pub end: u32,
    pub syllable: u32,
    /// Added to the score: 0 or less.
    pub penalty: f32,
}
/// How the input can be read: which syllables lead from each position to which other one.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Edges {
    starts: Vec<u32>,
    list: Vec<Edge>,
}
impl Edges {
    pub fn clear(&mut self) {
        self.starts.clear();
        self.list.clear();
    }
    /// Adds the edges of the next position; the first one is 0.
    pub fn add_position(&mut self, edges: impl Iterator<Item = Edge>) {
        self.starts.push(self.list.len() as u32);
        self.list.extend(edges);
    }
    /// Can these syllables be read between two positions?
    fn lead(&self, from: u32, code: &[u32], to: u32) -> bool {
        let Some((&first, rest)) = code.split_first() else { return from == to };
        from < to && self.from(from as usize).iter().any(|e| e.syllable == first && self.lead(e.end, rest, to))
    }
    pub fn from(&self, position: usize) -> &[Edge] {
        let Some(&a) = self.starts.get(position) else { return &[] };
        let b = self.starts.get(position + 1).map_or(self.list.len(), |&b| b as usize);
        &self.list[a as usize..b]
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// How many beginnings are followed from each position.
    pub width: usize,
    /// Those that are so much worse than the best one are not.
    pub gap: f32,
    /// The model has to be ready at this moment.
    pub deadline: Option<Instant>,
    /// It is not run more often than that.
    pub runs: usize,
}
impl Default for Limits {
    fn default() -> Limits {
        Limits { width: 12, gap: 8.0, deadline: None, runs: usize::MAX }
    }
}

/// A text for the letters up to some position.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub text: String,
    pub code: Vec<u32>,
    pub score: f32,
}

pub(crate) const NONE: u32 = u32::MAX;
/// How many tokens at the end of a text may be a word that the user has chosen before.
const JOINED: usize = 3;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Hyp {
    pub score: f32,
    /// If the model has read it.
    pub state: Option<State>,
    pub hash: TextHash,
    pub parent: u32,
    pub token: u32,
    /// The reading of the token: a node of the pieces, or of those that join the context.
    pub node: u32,
    /// 0, or the number of the joint that has to come next.
    pub joins: u8,
    /// Up to which letter.
    pub end: u32,
    pub place: Place,
}
#[derive(Clone, Copy, Debug)]
struct Candidate {
    score: f32,
    hash: TextHash,
    parent: u32,
    token: u32,
    node: u32,
}

/// Tokens that begin with the end of the context (\"没关\" + \"系\"), by the reading of what follows it.
pub(crate) struct Joint {
    pub pieces: Pieces,
    /// The state before that part of the context, its text, and the logarithm of its probability.
    pub before: State,
    begin: TextHash,
    len: usize,
    pub known: f32,
}
/// Of a long input only so many letters at the end are searched again; what was found best for those
/// before them stays.
const RECENT: usize = 30;
/// So many tokens at the end of the context may become part of another one.
const TAIL: usize = 3;

#[derive(Default)]
pub struct Beam {
    /// States that somebody else needs. If the model has to forget something, they are kept if possible.
    pub others: Vec<State>,
    pub(crate) hashes: Vec<TextHash>,
    pub(crate) joints: Vec<Joint>,
    /// Tokens in the order of their texts.
    sorted: Vec<u32>,
    hyps: Vec<Hyp>,
    /// For each position, its part of `hyps`.
    cells: Vec<(u32, u32)>,
    pending: Vec<Vec<Candidate>>,
    /// The beginning of the best text of the last search.
    settled: Vec<Hyp>,
    fresh: Vec<(State, u32)>,
    states: Vec<State>,
    /// How often the model was run, and for how many tokens.
    pub runs: usize,
    pub tokens: usize,
}

impl Beam {
    /// To be called after the context has changed: a word may join the end of it.
    pub fn set_context(&mut self, model: &dyn LanguageModel, pieces: &Pieces) {
        self.joints.clear();
        self.cells.clear();
        self.settled.clear();
        if self.hashes.is_empty() {
            let n = model.num_tokens() as u32;
            self.hashes = (0..n).map(|t| TextHash::of(model.piece(t))).collect();
            self.sorted = (0..n).filter(|&t| !model.piece(t).is_empty()).collect();
            self.sorted.sort_by_key(|&t| model.piece(t));
        }
        let mut tail = Vec::new();
        model.context_tail(TAIL, &mut tail);
        let (mut begin, mut known) = (String::new(), 0.0);
        for &(before, token) in tail.iter().rev() {
            let text = model.piece(token);
            if text.is_empty() {
                break;
            }
            begin.insert_str(0, text);
            known += model.log_probs(before)[token as usize];
            let from = self.sorted.partition_point(|&t| model.piece(t) <= begin.as_str());
            let longer = self.sorted[from..].iter().take_while(|&&t| model.piece(t).starts_with(&begin)).count();
            let list = pieces.joining(&self.sorted[from..from + longer], begin.chars().count());
            if !list.is_empty() {
                self.joints.push(Joint { pieces: Pieces::new(list), before, begin: TextHash::of(&begin), len: begin.len(), known });
            }
        }
    }
    /// The model's opinion of a word that is one token together with the end of the context, if there is such a token.
    pub fn joined(&self, model: &dyn LanguageModel, word: TextHash, token: impl Fn(u64) -> Option<u32>) -> Option<f32> {
        let one = |j: &Joint| Some(model.log_probs(j.before)[token(j.begin.then(word).finish())? as usize] - j.known);
        self.joints.iter().filter_map(one).reduce(f32::max)
    }
    /// Finds the best texts for all positions up to `total`. False if there was no time for that.
    #[expect(clippy::too_many_arguments)]
    pub fn search(
        &mut self,
        model: &mut dyn LanguageModel,
        pieces: &Pieces,
        habits: Option<&Habits>,
        place: Place,
        edges: &Edges,
        total: usize,
        limits: Limits,
    ) -> bool {
        self.hyps.clear();
        self.cells.clear();
        self.runs = 0;
        self.tokens = 0;
        self.pending.iter_mut().for_each(|p| p.clear());
        self.pending.resize_with(self.pending.len().max(total + 1), Vec::new);
        let root = Hyp {
            score: 0.0,
            state: Some(model.context_state()),
            hash: TextHash::default(),
            parent: NONE,
            token: NONE,
            node: Pieces::ROOT,
            joins: 0,
            end: 0,
            place,
        };
        self.hyps.push(root);
        for (i, j) in self.joints.iter().enumerate() {
            self.hyps.push(Hyp { score: -j.known, state: Some(j.before), joins: i as u8 + 1, ..root });
        }
        self.cells.push((0, self.hyps.len() as u32));
        let start = self.resume(model, pieces, edges, total);
        for p in start..=total {
            if p > start {
                self.settle(p, model, habits, limits);
            }
            let (from, to) = self.cells[p];
            let out = edges.from(p);
            if p == total || out.is_empty() || from == to {
                continue;
            }
            if !self.read(from..to, model, limits) {
                return false;
            }
            // where do the letters lead from here?
            let joints = if p == 0 { std::mem::take(&mut self.joints) } else { Vec::new() };
            self.walk(model, pieces, edges, p, total, limits, from..to - joints.len() as u32);
            for (i, j) in (1..).zip(&joints) {
                self.walk(model, &j.pieces, edges, p, total, limits, i..i + 1);
            }
            if p == 0 {
                self.joints = joints;
            }
        }
        // what will not be searched again
        self.settled.clear();
        let mut at = self.cells[total].0;
        if total > RECENT && self.cells[total].1 > at {
            while self.hyps[at as usize].parent != NONE {
                let h = self.hyps[at as usize];
                if h.end as usize <= total - RECENT {
                    self.settled.push(h);
                }
                at = h.parent;
            }
            self.settled.reverse();
        }
        true
    }
    /// Begins a search where the last one has settled the matter, if the input still begins that way.
    /// Returns the position.
    fn resume(&mut self, model: &dyn LanguageModel, pieces: &Pieces, edges: &Edges, total: usize) -> usize {
        let roots = self.hyps.len();
        for i in 0..self.settled.len() {
            let mut h = self.settled[i];
            if h.end as usize + RECENT > total {
                break;
            }
            if i > 0 {
                h.parent = self.hyps.len() as u32 - 1;
            }
            let parent = self.hyps[h.parent as usize];
            h.state = parent.state.and_then(|s| model.child(s, h.token));
            let list = if parent.joins == 0 { pieces } else { &self.joints[parent.joins as usize - 1].pieces };
            let mut code = Vec::new();
            list.code(h.node, &mut code);
            if h.state.is_none() || !edges.lead(parent.end, &code, h.end) {
                self.hyps.truncate(roots);
                return 0;
            }
            self.hyps.push(h);
        }
        if self.hyps.len() == roots {
            return 0;
        }
        let last = self.hyps.len() as u32 - 1;
        let start = self.hyps[last as usize].end as usize;
        self.cells[0] = (0, 0);
        self.cells.resize(start, (0, 0));
        self.cells.push((last, last + 1));
        start
    }
    /// The states that the last search has used.
    pub fn states(&self) -> impl Iterator<Item = State> + '_ {
        self.hyps.iter().filter_map(|h| h.state)
    }
    /// Gets ready for more letters after the input of the last search.
    pub fn prepare(&mut self, model: &mut dyn LanguageModel) {
        if let Some(&(from, to)) = self.cells.last() {
            self.read(from..to, model, Limits::default());
        }
    }
    /// Lets the model read what is new; if there is not enough time for all of that, the best of it.
    /// False if there was no time at all.
    fn read(&mut self, hyps: std::ops::Range<u32>, model: &mut dyn LanguageModel, limits: Limits) -> bool {
        self.fresh.clear();
        for i in hyps.clone() {
            let h = self.hyps[i as usize];
            if h.state.is_none()
                && let Some(parent) = self.hyps[h.parent as usize].state
            {
                match model.child(parent, h.token) {
                    Some(s) => self.hyps[i as usize].state = Some(s),
                    None => self.fresh.push((parent, h.token)),
                }
            }
        }
        if self.fresh.is_empty() {
            return true;
        }
        self.fresh.truncate(limits.deadline.map_or(usize::MAX, |d| model.fits(d)));
        if self.fresh.is_empty() || self.runs >= limits.runs {
            return false;
        }
        self.states.clear();
        let mut done = model.extend(&self.fresh, &mut self.states);
        while !done {
            let others = std::mem::take(&mut self.others);
            self.make_room(hyps.start, &others, model);
            done = model.extend(&self.fresh, &mut self.states);
            if others.is_empty() && !done {
                return false; // too long for the model
            }
        }
        self.runs += 1;
        self.tokens += self.fresh.len();
        for i in hyps {
            let h = self.hyps[i as usize];
            if h.state.is_none()
                && let Some(parent) = self.hyps[h.parent as usize].state
            {
                self.hyps[i as usize].state = model.child(parent, h.token);
            }
        }
        true
    }
    /// Lets the model forget everything except what the search needs from the hypothesis `now` on.
    fn make_room(&mut self, now: u32, others: &[State], model: &mut dyn LanguageModel) {
        let at = self.hyps[now as usize].end;
        let mut needed = vec![false; self.hyps.len()];
        for c in self.pending.iter().skip(at as usize + 1).flatten() {
            needed[c.parent as usize] = true;
        }
        for i in 0..self.hyps.len() {
            let h = self.hyps[i];
            needed[i] |= h.end as usize + RECENT >= at as usize || h.parent == NONE;
            if h.end == at && h.parent != NONE {
                needed[h.parent as usize] = true;
            }
        }
        for (h, _) in self.hyps.iter_mut().zip(&needed).filter(|(_, needed)| !**needed) {
            h.state = None;
        }
        let used: Vec<State> = self.states().chain(others.iter().copied()).collect();
        model.make_room(&used);
    }
    #[expect(clippy::too_many_arguments)]
    fn walk(
        &mut self,
        model: &dyn LanguageModel,
        pieces: &Pieces,
        edges: &Edges,
        start: usize,
        total: usize,
        limits: Limits,
        parents: std::ops::Range<u32>,
    ) {
        let mut stack = vec![(start as u32, Pieces::ROOT, 0.0f32)];
        while let Some((at, node, penalty)) = stack.pop() {
            for e in edges.from(at as usize) {
                let Some(child) = pieces.child(node, e.syllable) else { continue };
                let penalty = penalty + e.penalty;
                let readings = pieces.readings(child);
                if !readings.is_empty() {
                    let to = &mut self.pending[e.end as usize];
                    for i in parents.clone() {
                        let h = &self.hyps[i as usize];
                        let Some(state) = h.state else { continue };
                        add(to, h, i, model.log_probs(state), readings, penalty, child, limits);
                    }
                }
                if (e.end as usize) < total && !pieces.is_leaf(child) {
                    stack.push((e.end, child, penalty));
                }
            }
        }
    }
    /// Chooses among what has arrived at a position.
    fn settle(&mut self, p: usize, model: &dyn LanguageModel, habits: Option<&Habits>, limits: Limits) {
        let mut list = std::mem::take(&mut self.pending[p]);
        let from = self.hyps.len() as u32;
        for c in &mut list {
            let text = self.hashes[c.token as usize];
            // of a token that joins the context only the rest is new
            c.hash = match self.hyps[c.parent as usize].joins {
                0 => self.hyps[c.parent as usize].hash.then(text),
                j => TextHash::of(self.rest(model, j, c.token)),
            };
            if let Some(h) = habits.filter(|h| !h.is_empty()) {
                c.score += self.bias(&self.hyps, model, h, c.token, c.parent);
            }
        }
        list.sort_unstable_by(|a, b| b.score.total_cmp(&a.score).then(a.token.cmp(&b.token)));
        let best = list.first().map_or(0.0, |c| c.score);
        for c in &list {
            if self.hyps.len() - from as usize >= limits.width || c.score < best - limits.gap {
                break;
            }
            if self.hyps[from as usize..].iter().any(|h| h.hash == c.hash) {
                continue;
            }
            let parent = self.hyps[c.parent as usize];
            let place = parent.place.then(self.rest(model, parent.joins, c.token));
            self.hyps.push(Hyp { score: c.score, state: None, hash: c.hash, parent: c.parent, token: c.token, node: c.node, joins: 0, end: p as u32, place });
        }
        self.cells.push((from, self.hyps.len() as u32));
        list.clear();
        self.pending[p] = list;
    }
    /// The text of a token without what the context has of it.
    pub(crate) fn rest<'m>(&self, model: &'m dyn LanguageModel, joins: u8, token: u32) -> &'m str {
        let len = if joins == 0 { 0 } else { self.joints[joins as usize - 1].len };
        model.piece(token).get(len..).unwrap_or("")
    }
    /// What the user's habits say about the words that end with a new token after `hyps[parent]`.
    pub(crate) fn bias(&self, hyps: &[Hyp], model: &dyn LanguageModel, habits: &Habits, mut token: u32, mut parent: u32) -> f32 {
        let mut sum = 0.0;
        let mut word = TextHash::default();
        for _ in 0..JOINED {
            let h = &hyps[parent as usize];
            let root = h.parent == NONE;
            let text = if h.joins != 0 { TextHash::of(self.rest(model, h.joins, token)) } else { self.hashes[token as usize] };
            word = text.then(word);
            sum += habits.bias(h.place, word.finish());
            if root {
                break;
            }
            (token, parent) = (h.token, h.parent);
        }
        sum
    }
    /// The best texts for the letters before a position, at most `count`.
    pub fn lines(&self, model: &dyn LanguageModel, pieces: &Pieces, position: usize, count: usize) -> Vec<Line> {
        let Some(&(from, to)) = self.cells.get(position).filter(|_| position > 0) else { return Vec::new() };
        (from..to).take(count).map(|i| self.line(&self.hyps, model, pieces, i)).collect()
    }
    /// The text that ends with `hyps[i]`.
    pub(crate) fn line(&self, hyps: &[Hyp], model: &dyn LanguageModel, pieces: &Pieces, i: u32) -> Line {
        let mut path = Vec::new();
        let mut at = i;
        while hyps[at as usize].parent != NONE {
            path.push(at);
            at = hyps[at as usize].parent;
        }
        let mut line = Line { text: String::new(), code: Vec::new(), score: hyps[i as usize].score };
        for &i in path.iter().rev() {
            let h = &hyps[i as usize];
            let parent = &hyps[h.parent as usize];
            line.text.push_str(self.rest(model, parent.joins, h.token));
            let pieces = if parent.joins == 0 { pieces } else { &self.joints[parent.joins as usize - 1].pieces };
            pieces.code(h.node, &mut line.code);
        }
        line
    }
}

/// Adds what `h` can go on with, and drops the worst ones now and then.
#[expect(clippy::too_many_arguments)]
fn add(to: &mut Vec<Candidate>, h: &Hyp, i: u32, row: &[f32], readings: &[Reading], penalty: f32, node: u32, limits: Limits) {
    let room = limits.width * 8;
    for r in readings {
        let score = h.score + row[r.token as usize] + r.share + penalty;
        to.push(Candidate { score, hash: TextHash::default(), parent: i, token: r.token, node });
    }
    if to.len() > 2 * room {
        to.select_nth_unstable_by(room, |a, b| b.score.total_cmp(&a.score));
        to.truncate(room);
    }
}
