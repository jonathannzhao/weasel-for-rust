// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Somebody who knows what he wants to write: types the letters, looks for it among the candidates, turns pages,
//! chooses. All of it goes through the interface that a front end uses, one key after the other.
use crate::bank::Word;
use crate::clumsy::Letters;
use rime_core::candidate::{Candidate, CandRef};
use rime_core::composition::Menu;
use rime_core::key::{KeyEvent, XK_0, XK_Escape, XK_Page_Down, XK_space};
use rime_core::session::Session;
use rime_core::sym;
use std::hint::black_box;
use std::rc::Rc;
use std::time::Instant;

/// He gives up on the whole and writes it piece by piece if it is not among so many.
pub const PATIENCE: usize = 100;
/// A piece he has to find, however long it takes; what is not even there cannot be typed.
const DEEPEST: usize = 3000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Habit {
    /// One word after the other.
    Words,
    /// As much as there is up to the next punctuation mark, twelve characters at most.
    Phrases,
    /// One character after the other.
    Characters,
    /// Words of two to four characters by the beginning of each syllable.
    Initials,
}
impl Habit {
    pub const ALL: [Habit; 4] = [Habit::Words, Habit::Phrases, Habit::Characters, Habit::Initials];
    pub fn name(self) -> &'static str {
        match self {
            Habit::Words => "a",
            Habit::Phrases => "b",
            Habit::Characters => "c",
            Habit::Initials => "d",
        }
    }
    /// What is typed at once, in the order of the text.
    pub fn units(self, run: &[Word]) -> Vec<Word> {
        match self {
            Habit::Words => run.to_vec(),
            Habit::Phrases => crate::corpus::phrases(run),
            Habit::Characters => {
                let chars = run.iter().flat_map(|w| w.text.char_indices().zip(&w.syllables).map(|((i, c), s)| (w.at + i, c, s)));
                chars.map(|(at, c, s)| Word { at, text: c.to_string(), syllables: vec![s.clone()] }).collect()
            }
            Habit::Initials => {
                let words = run.iter().filter(|w| w.syllables.len() > 1);
                words.map(|w| Word { syllables: w.syllables.iter().map(|s| initial(s).into()).collect(), ..w.clone() }).collect()
            }
        }
    }
}
/// zh, ch and sh are one initial; a syllable without one is known by its first letter.
fn initial(syllable: &str) -> &str {
    let n = if syllable.starts_with(['z', 'c', 's']) && syllable[1..].starts_with('h') { 2 } else { 1 };
    &syllable[..n]
}

/// Candidates by where they come from.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Front {
    /// In the user dictionary, but never chosen: imported, or part of something that was written.
    pub never: u32,
    pub chosen: u32,
    /// From the dictionary of the schema, or put together from several words.
    pub system: u32,
}
/// How often a candidate was chosen before; `None` if it is not from the user dictionary.
pub fn choices(c: &CandRef) -> Option<i32> {
    let all = Candidate::genuine_all(c);
    let own = all.iter().filter(|c| c.ty.get() == sym!("user_phrase")).filter_map(|c| c.as_phrase());
    own.map(|p| p.entry.commit_count).max()
}

/// How it went with one word or phrase.
#[derive(Clone, Debug, Default)]
pub struct Outcome {
    /// Counted from 1; 0 if the whole is not among the first `PATIENCE`.
    pub rank: u32,
    /// Page turns, over all pieces.
    pub pages: u32,
    pub keys: u32,
    pub pieces: u32,
    /// Characters of the first candidate that are right.
    pub right: u32,
    /// What stands in front of it, if it is there as a whole.
    pub front: Front,
    /// The first candidate was put together from several words.
    pub composed: bool,
    /// There is no way to type it.
    pub failed: bool,
}

pub struct Typist {
    session: Session,
    page_size: usize,
    /// The letters come all together and candidates are chosen without turning pages: when only the result counts and
    /// not the time. The engine finds the same then, if it had time enough for each key.
    pub at_once: bool,
    written: String,
    /// Nanoseconds for each key, with everything that a front end asks for after it.
    pub times: Vec<u32>,
    /// What the engine does after the answer to a key and before a new word, when nobody waits for it.
    pub idle: Vec<u32>,
    /// Something else came out than what was chosen; must stay 0.
    pub mistakes: usize,
}

struct Look {
    whole: Option<usize>,
    /// Position and characters of the longest candidate that the rest begins with.
    piece: Option<(usize, usize)>,
    /// Time for the candidates of each page.
    pages: Vec<u32>,
}

impl Typist {
    pub fn new(session: Session) -> Typist {
        let page_size = session.schema().page_size;
        Typist { session, page_size, at_once: false, written: String::new(), times: Vec::new(), idle: Vec::new(), mistakes: 0 }
    }
    fn rest(&mut self) {
        /// Far more steps than an answer needs: an engine that wants more will never be done.
        const STEPS: usize = 1000;
        let begin = Instant::now();
        self.mistakes += (0..STEPS).all(|_| self.session.prepare()) as usize;
        self.idle.push(nanoseconds(begin));
    }
    /// `more`: time that was spent on the answer in advance.
    fn press(&mut self, code: u32, more: u32) {
        self.act(more, |s| _ = s.process_key(KeyEvent::new(code, 0)));
    }
    fn act(&mut self, more: u32, action: impl FnOnce(&Session)) {
        let begin = Instant::now();
        action(&self.session);
        self.session.take_commit_with(|t| self.written.push_str(t));
        black_box(self.session.status_bits());
        let c = self.session.context();
        for x in c.menu.iter().flat_map(|m| &m.candidates) {
            x.with_text(|t| _ = black_box(t.len()));
            x.with_comment(|t| _ = black_box(t.len()));
        }
        drop(c);
        self.times.push(nanoseconds(begin).saturating_add(more));
        // with all letters there, nothing has to be got ready but what stands before the next unit, and `write` does that
        if !self.at_once {
            self.rest();
        }
    }
    fn menu(&self) -> Option<Rc<Menu>> {
        self.session.active().menu()
    }
    /// `ends[i]`: where character i of the rest ends in the input; `vague`: so many letters more or less are right as
    /// well, except for the last one.
    fn look(&self, menu: &Menu, rest: &str, ends: &[usize], vague: usize) -> Look {
        let mut found = Look { whole: None, piece: None, pages: Vec::new() };
        for i in 0..DEEPEST {
            if i % self.page_size == 0 {
                if i >= PATIENCE && found.piece.is_some() {
                    break;
                }
                let begin = Instant::now();
                menu.prepare(i + self.page_size);
                found.pages.push(nanoseconds(begin));
            }
            let Some(c) = menu.get(i) else { break };
            let (text, end) = (c.text_str(), c.end.get());
            if !rest.starts_with(text) || text.is_empty() {
                continue;
            }
            let n = text.chars().count();
            if ends[n - 1].abs_diff(end) > if n == ends.len() { 0 } else { vague } {
                continue;
            }
            if n == ends.len() {
                found.whole = Some(i);
                break;
            }
            if found.piece.is_none_or(|p| p.1 < n) {
                found.piece = Some((i, n));
            }
        }
        found
    }
    /// The program tells the engine no more than this of what stands before the caret.
    fn tell(&self, before: &str) {
        const MOST: usize = 64; // units of UTF-16, as in weasel-ipc
        let mut units = 0;
        let told = before.char_indices().rev().take_while(|c| {
            units += c.1.len_utf16();
            units <= MOST
        });
        let from = told.last().map_or(before.len(), |c| c.0);
        self.session.set_text_before(Some(&before[from..]));
    }
    /// Types these letters after a text and looks at which place a word is among the candidates, counted from 1; 0 if it is not
    /// there. Nothing is chosen.
    pub fn look_for(&mut self, word: &str, letters: &str, before: &str) -> u32 {
        self.tell(before);
        self.rest();
        if self.at_once {
            self.act(0, |s| s.active().set_input(letters));
        } else {
            letters.bytes().for_each(|b| self.press(b as u32, 0));
        }
        let found = self.menu().and_then(|menu| (0..PATIENCE).map_while(|i| menu.get(i)).position(|c| c.text_str() == word));
        self.session.clear_composition();
        found.map_or(0, |i| i as u32 + 1)
    }
    fn in_front(&self, index: usize) -> Front {
        let mut front = Front::default();
        for c in self.menu().iter().flat_map(|m| (0..index).map_while(|i| m.get(i))) {
            match choices(&c) {
                Some(n) if n > 0 => front.chosen += 1,
                Some(_) => front.never += 1,
                None => front.system += 1,
            }
        }
        front
    }
    fn choose(&mut self, index: usize, pages: &[u32]) -> u32 {
        let page = index / self.page_size;
        if self.at_once {
            self.act(0, |s| _ = s.active().select(index));
            return page as u32;
        }
        for p in 1..=page {
            self.press(XK_Page_Down, pages.get(p).copied().unwrap_or(0));
        }
        self.press(if index == 0 { XK_space } else { XK_0 + (index % self.page_size) as u32 + 1 }, 0);
        page as u32
    }
    /// Writes one word or phrase into a document that has `before` in front of the caret, with these letters. `first`
    /// sees the first page as it is before anything is chosen.
    pub fn write(&mut self, unit: &Word, letters: &Letters, before: &str, first: impl FnOnce(&[CandRef])) -> Outcome {
        self.tell(before);
        self.rest();
        let mut out = Outcome::default();
        self.written.clear();
        let (ends, end) = (&letters.ends, letters.typed.len());
        if self.at_once {
            #[cfg(feature = "haste")]
            if !letters.shares.is_empty() {
                let e = self.session.active();
                e.env.choosers().iter().for_each(|c| c.borrow_mut().suppose_haste(&letters.typed, &letters.shares));
            }
            self.act(0, |s| s.active().set_input(&letters.typed));
        } else {
            letters.typed.bytes().for_each(|b| self.press(b as u32, 0));
        }
        if let Some(menu) = self.menu() {
            let page: Vec<CandRef> = (0..self.page_size).map_while(|i| menu.get(i)).collect();
            if let Some(c) = page.first() {
                let whole = c.end.get() == end;
                out.right = unit.syllables.len().saturating_sub(distance(c.text_str(), &unit.text)) as u32;
                out.composed = whole && Candidate::genuine(c).ty.get() == sym!("sentence");
            }
            first(&page);
        }
        let (mut rest, mut done) = (unit.text.as_str(), 0);
        while done < ends.len() {
            let look = self.menu().map(|m| self.look(&m, rest, &ends[done..], letters.vague));
            let Some((look, (index, n))) = look.and_then(|l| {
                let choice = l.whole.map(|i| (i, ends.len() - done)).or(l.piece)?;
                Some((l, choice))
            }) else {
                out.failed = true;
                break;
            };
            if done == 0 && look.whole.is_some_and(|i| i < PATIENCE) {
                out.rank = index as u32 + 1;
                out.front = self.in_front(index);
            }
            out.pages += self.choose(index, &look.pages);
            out.pieces += 1;
            done += n;
            rest = rest.char_indices().nth(n).map_or("", |(at, _)| &rest[at..]);
        }
        if out.failed {
            self.press(XK_Escape, 0);
            self.session.clear_composition();
        } else if self.written != unit.text || self.session.active().is_composing() {
            self.mistakes += 1;
            self.session.clear_composition();
        }
        out.keys = end as u32 + out.pages + out.pieces + out.failed as u32;
        out
    }
}

fn nanoseconds(since: Instant) -> u32 {
    since.elapsed().as_nanos().min(u32::MAX as u128) as u32
}

/// How many characters have to be put in, taken out or replaced to get from one text to the other.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut diagonal = std::mem::replace(&mut row[0], i + 1);
        for (k, y) in b.iter().enumerate() {
            let best = (diagonal + (x != *y) as usize).min(row[k] + 1).min(row[k + 1] + 1);
            diagonal = std::mem::replace(&mut row[k + 1], best);
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distances() {
        for (a, b, d) in [("", "", 0), ("一二三", "一二三", 0), ("一二", "一二三", 1), ("一三三", "一二三", 1), ("二三", "一二三", 1), ("四五六", "一二三", 3)] {
            assert_eq!(distance(a, b), d, "{a} {b}");
        }
    }
    #[test]
    fn initials() {
        assert_eq!(["zhong", "shi", "chu", "zi", "an", "er", "guo", "yi"].map(initial), ["zh", "sh", "ch", "z", "a", "e", "g", "y"]);
    }
    #[test]
    fn habits_cut_the_same_run_differently() {
        let w = |at: usize, t: &str, s: &str| Word { at, text: t.into(), syllables: s.split('\'').map(str::to_string).collect() };
        let run = [w(3, "我们", "wo'men"), w(9, "去", "qu"), w(12, "吃饭", "chi'fan")];
        let show = |h: Habit| h.units(&run).iter().map(|u| format!("{}{}/{}", u.at, u.text, u.syllables.join("'"))).collect::<Vec<_>>().join(" ");
        assert_eq!(show(Habit::Words), "3我们/wo'men 9去/qu 12吃饭/chi'fan");
        assert_eq!(show(Habit::Phrases), "3我们去吃饭/wo'men'qu'chi'fan");
        assert_eq!(show(Habit::Characters), "3我/wo 6们/men 9去/qu 12吃/chi 15饭/fan");
        assert_eq!(show(Habit::Initials), "3我们/w'm 12吃饭/ch'f");
    }
}
