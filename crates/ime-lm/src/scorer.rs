// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! One session: the text before the cursor, everything computed for it, and a pool of hypotheses that continue it.

use std::ops::Range;
use std::sync::Arc;
use std::time::Instant;

use crate::model::{Config, Memory, Model, Place, Row, Scratch};
use crate::pool::Workers;
use crate::tokenizer::Lattice;

/// Index into the scorer's pool; valid until the context changes (or [`Scorer::make_room`] drops it).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct State(pub u32);

/// Knows something about texts that the network has never seen.
pub trait Adviser {
    /// The context has changed. It consists of these tokens.
    fn begin(&mut self, context: &[u32]);
    /// Changes the probabilities after a state, as soon as the network has computed them. `before`: the tokens before it, the
    /// last one first. `row`: natural logarithms for all tokens; the probabilities have to add up to 1 afterwards as well.
    fn advise(&mut self, before: &mut dyn Iterator<Item = u32>, row: &mut [f32]);
}

/// Tokens that are kept when the context has grown beyond `Scorer::CONTEXT_TOKENS`. Smaller than that, because positions are learned:
/// once the beginning moves, everything has to be computed again.
const KEPT: usize = 40;
/// What a run costs beyond its hypotheses, in hypotheses: mostly reading the weights from the memory.
const FIXED: usize = 4;
/// Tokens at the end of the context before which the probabilities are always computed.
const TAIL: usize = 3;
const NONE: u32 = u32::MAX;

/// A node of the prefix tree. The first nodes are the positions of the context, the others are the pool.
#[derive(Clone, Copy)]
struct Node {
    parent: u32,
    token: u32,
    child: u32,
    next: u32,
    /// Positions of the context that it sees.
    context: u16,
    /// Hypothetical tokens since then, itself included. 0 for the context, and for places that are free.
    depth: u16,
}
/// A context that is read a part at a time while another one is in use.
struct Other {
    window: String,
    /// BOS and the tokens of the window, and how many of them have been read.
    tokens: Vec<u32>,
    done: usize,
    memory: Memory,
    hidden: Vec<f32>,
}
fn common(a: &[u32], b: &[u32]) -> usize {
    a.iter().zip(b).take_while(|(a, b)| a == b).count()
}

const FREE: Node = Node { parent: NONE, token: NONE, child: NONE, next: NONE, context: 0, depth: 0 };

/// Scores candidates after a text. Create one for each session; the model is shared.
pub struct Scorer {
    model: Arc<Model>,
    config: Config,
    /// What the caller gave, and the end of it that is read.
    given: String,
    window: String,
    /// There was no time to read more than the last words.
    partial: bool,
    other: Other,
    /// Tokens of contexts that have been read since the beginning.
    read: usize,
    lattice: Lattice,
    /// BOS and the tokens of the window.
    tokens: Vec<u32>,
    nodes: Vec<Node>,
    free: Vec<u32>,
    memory: Memory,
    /// Inputs of the output layer for the positions of the context, and for the pool.
    hidden: Vec<f32>,
    pool_hidden: Vec<f32>,
    /// [state][token]; for the context only where `ready` says so.
    probs: Vec<f32>,
    ready: Vec<bool>,
    /// Hypotheses of the present call that are still to be computed.
    fresh: Vec<u32>,
    scratch: Scratch,
    batch: Batch,
    workers: Workers,
    /// Seconds that one hypothesis has taken lately, to see how many fit before a deadline.
    pace: f32,
    /// Somebody may hold states of the pool.
    lent: bool,
    adviser: Option<Box<dyn Adviser>>,
}

/// The end of a text, more than could ever be read, with a space for each line break. Measured on 1500 pairs of
/// paragraphs, log P of the first ten tokens of the second one: -4.77 for each token after the first paragraph and a
/// space, -5.14 after it and the token for a line break, -5.33 without it.
fn one_line(text: &str) -> String {
    let mut from = text.len().saturating_sub(2048);
    while !text.is_char_boundary(from) {
        from += 1;
    }
    let mut out = String::with_capacity(text.len() - from);
    let mut broken = true;
    for c in text[from..].chars() {
        let line_break = matches!(c, '\n' | '\r' | '\u{B}' | '\u{C}' | '\u{85}' | '\u{2028}' | '\u{2029}');
        if !line_break {
            out.push(c);
        } else if !broken {
            out.push(' ');
        }
        broken = line_break;
    }
    out
}

/// Buffers for one call of the network.
#[derive(Default)]
struct Batch {
    rows: Vec<Row>,
    paths: Vec<u32>,
    hidden: Vec<f32>,
    starts: Vec<usize>,
}

impl Batch {
    /// Adds those positions of the context for the output layer that have not been there yet.
    fn collect_context(&mut self, positions: Range<usize>, ready: &mut [bool], hidden: &[f32], c: &Config) {
        for p in positions {
            if !ready[p] {
                ready[p] = true;
                self.hidden.extend_from_slice(&hidden[p * c.width..(p + 1) * c.width]);
                self.starts.push(p * c.vocab);
            }
        }
    }
}

impl Scorer {
    /// Tokens of the context, BOS included, that are read at most. The rest of the 128 positions is for candidates: 64
    /// tokens are about 90 characters typed in one go. (Reading up to 96 instead: 86.8 % instead of 86.6 % right first
    /// candidates after texts of 150 to 500 characters.)
    pub const CONTEXT_TOKENS: usize = 64;

    /// A session with room for 512 hypotheses. `threads` counts the calling thread, too.
    pub fn new(model: Arc<Model>, threads: usize) -> Scorer {
        Scorer::with_capacity(model, threads, 512)
    }

    /// A session with room for `states` hypotheses, which take 76 KB each once they are used.
    pub fn with_capacity(model: Arc<Model>, threads: usize, states: usize) -> Scorer {
        let config = model.config();
        let mut scorer = Scorer {
            config,
            given: String::new(),
            window: String::new(),
            partial: false,
            other: Other {
                window: String::new(),
                tokens: Vec::new(),
                done: 0,
                memory: Memory::new(config, 0),
                hidden: vec![0.0; config.positions * config.width],
            },
            read: 0,
            lattice: Lattice::default(),
            tokens: Vec::new(),
            nodes: vec![FREE; config.positions + states],
            free: Vec::new(),
            memory: Memory::new(config, states),
            hidden: vec![0.0; config.positions * config.width],
            pool_hidden: vec![0.0; states * config.width],
            probs: vec![0.0; (config.positions + states) * config.vocab],
            ready: vec![false; config.positions],
            fresh: Vec::new(),
            scratch: Scratch::default(),
            batch: Batch::default(),
            workers: Workers::new(threads),
            pace: 0.0,
            lent: false,
            adviser: None,
            model,
        };
        scorer.enter("", vec![config.bos]);
        scorer
    }

    pub fn model(&self) -> &Arc<Model> {
        &self.model
    }

    /// From now on somebody else has a say. The context is empty afterwards, and all states are invalid.
    pub fn take_advice(&mut self, adviser: Option<Box<dyn Adviser>>) {
        self.adviser = adviser;
        self.given.clear();
        self.partial = false;
        self.tokens.clear();
        self.ready.fill(false);
        self.release(&vec![false; self.nodes.len()]);
        self.enter("", vec![self.config.bos]);
    }

    /// For the rows that have just been computed.
    fn advise(&mut self) {
        let Some(adviser) = &mut self.adviser else { return };
        let (vocab, nodes) = (self.config.vocab, &self.nodes);
        for &start in &self.batch.starts {
            let mut at = (start / vocab) as u32;
            let mut before = std::iter::from_fn(|| {
                let node = nodes.get(at as usize)?;
                at = node.parent;
                (node.token != NONE).then_some(node.token)
            });
            adviser.advise(&mut before, &mut self.probs[start..start + vocab]);
        }
    }

    /// The text before the cursor. Runs the network for what is new since the last call: nothing if the text is the
    /// same; little if it grew by a candidate that is in the pool, which is what committing does. Of a text that is
    /// too long the end is read. All states become invalid if the text differs from the last one.
    ///
    /// Earlier lines help: line breaks are read as spaces, because the model has only ever seen single lines.
    ///
    /// Give the text from a point that stays the same while the user types (the beginning of the paragraph, or many
    /// characters more than the model reads), not the last n characters: when the beginning moves with every
    /// character, nothing can be used again.
    pub fn set_context(&mut self, text: &str) {
        self.set_context_within(text, usize::MAX);
    }

    /// The same with little time: reads at most `n` tokens now. If that is not enough, only the last words of the text are
    /// the context, and the answer is false. Then `read_ahead` gets the whole ready while nobody waits.
    pub fn set_context_within(&mut self, text: &str, n: usize) -> bool {
        if self.given == text && (!self.partial || n < usize::MAX) {
            return !self.partial;
        }
        self.given.clear();
        self.given.push_str(text);
        let lines = one_line(text);
        let (start, tokens) = self.whole(&lines);
        if self.missing(&tokens) <= n {
            self.partial = false;
            self.enter(&lines[start..], tokens);
            return true;
        }
        self.partial = true;
        // what is there goes on
        if !self.window.is_empty()
            && let Some(at) = lines.rfind(self.window.as_str())
        {
            let tokens = self.split(&lines[at..]);
            if tokens.len() <= Self::CONTEXT_TOKENS && self.missing(&tokens) <= n {
                self.enter(&lines[at..], tokens);
                return false;
            }
        }
        let start = self.start_of_last(&lines, &tokens, n.max(3) - 1);
        self.enter(&lines[start..], self.split(&lines[start..]));
        false
    }

    /// Reads at most `n` tokens of this text in advance; the context and all states stay as they are. False if nothing had
    /// to be done, because `set_context` would not have to read more than that itself.
    pub fn read_ahead(&mut self, text: &str, n: usize) -> bool {
        let lines = one_line(text);
        let (start, tokens) = self.whole(&lines);
        if self.missing(&tokens) <= n.max(1) {
            return false;
        }
        let other = &mut self.other;
        let from = common(&other.tokens[..other.done], &tokens);
        let to = (from + n.max(1)).min(tokens.len());
        other.window.clear();
        other.window.push_str(&lines[start..]);
        other.tokens = tokens;
        other.done = to;
        let b = &mut self.batch;
        b.rows.clear();
        b.rows.extend((from..to).map(|p| Row { token: other.tokens[p], position: p, context: p, place: Place::Context, path: (0, 0) }));
        let crew = self.workers.wake();
        self.model.run(&b.rows, &[], &mut other.memory, &mut self.scratch, &mut b.hidden, None, &crew, None);
        other.hidden[from * self.config.width..][..b.hidden.len()].copy_from_slice(&b.hidden);
        self.read += to - from;
        true
    }

    /// Tokens of contexts that have been read since the beginning: how much work it was.
    pub fn context_tokens_read(&self) -> usize {
        self.read
    }

    /// BOS and the tokens of `text`.
    fn split(&self, text: &str) -> Vec<u32> {
        let mut tokens = vec![self.config.bos];
        self.model.tokenizer().encode(text, &mut tokens);
        tokens
    }

    /// Where the last `n` of these tokens begin, which are the end of `text`.
    fn start_of_last(&self, text: &str, tokens: &[u32], n: usize) -> usize {
        let bytes = |&t: &u32| self.model.tokenizer().piece(t).len().max(1);
        let mut start = text.len() - tokens.iter().skip(1).rev().take(n).map(bytes).sum::<usize>().min(text.len());
        while !text.is_char_boundary(start) {
            start += 1;
        }
        start
    }

    /// Where the part of `text` begins that is read if there is time, and its tokens after BOS.
    fn whole(&self, text: &str) -> (usize, Vec<u32>) {
        let tokens = self.split(text);
        if tokens.len() <= Self::CONTEXT_TOKENS {
            return (0, tokens);
        }
        // Too long. Begin where an earlier window began if that is possible, so that its tokens can be used again.
        let windows = [(!self.partial).then_some(&self.window), Some(&self.other.window)];
        for window in windows.into_iter().flatten() {
            let mut end = window.len().min(24);
            while !window.is_char_boundary(end) {
                end -= 1;
            }
            if end == 0 {
                continue;
            }
            for (at, _) in text.match_indices(&window[..end]).take(8) {
                let again = self.split(&text[at..]);
                // much less than what could be read is no good either
                if (KEPT / 2..=Self::CONTEXT_TOKENS).contains(&again.len()) {
                    return (at, again);
                }
            }
        }
        let start = self.start_of_last(text, &tokens, KEPT - 1);
        (start, self.split(&text[start..]))
    }

    /// How many of these tokens would have to be read if they were the context.
    fn missing(&self, tokens: &[u32]) -> usize {
        tokens.len() - self.known(tokens).max(common(&self.other.tokens[..self.other.done], tokens))
    }

    /// How many of these tokens the present context has together with the hypotheses that continue it.
    fn known(&self, tokens: &[u32]) -> usize {
        let mut same = common(&self.tokens, tokens);
        let mut at = same.wrapping_sub(1) as u32;
        while same > 0
            && let Some(child) = tokens.get(same).and_then(|&t| self.find(at, t))
        {
            same += 1;
            at = child;
        }
        same
    }

    /// Makes the other context the present one and the other way round. Its probabilities are still to be computed.
    fn exchange(&mut self) {
        let other = &mut self.other;
        self.memory.swap_context(&mut other.memory);
        std::mem::swap(&mut self.hidden, &mut other.hidden);
        std::mem::swap(&mut self.window, &mut other.window);
        std::mem::swap(&mut self.tokens, &mut other.tokens);
        let done = std::mem::replace(&mut other.done, other.tokens.len());
        self.tokens.truncate(done);
        self.ready.fill(false);
        let tokens = std::mem::take(&mut self.tokens);
        self.rebuild(&tokens, NONE);
        self.tokens = tokens;
    }

    /// Makes `tokens` the context: BOS and what `window` consists of.
    fn enter(&mut self, window: &str, mut tokens: Vec<u32>) {
        tokens.truncate(self.config.positions);
        if common(&self.other.tokens[..self.other.done], &tokens) > self.known(&tokens) {
            self.exchange();
        }
        self.window.clear();
        self.window.push_str(window);
        self.lattice.start(self.model.tokenizer(), window);
        let mut same = common(&self.tokens, &tokens);
        self.tokens.truncate(same);
        // The new text may continue with a hypothesis: use its keys, values and probabilities.
        let mut at = same.wrapping_sub(1) as u32;
        if same > 0 {
            let vocab = self.config.vocab;
            while let Some(child) = tokens.get(same).and_then(|&t| self.find(at, t)) {
                let (slot, width) = (child as usize - self.config.positions, self.config.width);
                self.memory.adopt(slot, same);
                self.hidden[same * width..][..width].copy_from_slice(&self.pool_hidden[slot * width..][..width]);
                self.probs.copy_within(child as usize * vocab..(child as usize + 1) * vocab, same * vocab);
                self.ready[same] = true;
                self.tokens.push(tokens[same]);
                same += 1;
                at = child;
            }
        }
        let children = if same == tokens.len() && same > 0 { self.nodes[at as usize].child } else { NONE };
        self.rebuild(&tokens, children);
        if let Some(a) = &mut self.adviser {
            a.begin(&tokens);
        }
        let last = tokens.len() - 1;
        let b = &mut self.batch;
        b.rows.clear();
        for (position, &token) in tokens.iter().enumerate().skip(same) {
            self.ready[position] = false;
            b.rows.push(Row { token, position, context: position, place: Place::Context, path: (0, 0) });
        }
        self.tokens = tokens;
        if !b.rows.is_empty() {
            let crew = self.workers.wake();
            self.model.run(&b.rows, &[], &mut self.memory, &mut self.scratch, &mut b.hidden, None, &crew, None);
            self.hidden[same * self.config.width..][..b.hidden.len()].copy_from_slice(&b.hidden);
            self.read += b.rows.len();
        }
        self.finish_context(last.saturating_sub(TAIL)..last + 1);
        self.lent = false;
    }

    /// Empties the pool except for the tree below `children`, which now continues the context.
    fn rebuild(&mut self, tokens: &[u32], children: u32) {
        let positions = self.config.positions;
        let mut todo = Vec::new();
        let last = tokens.len() - 1;
        let mut kept = vec![false; self.nodes.len()];
        let mut child = children;
        while child != NONE {
            self.nodes[child as usize].parent = last as u32;
            todo.push((child, 1));
            child = self.nodes[child as usize].next;
        }
        while let Some((n, depth)) = todo.pop() {
            kept[n as usize] = true;
            let node = &mut self.nodes[n as usize];
            (node.context, node.depth) = (tokens.len() as u16, depth);
            let mut child = node.child;
            while child != NONE {
                todo.push((child, depth + 1));
                child = self.nodes[child as usize].next;
            }
        }
        self.release(&kept);
        for (p, node) in self.nodes[..positions].iter_mut().enumerate() {
            let token = tokens.get(p).copied().unwrap_or(NONE);
            *node = Node { parent: (p as u32).wrapping_sub(1), token, context: p as u16 + 1, ..FREE };
        }
        self.nodes[last].child = children;
    }

    /// Frees the places of the pool that are not `kept`.
    fn release(&mut self, kept: &[bool]) {
        self.free.clear();
        for n in (self.config.positions..self.nodes.len()).rev().filter(|&n| !kept[n]) {
            self.nodes[n] = FREE;
            self.free.push(n as u32);
        }
    }

    /// Computes the probabilities after some positions of the context.
    fn finish_context(&mut self, positions: Range<usize>) {
        let b = &mut self.batch;
        b.hidden.clear();
        b.starts.clear();
        b.collect_context(positions, &mut self.ready, &self.hidden, &self.config);
        if !b.starts.is_empty() {
            let crew = self.workers.wake();
            self.model.log_probs(&b.hidden, &b.starts, &mut self.scratch, &mut self.probs, &crew);
            drop(crew);
            self.advise();
        }
    }

    /// The state after BOS and the whole context.
    pub fn context_state(&self) -> State {
        State(self.tokens.len() as u32 - 1)
    }

    /// The state before the last token of the context, and that token: a candidate may continue it as one token
    /// ("吃" + "饭"). None if the context is empty.
    pub fn before_last(&self) -> Option<(State, u32)> {
        let last = self.tokens.len() - 1;
        (last > 0).then(|| (State(last as u32 - 1), self.tokens[last]))
    }

    /// The last tokens of the context, at most `n`, the latest last: each with the state before it, whose
    /// probabilities `log_probs` has. A candidate may form one token with several of them ("没", "关" + "系").
    /// At least 3 are there if the context has as many.
    pub fn context_tail(&self, n: usize) -> impl Iterator<Item = (State, u32)> + '_ {
        let known = self.ready[..self.tokens.len() - 1].iter().rev().take_while(|r| **r).count();
        let first = self.tokens.len() - n.min(known);
        (first..self.tokens.len()).map(|p| (State(p as u32 - 1), self.tokens[p]))
    }

    /// Runs the model once for all (state, token) pairs together; pairs that are known already cost nothing.
    /// `out` gets one state per item. False (and nothing in `out`) if the pool is full, if a hypothesis would be
    /// longer than the model can read, or if a state or token does not exist.
    pub fn extend(&mut self, items: &[(State, u32)], out: &mut Vec<State>) -> bool {
        self.lent = true;
        self.fresh.clear();
        let first = out.len();
        for &(State(parent), token) in items {
            let Some(state) = self.find(parent, token).or_else(|| self.add(parent, token)) else {
                self.forget(0);
                out.truncate(first);
                return false;
            };
            out.push(State(state));
        }
        // The context itself is a path, too, but its probabilities are only computed when they are needed.
        for &State(s) in &out[first..] {
            if self.ready.get(s as usize) == Some(&false) {
                self.finish_context(s as usize..s as usize + 1);
            }
        }
        self.evaluate(0, self.fresh.len(), 0..0, None)
    }

    /// The state after `token`, if it has been computed.
    pub fn child(&self, state: State, token: u32) -> Option<State> {
        self.find(state.0, token).filter(|&s| self.ready.get(s as usize) != Some(&false)).map(State)
    }

    /// log P(token | state), natural logarithm, normalised over the whole vocabulary; indexed by token. Empty for a
    /// state that does not exist.
    pub fn log_probs(&self, state: State) -> &[f32] {
        let s = state.0 as usize;
        let known = match self.ready.get(s) {
            Some(&ready) => ready && s < self.tokens.len(),
            None => self.nodes.get(s).is_some_and(|n| n.depth > 0),
        };
        if known { &self.probs[s * self.config.vocab..(s + 1) * self.config.vocab] } else { &[] }
    }

    /// So many more hypotheses find a place.
    pub fn room(&self) -> usize {
        self.free.len()
    }

    /// Drops all hypotheses except `keep` and what leads to them. For when `extend` finds the pool full.
    pub fn make_room(&mut self, keep: &[State]) {
        let mut kept = vec![false; self.nodes.len()];
        for &State(s) in keep {
            let mut s = s as usize;
            while self.nodes.get(s).is_some_and(|n| n.depth > 0) && !kept[s] {
                kept[s] = true;
                s = self.nodes[s].parent as usize;
            }
        }
        // Take the others out of the lists of children.
        for n in 0..self.nodes.len() {
            let (mut child, mut last) = (self.nodes[n].child, NONE);
            while child != NONE {
                let next = self.nodes[child as usize].next;
                if kept[child as usize] {
                    last = child;
                } else if last == NONE {
                    self.nodes[n].child = next;
                } else {
                    self.nodes[last as usize].next = next;
                }
                child = next;
            }
        }
        self.release(&kept);
    }

    fn find(&self, parent: u32, token: u32) -> Option<u32> {
        let p = parent as usize;
        if p + 1 < self.tokens.len() && self.tokens[p + 1] == token {
            return Some(parent + 1);
        }
        let mut child = self.nodes.get(p)?.child;
        while child != NONE {
            let node = &self.nodes[child as usize];
            if node.token == token {
                return Some(child);
            }
            child = node.next;
        }
        None
    }

    /// A new hypothesis, still to be computed.
    fn add(&mut self, parent: u32, token: u32) -> Option<u32> {
        let p = *self.nodes.get(parent as usize)?;
        let known = p.depth > 0 || (parent as usize) < self.tokens.len();
        let position = p.context as usize + p.depth as usize;
        if !known || token as usize >= self.config.vocab || position >= self.config.positions {
            return None;
        }
        let new = self.free.pop()?;
        self.nodes[new as usize] =
            Node { parent, token, child: NONE, next: p.child, context: p.context, depth: p.depth + 1 };
        self.nodes[parent as usize].child = new;
        self.fresh.push(new);
        Some(new)
    }

    /// Takes back the hypotheses added since `from`.
    fn forget(&mut self, from: usize) {
        while self.fresh.len() > from {
            let Some(n) = self.fresh.pop() else { return };
            let node = self.nodes[n as usize];
            self.nodes[node.parent as usize].child = node.next;
            self.nodes[n as usize] = FREE;
            self.free.push(n);
        }
    }

    /// Runs the network for some of the fresh hypotheses, and the output layer for these positions of the context,
    /// too. False if the deadline came first.
    fn evaluate(&mut self, from: usize, to: usize, context: Range<usize>, deadline: Option<Instant>) -> bool {
        if from >= to {
            self.finish_context(context);
            return true;
        }
        let began = Instant::now();
        let positions = self.config.positions;
        let b = &mut self.batch;
        b.rows.clear();
        b.paths.clear();
        b.starts.clear();
        for &n in &self.fresh[from..to] {
            let node = self.nodes[n as usize];
            let start = b.paths.len();
            let mut at = n;
            while self.nodes[at as usize].depth > 0 {
                b.paths.push(at - positions as u32);
                at = self.nodes[at as usize].parent;
            }
            b.paths[start..].reverse();
            b.rows.push(Row {
                token: node.token,
                position: node.context as usize + node.depth as usize - 1,
                context: node.context as usize,
                place: Place::Pool(n as usize - positions),
                path: (start as u32, b.paths.len() as u32),
            });
            b.starts.push(n as usize * self.config.vocab);
        }
        let (memory, scratch) = (&mut self.memory, &mut self.scratch);
        let crew = self.workers.wake();
        if !self.model.run(&b.rows, &b.paths, memory, scratch, &mut b.hidden, deadline, &crew, None) {
            return false;
        }
        for (row, hidden) in b.rows.iter().zip(b.hidden.chunks_exact(self.config.width)) {
            if let Place::Pool(slot) = row.place {
                self.pool_hidden[slot * self.config.width..][..self.config.width].copy_from_slice(hidden);
            }
        }
        b.collect_context(context, &mut self.ready, &self.hidden, &self.config);
        self.model.log_probs(&b.hidden, &b.starts, scratch, &mut self.probs, &crew);
        drop(crew);
        self.advise();
        let pace = began.elapsed().as_secs_f32() / (to - from + FIXED) as f32;
        self.pace = if self.pace == 0.0 { pace } else { self.pace * 0.8 + pace * 0.2 };
        true
    }

    /// log P(candidate | context) of each candidate, natural logarithm; None for those that were not done at the
    /// deadline (the first ones are computed first) or that are too long for the model.
    ///
    /// The rule is that of the authors of the model: context and candidate are split into tokens together; the score
    /// is the sum over the tokens after the longest beginning that the context and all candidates have in common. If
    /// a candidate changes the last tokens of the context, the scores of all candidates contain these tokens as well.
    /// So compare scores of one call with each other, not with those of another call.
    ///
    /// When the pool is full, hypotheses that these candidates do not need are dropped, unless `extend` has been
    /// used since the last `set_context`: then somebody may hold states, and what finds no room is None.
    pub fn score(&mut self, candidates: &[&str], deadline: Instant) -> Vec<Option<f32>> {
        let mut out = vec![None; candidates.len()];
        // Tokens of each candidate with its context, and how many of them are those of the context.
        let mut sequences: Vec<(Vec<u32>, usize)> = Vec::with_capacity(candidates.len());
        let (mut common, mut furthest) = (self.tokens.len(), 0);
        for candidate in candidates {
            let mut s = Vec::with_capacity(self.tokens.len() + candidate.len() / 2 + 1);
            s.push(self.config.bos);
            self.lattice.finish(self.model.tokenizer(), candidate, &mut s);
            let same = s.iter().zip(&self.tokens).take_while(|(a, b)| a == b).count();
            if s.len() <= self.config.positions + 1 {
                common = common.min(same);
                furthest = furthest.max(same);
            }
            sequences.push((s, same));
        }
        if furthest == 0 {
            return out;
        }
        // Everything that has to be run, first what the first candidate needs, and how much of it each one needs.
        self.fresh.clear();
        let mut needs = self.plan_all(&sequences);
        if needs.contains(&None) && !self.lent {
            self.forget(0);
            self.make_room(&[]);
            needs = self.plan_all(&sequences);
        }
        let mut done = 0;
        let mut context = common - 1..furthest;
        loop {
            // As many as fit before the deadline; as long as nothing has been measured, few at a time.
            let left = deadline.saturating_duration_since(Instant::now()).as_secs_f32();
            let fit = if self.pace > 0.0 { (left * 0.8 / self.pace) as usize } else { 8 };
            let to = (done + fit.saturating_sub(FIXED).max(4)).min(self.fresh.len());
            if !self.evaluate(done, to, context.clone(), Some(deadline)) {
                self.forget(done);
                break;
            }
            context = 0..0;
            done = to;
            if done == self.fresh.len() {
                break;
            }
        }
        if done < self.fresh.len() || !context.is_empty() {
            // Nothing of this call was finished: what is known from earlier calls may still need these.
            self.finish_context(context);
        }
        let vocab = self.config.vocab;
        for ((out, (s, same)), need) in out.iter_mut().zip(&sequences).zip(needs) {
            if need.is_none_or(|n| n > done) {
                continue;
            }
            let mut sum: f32 = (common..*same).map(|p| self.probs[(p - 1) * vocab + self.tokens[p] as usize]).sum();
            let mut at = *same as u32 - 1;
            for &t in &s[*same..] {
                sum += self.probs[at as usize * vocab + t as usize];
                at = self.find(at, t).unwrap_or(NONE);
            }
            *out = Some(sum);
        }
        out
    }

    fn plan_all(&mut self, sequences: &[(Vec<u32>, usize)]) -> Vec<Option<usize>> {
        sequences.iter().map(|(s, same)| self.plan(s, *same)).collect()
    }

    /// Adds the hypotheses that `tokens` needs, of which the first `same` are those of the context. Returns how many
    /// of the fresh hypotheses have to be computed for it; None if there is no room or it is too long.
    fn plan(&mut self, tokens: &[u32], same: usize) -> Option<usize> {
        if tokens.len() > self.config.positions + 1 {
            return None;
        }
        if same >= tokens.len() {
            // An empty candidate.
            return Some(0);
        }
        let before = self.fresh.len();
        let (mut at, mut need) = (same as u32 - 1, 0);
        for &t in &tokens[same..tokens.len() - 1] {
            let Some(next) = self.find(at, t).or_else(|| self.add(at, t)) else {
                self.forget(before);
                return None;
            };
            at = next;
            // An earlier candidate may have asked for it, too.
            if let Some(i) = self.fresh.iter().position(|&n| n == at) {
                need = i + 1;
            }
        }
        Some(need)
    }
}
