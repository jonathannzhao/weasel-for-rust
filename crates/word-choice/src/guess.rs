// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What may have been meant if some of the letters went wrong, or if some of them are an English word.
//!
//! A search like that of [`Beam`], in which a syllable may also be one that the letters stand for only if there is an error
//! in them; that costs what the error is worth (see [`Slips`]). And letters may be a word as they are (see [`Foreign`]). They
//! can be read in very many ways then, so nothing is
//! done twice: one more letter only adds something, and BackSpace only takes something away. For that, nothing that is
//! found up to a position may depend on what comes after it.
use crate::beam::{Beam, Hyp, Line, NONE};
use crate::habits::{Habits, Place};
use crate::hash::TextHash;
use crate::keys::Haste;
use crate::pieces::Pieces;
use crate::slips::{Repair, SPAN, Slips, Spelling, Way};
use crate::foreign::{Foreign, UNKNOWN, WORD};
use crate::{LanguageModel, State};
use std::time::Instant;

#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    /// So many letters may go wrong: one in the first eight, another one in each eight after them, but no more than this.
    pub most: u8,
    /// How many beginnings are followed from each position: as they were typed, with something that went wrong, and with a
    /// word of another language.
    pub width: [usize; 3],
    /// Those that are so much worse than the best one of the same kind are not.
    pub gap: f32,
    /// Nor are those of the other kinds that are so much worse than what was typed.
    pub behind: f32,
}
impl Default for Bounds {
    fn default() -> Bounds {
        Bounds { most: 3, width: [6, 8, 4], gap: 8.0, behind: 8.0 }
    }
}

/// What the search needs from others.
pub struct Means<'a, S: Spelling> {
    pub model: &'a mut dyn LanguageModel,
    /// Knows the tokens, and how they join the context.
    pub beam: &'a Beam,
    pub pieces: &'a Pieces,
    pub habits: &'a Habits,
    pub slips: &'a Slips,
    /// What the time before each letter says. It does not change as long as the letter is there.
    pub haste: &'a [Haste],
    pub words: Option<&'a Foreign>,
    pub spelling: S,
    /// Somebody may have changed what the model says (see `Lessons`): then a probability may be above 1, and a score
    /// without the row is no longer an upper bound. Nothing is dropped early then.
    pub advised: bool,
}

/// Something that may have been meant.
#[derive(Clone, Debug)]
pub struct Guess {
    pub repair: Repair,
    /// The best text for that. The score contains the penalty for the errors. The habits of the user only count among words
    /// for the same letters, so the score can be compared with others.
    pub line: Line,
}

/// Chinese with words of another language in it, for the letters as they are or with errors. The user may have chosen just
/// this text before; that is not in the score.
#[derive(Clone, Debug)]
pub struct Mixed {
    pub score: f32,
    pub parts: Vec<Part>,
}
/// Something Chinese, or a word.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub text: String,
    /// The syllables; empty for a word.
    pub code: Vec<u32>,
    /// Up to which letter each syllable goes, or the word.
    pub ends: Vec<usize>,
}
impl Mixed {
    pub fn text(&self) -> String {
        self.parts.iter().map(|p| p.text.as_str()).collect()
    }
}

#[derive(Clone, Copy, Debug)]
struct Candidate {
    score: f32,
    bias: f32,
    hash: TextHash,
    parent: u32,
    token: u32,
    node: u32,
    how: How,
}
/// How the letters were read.
#[derive(Clone, Copy, Debug)]
struct How {
    slips: u8,
    /// The last syllable was abbreviated, which is odd if anything follows.
    odd: bool,
    /// How many words of another language there are.
    words: u8,
    /// The last of them, as a token, if nothing comes after it, else `NONE`; and how many hypotheses before this one are only
    /// there because the model spells it in several pieces.
    word: u32,
    pieces: u8,
}
impl Default for How {
    fn default() -> How {
        How { slips: 0, odd: false, words: 0, word: NONE, pieces: 0 }
    }
}
impl How {
    /// Which width counts.
    fn kind(&self) -> usize {
        if self.words > 0 { 2 } else { (self.slips > 0) as usize }
    }
}
/// More words of another language in one input are not looked for.
const WORDS: u8 = 6;
/// Between two such words people press the space bar, and that chooses the first one. The logarithm of the probability that
/// somebody goes on without.
pub const TOGETHER: f32 = -2.0;
/// The beginning of a token, as far as it has been read.
#[derive(Clone, Copy, Debug)]
struct Open {
    /// 0 for the pieces, or the number of the joint that they come from.
    trie: u8,
    node: u32,
    at: u32,
    penalty: f32,
    how: How,
}
#[derive(Debug)]
struct Cell {
    position: u32,
    hyps: (u32, u32),
    /// Tokens that begin here and are not complete, older ones first.
    open: Vec<Open>,
}
/// Candidates that are kept until it is known which ones are the best: so many for each that is followed.
const ROOM: usize = 8;
/// Habits may add so much to a score.
const HABITS: f32 = 4.0;
/// States of texts that end so many positions before the last one are not needed any more.
const NEAR: u32 = 48;
/// The model reads so many tokens at a time while nobody waits: a key that is pressed meanwhile has to wait for that.
const BATCH: usize = 14;
/// If states that are needed have been dropped, everything is done again, unless there are more letters than that.
const AGAIN: usize = 40;
/// Even without the model a letter takes some time, 0.1 ms perhaps, so there is a look at the clock after so many of them.
const LETTERS: usize = 4;

/// Candidates of one kind.
#[derive(Default)]
struct Arrived {
    list: Vec<Candidate>,
    /// Those with a lower score are of no use any more: even the habits cannot raise them (see `settle`).
    bar: f32,
    /// The best score so far, which raises `bar` as more arrive.
    best: f32,
}

#[derive(Default)]
pub struct Guesser {
    letters: Vec<u8>,
    place: Place,
    /// How much the user had chosen, and how often the model had been cleared.
    learned: usize,
    cleared: usize,
    hyps: Vec<Hyp>,
    hows: Vec<How>,
    /// In the order in which they were made.
    cells: Vec<Cell>,
    /// So many of them have been read by the model.
    read: usize,
    /// For each position the syllables that lead there, and from where.
    into: Vec<Vec<(u32, Way)>>,
    /// How many hypotheses and cells there were after each letter.
    marks: Vec<(usize, usize)>,
    arrived: [Arrived; 3],
    /// How likely it is after each hypothesis that anything but Chinese comes next; NAN if nobody has asked yet.
    masses: Vec<f32>,
    fresh: Vec<(State, u32)>,
    states: Vec<State>,
    /// How often the model was run, and for how many tokens.
    pub runs: usize,
    pub tokens: usize,
    /// How many letters were dealt with.
    pub dealt: usize,
}

impl Guesser {
    /// To be called when the context has changed.
    pub fn clear(&mut self) {
        self.marks.clear();
    }
    fn begin<S: Spelling>(&mut self, place: Place, m: &Means<S>) {
        self.letters.clear();
        self.hyps.clear();
        self.hows.clear();
        self.masses.clear();
        self.cells.clear();
        self.marks.clear();
        self.place = place;
        self.learned = m.habits.changes();
        self.cleared = m.model.cleared();
        let root = Hyp {
            score: 0.0,
            state: Some(m.model.context_state()),
            hash: TextHash::default(),
            parent: NONE,
            token: NONE,
            node: Pieces::ROOT,
            joins: 0,
            end: 0,
            place,
        };
        self.hyps.push(root);
        for (i, j) in m.beam.joints.iter().enumerate() {
            self.hyps.push(Hyp { score: -j.known, state: Some(j.before), joins: i as u8 + 1, ..root });
        }
        self.hows.resize(self.hyps.len(), How::default());
        let open = (0..self.hyps.len()).map(|i| Open { trie: i as u8, node: Pieces::ROOT, at: 0, penalty: 0.0, how: How::default() });
        self.cells.push(Cell { position: 0, hyps: (0, self.hyps.len() as u32), open: open.collect() });
        self.read = 1;
        self.marks.push((self.hyps.len(), 1));
    }
    /// Goes on to these letters, and the model is run at most `runs` times for that. False if that was not enough, or
    /// there was not enough time. Without a deadline but with a limit for the runs, this is one step of several, and a
    /// short one.
    pub fn follow<S: Spelling>(&mut self, letters: &[u8], place: Place, m: &mut Means<S>, bounds: Bounds, deadline: Option<Instant>, runs: usize) -> bool {
        (self.runs, self.tokens, self.dealt) = (0, 0, 0);
        if self.marks.is_empty() || place != self.place || self.learned != m.habits.changes() {
            self.begin(place, m);
        }
        let same = self.letters.iter().zip(letters).take_while(|(a, b)| a == b).count();
        if same < self.letters.len() {
            self.back_to(same);
        }
        if self.cleared != m.model.cleared() {
            self.renew(m.model);
        }
        if self.has_lost() {
            if letters.len() > AGAIN {
                return false;
            }
            self.begin(place, m);
        }
        let same = self.letters.len();
        for &l in &letters[same..] {
            if !self.let_read(m.model, m.beam, deadline, runs) {
                return false;
            }
            if self.dealt >= LETTERS && deadline.map_or(runs < usize::MAX, |d| Instant::now() >= d) {
                return false;
            }
            self.dealt += 1;
            self.letters.push(l);
            let n = self.letters.len();
            self.into.resize_with(self.into.len().max(2 * n + 1), Vec::new);
            // the last two letters may have changed places
            if n >= 2 {
                self.arrive(2 * n - 3, m, bounds);
            }
            self.arrive(2 * n, m, bounds);
            self.marks.push((self.hyps.len(), self.cells.len()));
        }
        true
    }
    /// Lets the model read what will be needed for the next letter. False if it has been run `runs` times already since
    /// `follow` was called, and that was not enough.
    pub fn prepare<S: Spelling>(&mut self, m: &mut Means<S>, runs: usize) -> bool {
        self.marks.is_empty() || self.let_read(m.model, m.beam, None, runs)
    }
    /// The states that are needed to go on.
    pub fn states(&self) -> impl Iterator<Item = State> + '_ {
        let end = 2 * self.letters.len() as u32;
        self.hyps.iter().filter(move |h| h.end + NEAR >= end).filter_map(|h| h.state)
    }
    /// If some of them have been dropped, because others needed the room, or because BackSpace was pressed often.
    fn has_lost(&self) -> bool {
        let end = 2 * self.letters.len() as u32;
        let read = self.cells[..self.read].iter().filter(|c| c.position + NEAR >= end);
        read.flat_map(|c| c.hyps.0..c.hyps.1).any(|i| self.hyps[i as usize].state.is_none())
    }
    /// Forgets everything after the first `n` letters.
    fn back_to(&mut self, n: usize) {
        self.letters.truncate(n);
        self.marks.truncate(n + 1);
        let (hyps, cells) = self.marks[n];
        self.hyps.truncate(hyps);
        self.hows.truncate(hyps);
        self.masses.truncate(hyps);
        self.cells.truncate(cells);
        self.read = self.read.min(cells);
        let is_there = |at: u32| if at.is_multiple_of(2) { at as usize <= 2 * n } else { at as usize + 3 <= 2 * n };
        for c in &mut self.cells {
            while c.open.last().is_some_and(|o| !is_there(o.at)) {
                c.open.pop();
            }
        }
    }
    /// Finds out which states are still there.
    fn renew(&mut self, model: &dyn LanguageModel) {
        self.cleared = model.cleared();
        for i in 0..self.hyps.len() {
            let h = self.hyps[i];
            if h.parent != NONE {
                self.hyps[i].state = self.hyps[h.parent as usize].state.and_then(|s| model.child(s, h.token));
            }
        }
    }
    /// Lets the model read the texts that have been found since the last time.
    fn let_read(&mut self, model: &mut dyn LanguageModel, beam: &Beam, deadline: Option<Instant>, runs: usize) -> bool {
        let from = self.cells.get(self.read).map_or(self.hyps.len(), |c| c.hyps.0 as usize);
        // each time at least one of them is read
        for _ in from..=self.hyps.len() {
            if !self.look_for_unread(from, model) {
                self.read = self.cells.len();
                return true;
            }
            if self.runs >= runs || deadline.is_some_and(|d| model.fits(d) < self.fresh.len()) {
                return false;
            }
            if deadline.is_none() {
                self.fresh.truncate(BATCH);
            }
            self.states.clear();
            if !model.extend(&self.fresh, &mut self.states) {
                let keep: Vec<State> = self.states().chain(beam.states()).collect();
                model.make_room(&keep);
                self.renew(model);
                if !model.extend(&self.fresh, &mut self.states) {
                    return false;
                }
            }
            self.runs += 1;
            self.tokens += self.fresh.len();
        }
        false
    }
    /// What the model has to read of the texts from `hyps[from]` on. False if there is nothing.
    fn look_for_unread(&mut self, from: usize, model: &dyn LanguageModel) -> bool {
        self.fresh.clear();
        for i in from..self.hyps.len() {
            let h = self.hyps[i];
            if h.state.is_some() {
                continue;
            }
            let Some(parent) = self.hyps[h.parent as usize].state else { continue };
            self.hyps[i].state = model.child(parent, h.token);
            // the same text may have been found for two positions
            if self.hyps[i].state.is_none() && !self.fresh.contains(&(parent, h.token)) {
                self.fresh.push((parent, h.token));
            }
        }
        !self.fresh.is_empty()
    }
    /// Finds the best texts for a new position, and the beginnings of tokens that lead there.
    fn arrive<S: Spelling>(&mut self, to: usize, m: &Means<S>, bounds: Bounds) {
        let first = to.saturating_sub(2 * SPAN);
        let mut ways = std::mem::take(&mut self.into[to]);
        ways.clear();
        // where those from each position begin
        let mut from = [0u32; 2 * SPAN + 1];
        for at in first..to {
            m.slips.ways(&self.letters, m.haste, &m.spelling, at, to, |w| ways.push((at as u32, w)));
            from[at - first + 1] = ways.len() as u32;
        }
        let most = bounds.most.min(1 + (to / 16) as u8);
        for (a, width) in self.arrived.iter_mut().zip(bounds.width) {
            a.list.clear();
            a.best = f32::NEG_INFINITY;
            a.bar = if width == 0 { f32::INFINITY } else { f32::NEG_INFINITY };
        }
        // What `settle` drops anyway is not kept at all. That needs a score without the row to be an upper bound, which it
        // is not if somebody has changed the model's probabilities.
        let keep = (!m.advised).then_some(bounds.gap + HABITS);
        let mut open: Vec<Open> = Vec::new();
        for (c, cell) in self.cells.iter_mut().enumerate() {
            let known = c < self.read;
            // the order in which they were found is nearly that of the positions
            for o in cell.open.iter().rev().take_while(|o| o.at as usize + 4 >= first) {
                let Some(k) = (o.at as usize).checked_sub(first).filter(|&k| k < to - first) else { continue };
                let list = &ways[from[k] as usize..from[k + 1] as usize];
                if list.is_empty() {
                    continue;
                }
                let trie = if o.trie == 0 { m.pieces } else { &m.beam.joints[o.trie as usize - 1].pieces };
                let before = o.penalty + if o.how.odd { m.slips.odd } else { 0.0 };
                for (_, w) in list {
                    // one error in a token
                    let how = How { slips: o.how.slips + w.slips, odd: !w.whole, ..How::default() };
                    if how.slips > 1 {
                        continue;
                    }
                    let Some(node) = trie.child(o.node, w.syllable) else { continue };
                    let penalty = before + w.penalty;
                    let readings = trie.readings(node);
                    if known && !readings.is_empty() {
                        let parents = if cell.position == 0 { o.trie as u32..o.trie as u32 + 1 } else { cell.hyps.0..cell.hyps.1 };
                        for i in parents {
                            let (h, before) = (&self.hyps[i as usize], self.hows[i as usize]);
                            let how = How { slips: before.slips + how.slips, words: before.words, ..how };
                            let a = &mut self.arrived[how.kind()];
                            let score = h.score + penalty + if before.odd { m.slips.odd } else { 0.0 };
                            let Some(state) = h.state.filter(|_| how.slips <= most && score > a.bar) else { continue };
                            let row = m.model.log_probs(state);
                            for r in readings {
                                let score = score + row[r.token as usize] + r.share;
                                if let Some(keep) = keep
                                    && score > a.best
                                {
                                    a.best = score;
                                    a.bar = a.bar.max(score - keep);
                                }
                                if score > a.bar {
                                    a.list.push(Candidate { score, bias: 0.0, hash: TextHash::default(), parent: i, token: r.token, node, how });
                                }
                            }
                            let room = bounds.width[how.kind()] * ROOM;
                            if a.list.len() > 4 * room {
                                a.list.select_nth_unstable_by(room, |a, b| b.score.total_cmp(&a.score));
                                a.list.truncate(room + 1);
                                a.bar = a.list[room].score;
                            }
                        }
                    }
                    if !trie.is_leaf(node) {
                        open.push(Open { trie: o.trie, node, at: to as u32, penalty, how });
                    }
                }
            }
            cell.open.append(&mut open);
        }
        self.into[to] = ways;
        if let Some(words) = m.words.filter(|_| to.is_multiple_of(2) && bounds.width[2] > 0) {
            self.arrive_words(to, m, words, most, bounds.width[2] * ROOM, keep);
        }
        self.settle(to as u32, m, bounds);
    }
    /// Finds words of another language that end at a position. `room`: so many of them are kept for each place they may
    /// take, as in `arrive`; `keep`: what is below the best one by so much is dropped there anyway, if the model's
    /// probabilities are its own.
    fn arrive_words<S: Spelling>(&mut self, to: usize, m: &Means<S>, words: &Foreign, most: u8, room: usize, keep: Option<f32>) {
        let letters = &self.letters[..to / 2];
        let known = words.ending(letters).map(|(from, word)| (from, WORD + word, 0.0));
        let unknown = words.unknown_ending(letters).into_iter().filter(|u| !words.knows(&letters[u.0..]));
        for (from, word, looks) in known.chain(unknown.map(|(from, looks)| (from, UNKNOWN + from as u32, looks))) {
            // a position is settled after the one before it at the latest, but a letter that has changed places makes one
            // between them: the cells are not in the order of their positions
            let Some(cell) = self.cells[..self.read].iter().rev().find(|c| c.position as usize == 2 * from) else { continue };
            for i in cell.hyps.0..cell.hyps.1 {
                let (h, before) = (&self.hyps[i as usize], self.hows[i as usize]);
                // what nobody knows is not two words
                if word >= UNKNOWN && before.word != NONE && before.word >= UNKNOWN {
                    continue;
                }
                let how = How { slips: before.slips, words: before.words + 1, word, ..How::default() };
                // a word is not a part of a longer one with the end of the context
                let Some(state) = h.state.filter(|_| h.joins == 0 && h.score.is_finite() && how.words <= WORDS && how.slips <= most) else { continue };
                let score = h.score + if before.odd { m.slips.odd } else { 0.0 } + if before.word != NONE { TOGETHER } else { 0.0 };
                // what the model thinks of the word is at most `reaches`, and the mass is needed only if that can be enough
                let a = &mut self.arrived[2];
                if keep.is_some() {
                    let reaches = if word >= UNKNOWN { looks } else { words.reaches(word - WORD) };
                    if score + reaches <= a.bar {
                        continue;
                    }
                }
                let row = m.model.log_probs(state);
                self.masses.resize(self.masses.len().max(i as usize + 1), f32::NAN);
                let mass = &mut self.masses[i as usize];
                if mass.is_nan() {
                    *mass = words.mass(row);
                }
                let which = if word >= UNKNOWN { looks + mass.max(1e-30).ln() } else { words.score(word - WORD, row, *mass) };
                let score = score + which;
                if let Some(keep) = keep
                    && score > a.best
                {
                    a.best = score;
                    a.bar = a.bar.max(score - keep);
                }
                if score <= a.bar {
                    continue;
                }
                let node = NONE - 1 - from as u32;
                a.list.push(Candidate { score, bias: 0.0, hash: TextHash::default(), parent: i, token: word, node, how });
                if a.list.len() > 4 * room {
                    a.list.select_nth_unstable_by(room, |a, b| b.score.total_cmp(&a.score));
                    a.list.truncate(room + 1);
                    a.bar = a.list[room].score;
                }
            }
        }
    }
    /// The text of a word that ends at a position.
    fn word<'a>(&'a self, words: &'a Foreign, token: u32, position: u32) -> &'a str {
        match token.checked_sub(UNKNOWN) {
            Some(from) => std::str::from_utf8(&self.letters[from as usize..position as usize / 2]).unwrap_or(""),
            None => words.text(token - WORD),
        }
    }
    /// Is there a space before a word that comes after this?
    fn apart(&self, parent: u32) -> bool {
        self.hows[parent as usize].word != NONE || (self.hyps[parent as usize].parent == NONE && self.place.last[0].is_ascii_alphabetic())
    }
    /// Chooses among what has arrived.
    fn settle<S: Spelling>(&mut self, position: u32, m: &Means<S>, bounds: Bounds) {
        let from = self.hyps.len();
        let mut least = f32::NEG_INFINITY;
        for (kind, width) in bounds.width.into_iter().enumerate() {
            let mut list = std::mem::take(&mut self.arrived[kind].list);
            if list.is_empty() {
                self.arrived[kind].list = list;
                continue;
            }
            let best = list.iter().map(|c| c.score).fold(f32::NEG_INFINITY, f32::max);
            list.retain(|c| c.score > (best - bounds.gap).max(least) - HABITS);
            for c in &mut list {
                let parent = &self.hyps[c.parent as usize];
                if let Some(words) = m.words.filter(|_| c.token >= WORD) {
                    let word = TextHash::of(self.word(words, c.token, position));
                    let before = if self.apart(c.parent) { parent.hash.then(TextHash::of(" ")) } else { parent.hash };
                    // which of several spellings he prefers is known by how often he has written them
                    c.hash = before.then(word);
                    continue;
                }
                c.hash = match parent.joins {
                    0 => parent.hash.then(m.beam.hashes[c.token as usize]),
                    j => TextHash::of(m.beam.rest(m.model, j, c.token)),
                };
                if !m.habits.is_empty() {
                    c.bias = m.beam.bias(&self.hyps, m.model, m.habits, c.token, c.parent);
                }
            }
            // What the habits add is spread over the words for the same syllables; with nothing learned there is nothing to
            // spread, and the sort below puts them in order anyway (only where two scores are exactly equal does the order
            // of the input tell, and those are the same text with the same score).
            if !m.habits.is_empty() {
                keep_shares(&mut list);
            }
            list.sort_unstable_by(|a, b| b.score.total_cmp(&a.score).then(a.token.cmp(&b.token)));
            let first = self.hyps.len();
            let best = list.first().map_or(least, |c| c.score);
            let mut chosen = 0;
            for c in &list {
                if chosen >= width || c.score < (best - bounds.gap).max(least) {
                    break;
                }
                if self.hyps[from..].iter().any(|h| h.hash == c.hash) {
                    continue;
                }
                chosen += 1;
                if let Some(words) = m.words.filter(|_| c.token >= WORD) {
                    self.add_word(position, m, words, c);
                    continue;
                }
                let parent = &self.hyps[c.parent as usize];
                let place = parent.place.then(m.beam.rest(m.model, parent.joins, c.token));
                let h = Hyp { score: c.score, state: None, hash: c.hash, parent: c.parent, token: c.token, node: c.node, joins: 0, end: position, place };
                self.hyps.push(h);
                self.hows.push(c.how);
            }
            if kind == 0 && first < self.hyps.len() {
                least = best - bounds.behind;
            }
            list.clear();
            self.arrived[kind].list = list;
        }
        if self.hyps.len() > from {
            let open = vec![Open { trie: 0, node: Pieces::ROOT, at: position, penalty: 0.0, how: How::default() }];
            self.cells.push(Cell { position, hyps: (from as u32, self.hyps.len() as u32), open });
        }
    }
    /// Adds a word, and a hypothesis for each piece of it before the last one.
    fn add_word<S: Spelling>(&mut self, position: u32, m: &Means<S>, words: &Foreign, c: &Candidate) {
        let text = self.word(words, c.token, position).to_string();
        let mut pieces = Vec::new();
        match self.apart(c.parent) {
            true => m.model.encode(&[" ", &text].concat(), &mut pieces),
            false => m.model.encode(&text, &mut pieces),
        }
        let Some((&last, others)) = pieces.split_last() else { return };
        let place = self.hyps[c.parent as usize].place;
        let h = Hyp { score: c.score, state: None, hash: c.hash, parent: c.parent, token: last, node: c.node, joins: 0, end: position, place: place.then(&text) };
        let mut parent = c.parent;
        for &token in others {
            self.hyps.push(Hyp { score: f32::NEG_INFINITY, hash: TextHash::default(), parent, token, place, ..h });
            self.hows.push(How::default());
            parent = self.hyps.len() as u32 - 1;
        }
        self.hyps.push(Hyp { parent, ..h });
        self.hows.push(How { pieces: others.len() as u8, ..c.how });
    }
    /// The best texts with words of another language in them, at most `most`.
    pub fn mixed<S: Spelling>(&self, m: &Means<S>, most: usize) -> Vec<Mixed> {
        let end = 2 * self.letters.len() as u32;
        let (Some(cell), Some(words)) = (self.cells.last().filter(|c| c.position == end && end > 0), m.words) else { return Vec::new() };
        let found = (cell.hyps.0..cell.hyps.1).filter(|&i| self.hows[i as usize].words > 0);
        found.take(most).filter_map(|i| self.parts(i, m, words)).collect()
    }
    fn parts<S: Spelling>(&self, i: u32, m: &Means<S>, words: &Foreign) -> Option<Mixed> {
        let before = |i: u32| (0..self.hows[i as usize].pieces).fold(self.hyps[i as usize].parent, |p, _| self.hyps[p as usize].parent);
        let mut path = vec![i];
        while self.hyps[before(path[path.len() - 1]) as usize].parent != NONE {
            path.push(before(path[path.len() - 1]));
        }
        let mut parts: Vec<Part> = Vec::new();
        for &i in path.iter().rev() {
            let (h, how, p) = (&self.hyps[i as usize], &self.hows[i as usize], before(i));
            if how.word != NONE {
                let space = if self.apart(p) { " " } else { "" };
                parts.push(Part { text: [space, self.word(words, how.word, h.end)].concat(), code: Vec::new(), ends: vec![h.end as usize / 2] });
                continue;
            }
            let parent = &self.hyps[p as usize];
            let pieces = if parent.joins == 0 { m.pieces } else { &m.beam.joints[parent.joins as usize - 1].pieces };
            let mut code = Vec::new();
            pieces.code(h.node, &mut code);
            let mut ends = self.split(parent.end, h.end, &code)?;
            if parts.last().is_none_or(|p| p.code.is_empty()) {
                parts.push(Part { text: String::new(), code: Vec::new(), ends: Vec::new() });
            }
            let part = parts.last_mut()?;
            part.text.push_str(m.beam.rest(m.model, parent.joins, h.token));
            part.code.append(&mut code);
            part.ends.append(&mut ends);
        }
        Some(Mixed { score: self.hyps[i as usize].score, parts })
    }
    /// Up to which letter each syllable goes that leads from one position to another one.
    fn split(&self, from: u32, to: u32, code: &[u32]) -> Option<Vec<usize>> {
        let Some((&last, rest)) = code.split_last() else { return (from == to).then(Vec::new) };
        self.into.get(to as usize)?.iter().filter(|w| w.1.syllable == last && w.0 >= from).find_map(|w| {
            let mut ends = self.split(from, w.0, rest)?;
            ends.push(to.div_ceil(2) as usize);
            Some(ends)
        })
    }
    /// The ways to correct the letters whose texts have a better score than `floor`, best first, at most `most`.
    pub fn guesses<S: Spelling>(&self, m: &Means<S>, floor: f32, most: usize) -> Vec<Guess> {
        let mut out: Vec<Guess> = Vec::new();
        let end = 2 * self.letters.len() as u32;
        let Some(cell) = self.cells.last().filter(|c| c.position == end && end > 0) else { return out };
        // they are in order already
        for i in (cell.hyps.0..cell.hyps.1).filter(|&i| self.hows[i as usize].kind() == 1 && self.hyps[i as usize].score > floor) {
            if out.len() >= most {
                break;
            }
            let line = m.beam.line(&self.hyps, m.model, m.pieces, i);
            if let Some(repair) = m.slips.repair(&self.letters, &self.into, &line.code)
                && repair.letters.as_bytes() != self.letters
                && !out.iter().any(|g| g.repair.letters == repair.letters)
            {
                out.push(Guess { repair, line });
            }
        }
        out
    }
}

/// Habits tell which of the words with the same letters is meant. They do not make these letters more likely than others.
/// So what they add to some of the words for the same syllables is taken from all of them.
fn keep_shares(list: &mut [Candidate]) {
    let best = list.iter().map(|c| c.score).fold(f32::NEG_INFINITY, f32::max);
    let key = |c: &Candidate| (c.parent, c.node);
    list.sort_unstable_by_key(key);
    for same in list.chunk_by_mut(|a, b| key(a) == key(b)) {
        if same.iter().any(|c| c.bias != 0.0) {
            let (before, after) = same.iter().fold((0.0, 0.0), |(b, a), c| {
                let p = (c.score - best).exp();
                (b + p, a + p * c.bias.exp())
            });
            let more = if before > 0.0 && after > 0.0 { (after / before).ln() } else { 0.0 };
            same.iter_mut().for_each(|c| c.score += c.bias - more);
        }
    }
}
