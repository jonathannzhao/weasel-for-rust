// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What stands in texts that the user has given: which token follows which characters, and how often.
//!
//! The network has read a lot, but not the thesis that somebody is writing. In that, the same terms and turns come again and
//! again. So the network's opinion about the next token is mixed with what the texts have after the same characters: the
//! longer the characters are that have been seen before, and the more often, the more the texts have to say. That is an
//! n-gram model with the network below it instead of shorter and shorter contexts. Nothing has to be trained: the texts are
//! counted, which takes a moment, and they can be taken away again.
//!
//! Only the few tokens that the texts know in a place are touched, so this costs next to nothing beside the network.
use crate::LanguageModel;
use crate::hash::Direct;
use ime_lm::Adviser;
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

/// So many characters before a token are looked at, at most.
pub const ORDER: usize = 6;
/// Of what follows a context, only so many tokens are kept, the most frequent ones.
const FOLLOWERS: usize = 64;
/// Longer texts are not worth a place for what has been seen only once after so many characters.
const LONG: usize = 300_000;
const RARE: usize = 4;
/// Tokens that belong to the subject: at least so often there, that much more often than elsewhere, and not more of them.
const THEME: f32 = 3.0;
const MORE: f32 = 3.0;
const THEMES: usize = 256;

/// How much the texts have to say.
#[derive(Clone, Copy, Debug)]
pub struct Trust {
    /// If the last so many characters have been seen before, and very often: the part that comes from the texts. The first one
    /// is for a place that they do not know: then it is how often the tokens of the subject are there at all.
    pub parts: [f32; ORDER + 1],
    /// What has been seen so many times counts for half of that.
    pub half: f32,
    /// Contexts of this length at most.
    pub order: usize,
    /// How much all of that counts depends on whether somebody is writing the same kind of text now. Each word before the
    /// caret says something about that: this is the logarithm of the odds before anything is known, by how much a word
    /// that speaks for it or against it moves them, and how far they can get.
    pub before: f32,
    pub evidence: f32,
    pub sure: f32,
    /// Words that the texts would have in common with any others, for the estimate of how often each of them is there.
    pub smooth: f32,
}
impl Default for Trust {
    fn default() -> Trust {
        Trust { parts: [0.05, 0.15, 0.3, 0.45, 0.55, 0.6, 0.65], half: 1.0, order: ORDER, before: 0.0, evidence: 0.2, sure: 4.0, smooth: 2000.0 }
    }
}

/// Where the followers of a context are, how many different ones there were, and how often it has been seen.
#[derive(Clone, Copy, Debug)]
struct Span {
    from: u32,
    len: u32,
    kinds: f32,
    total: f32,
}

/// What has been counted.
#[derive(Default)]
pub struct Counts {
    contexts: HashMap<u64, Span, Direct>,
    /// Tokens and how often each of them follows.
    followers: Vec<(u32, f32)>,
    /// Tokens that belong to the subject, and the part that each of them has in all of the texts.
    themes: Vec<(u32, f32)>,
    /// How much more often each token is in these texts than in others, as a logarithm; 0 if nobody knows.
    typical: Vec<f32>,
    /// The characters of each token, the last one first, as many as are needed.
    ends: Vec<Box<[char]>>,
    tokens: usize,
}

/// A context is known by its characters, the last one first, and by how many they are.
#[derive(Clone, Copy, Default)]
struct Key {
    hash: u64,
    len: u64,
}
impl Key {
    fn before(self, c: char) -> Key {
        let h = (self.hash ^ c as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        Key { hash: h ^ h >> 29, len: self.len + 1 }
    }
    fn number(self) -> u64 {
        let h = self.hash.wrapping_mul(0xd6e8_feb8_6659_fd93);
        (h ^ h >> 32) & !7 | self.len
    }
    /// For the last character, the last two, and so on.
    fn all(last: &[char]) -> impl Iterator<Item = u64> {
        last.iter().scan(Key::default(), |k, &c| {
            *k = k.before(c);
            Some(k.number())
        })
    }
}

impl Counts {
    /// `usual`: how often each token is used elsewhere, on any scale; 0 if nobody knows.
    fn new<'t>(model: &dyn LanguageModel, texts: impl Iterator<Item = &'t str>, usual: &[f32], smooth: f32) -> Counts {
        let n = model.num_tokens();
        let ends: Vec<Box<[char]>> = (0..n as u32).map(|t| model.piece(t).chars().rev().take(ORDER).collect()).collect();
        let mut pairs: Vec<(u64, u32)> = Vec::new();
        let mut often = vec![0.0f32; n];
        let (mut spelled, mut last) = (Vec::new(), Vec::new());
        let mut tokens = 0;
        for text in texts {
            last.clear();
            // line breaks are read as spaces, see `ime_lm::Scorer::set_context`
            for (i, line) in text.lines().map(str::trim).filter(|l| !l.is_empty()).enumerate() {
                spelled.clear();
                if i == 0 { model.encode(line, &mut spelled) } else { model.encode(&[" ", line].concat(), &mut spelled) }
                for &t in &spelled {
                    if ends[t as usize].is_empty() {
                        last.clear(); // spelled in bytes
                        continue;
                    }
                    tokens += 1;
                    often[t as usize] += 1.0;
                    pairs.extend(Key::all(&last).map(|k| (k, t)));
                    let mut now: Vec<char> = ends[t as usize].to_vec();
                    now.extend(last.iter().take(ORDER.saturating_sub(now.len())));
                    last = now;
                }
            }
        }
        let everywhere: f32 = usual.iter().sum();
        let known: f32 = often.iter().zip(usual).filter(|(_, u)| **u > 0.0).map(|(c, _)| c).sum();
        let mut typical = vec![0.0; n];
        for ((t, &c), &u) in typical.iter_mut().zip(&often).zip(usual) {
            let usual = u / everywhere;
            if usual > 0.0 {
                *t = ((c + smooth * usual) / ((known + smooth) * usual)).ln();
            }
        }
        let mut themes: Vec<(u32, f32)> = (0..n as u32)
            .map(|t| (t, often[t as usize]))
            .filter(|&(t, c)| c >= THEME && typical[t as usize] > MORE.ln())
            .collect();
        themes.sort_by(|a, b| (b.1 * typical[b.0 as usize]).total_cmp(&(a.1 * typical[a.0 as usize])));
        themes.truncate(THEMES);
        themes.iter_mut().for_each(|t| t.1 /= (tokens as f32).max(1.0));

        pairs.sort_unstable();
        let mut counts = Counts { themes, typical, ends, tokens, ..Default::default() };
        let mut list: Vec<(u32, f32)> = Vec::new();
        for same in pairs.chunk_by(|a, b| a.0 == b.0) {
            let (key, total) = (same[0].0, same.len());
            if total == 1 && tokens > LONG && (key & 7) as usize >= RARE {
                continue;
            }
            list.clear();
            list.extend(same.chunk_by(|a, b| a.1 == b.1).map(|s| (s[0].1, s.len() as f32)));
            let kinds = list.len() as f32;
            if list.len() > FOLLOWERS {
                list.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
                list.truncate(FOLLOWERS);
            }
            let span = Span { from: counts.followers.len() as u32, len: list.len() as u32, kinds, total: total as f32 };
            counts.followers.extend_from_slice(&list);
            counts.contexts.insert(key, span);
        }
        counts
    }
    /// Tokens of the texts.
    pub fn len(&self) -> usize {
        self.tokens
    }
    pub fn is_empty(&self) -> bool {
        self.tokens == 0
    }
    /// How often something followed these characters; of a long text only the end is looked at.
    pub fn seen(&self, text: &[char]) -> f32 {
        let last: Vec<char> = text.iter().rev().take(ORDER).copied().collect();
        Key::all(&last).last().and_then(|k| self.contexts.get(&k)).map_or(0.0, |s| s.total)
    }
    /// How likely it is that a text with these tokens is of the same kind.
    fn resemble(&self, context: &[u32], t: &Trust) -> f32 {
        // a word that comes again and again says it once
        let mut words = context.to_vec();
        words.sort_unstable();
        words.dedup();
        let sum: f32 = words.iter().filter_map(|&t| self.typical.get(t as usize)).sum();
        let odds = (t.before + t.evidence * sum).clamp(-t.sure, t.sure);
        1.0 / (1.0 + (-odds).exp())
    }
}

/// Tells what the texts have to say about what is being written.
pub struct Lessons {
    counts: Rc<Counts>,
    /// How likely it is that such a text is being written now.
    same: Rc<Cell<f32>>,
    pub trust: Trust,
    /// Room for one row, all 0 between two calls, and the tokens that are not.
    mixed: Vec<f32>,
    touched: Vec<u32>,
}
impl Lessons {
    /// Counts what stands in the texts. `usual`: how often each token is used elsewhere, on any scale; 0 if nobody knows.
    pub fn new<'t>(model: &dyn LanguageModel, texts: impl Iterator<Item = &'t str>, usual: &[f32], trust: Trust) -> Lessons {
        let counts = Counts::new(model, texts, usual, trust.smooth);
        let same = 1.0 / (1.0 + (-trust.before).exp());
        Lessons { counts: Rc::new(counts), same: Rc::new(Cell::new(same)), trust, mixed: vec![0.0; model.num_tokens()], touched: Vec::new() }
    }
    pub fn counts(&self) -> &Rc<Counts> {
        &self.counts
    }
    /// How likely it is that such a text is being written, now and whenever it is asked.
    pub fn same(&self) -> &Rc<Cell<f32>> {
        &self.same
    }
    /// Changes the logarithms of probabilities after a text that ends with these characters, the last one first.
    pub fn mix(&mut self, last: &[char], row: &mut [f32]) {
        let c = &*self.counts;
        // From short contexts to long ones: each says how much it leaves to the shorter one, the more kinds of followers it has
        // the more (Witten and Bell). What the shortest one leaves goes to the subject, and from there to the network.
        let (mut left, mut part) = (1.0, self.trust.parts[0]);
        for (i, k) in Key::all(last).take(self.trust.order).enumerate() {
            let Some(s) = c.contexts.get(&k) else { break };
            let list = &c.followers[s.from as usize..][..s.len as usize];
            let pass = s.kinds / (s.total + s.kinds);
            for &t in &self.touched {
                self.mixed[t as usize] *= pass;
            }
            left *= pass;
            for &(t, count) in list {
                let m = &mut self.mixed[t as usize];
                if *m == 0.0 {
                    self.touched.push(t);
                }
                *m += count / (s.total + s.kinds);
            }
            part = self.trust.parts[i + 1] * s.total / (s.total + self.trust.half);
        }
        for &(t, share) in &c.themes {
            let m = &mut self.mixed[t as usize];
            if *m == 0.0 {
                self.touched.push(t);
            }
            *m += left * share;
        }
        let given: f32 = self.touched.iter().map(|&t| self.mixed[t as usize]).sum();
        let part = part * self.same.get();
        let less = (1.0 - part * given.min(1.0)).max(1e-6).ln();
        row.iter_mut().for_each(|x| *x += less);
        for &t in &self.touched {
            let more = std::mem::take(&mut self.mixed[t as usize]) * part;
            let x = &mut row[t as usize];
            *x = (x.exp() + more).ln();
        }
        self.touched.clear();
    }
}
impl Adviser for Lessons {
    fn begin(&mut self, context: &[u32]) {
        self.same.set(self.counts.resemble(context, &self.trust));
    }
    fn advise(&mut self, before: &mut dyn Iterator<Item = u32>, row: &mut [f32]) {
        let mut last: Vec<char> = Vec::with_capacity(ORDER * 2);
        for t in before {
            let end = self.counts.ends.get(t as usize).map_or(&[][..], |e| e);
            if end.is_empty() || last.len() >= ORDER {
                break;
            }
            last.extend_from_slice(end);
        }
        last.truncate(ORDER);
        self.mix(&last, row);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::State;

    /// Each character is a token.
    struct Letters(Vec<char>);
    impl LanguageModel for Letters {
        fn num_tokens(&self) -> usize {
            self.0.len()
        }
        fn piece(&self, token: u32) -> &str {
            const ALL: &str = "甲乙丙丁戊己庚辛 ";
            let from = ALL.char_indices().nth(token as usize).map_or(0, |c| c.0);
            &ALL[from..from + ALL[from..].chars().next().map_or(0, char::len_utf8)]
        }
        fn encode(&self, text: &str, out: &mut Vec<u32>) {
            out.extend(text.chars().filter_map(|c| self.0.iter().position(|x| *x == c)).map(|i| i as u32));
        }
        fn set_context(&mut self, _: &str) {}
        fn context_state(&self) -> State {
            State(0)
        }
        fn context_tail(&self, _: usize, _: &mut Vec<(State, u32)>) {}
        fn child(&self, _: State, _: u32) -> Option<State> {
            None
        }
        fn log_probs(&self, _: State) -> &[f32] {
            &[]
        }
        fn extend(&mut self, _: &[(State, u32)], _: &mut Vec<State>) -> bool {
            false
        }
    }
    fn model() -> Letters {
        Letters("甲乙丙丁戊己庚辛 ".chars().collect())
    }
    fn lessons(text: &str) -> Lessons {
        let trust = Trust { before: 30.0, sure: 30.0, ..Default::default() };
        Lessons::new(&model(), [text].into_iter(), &[1.0; 9], trust)
    }
    /// The probabilities after these characters if the network knows nothing.
    fn after(l: &mut Lessons, text: &str) -> Vec<f32> {
        let last: Vec<char> = text.chars().rev().collect();
        let mut row = vec![(1.0f32 / 9.0).ln(); 9];
        l.mix(&last, &mut row);
        row.iter().map(|x| x.exp()).collect()
    }

    #[test]
    fn what_the_texts_have_there_becomes_likely() {
        let mut l = lessons("甲乙丙\n甲乙丙\n甲乙丙\n甲乙丁\n戊乙己");
        let p = after(&mut l, "辛甲乙");
        assert!((p.iter().sum::<f32>() - 1.0).abs() < 1e-3, "{p:?}");
        assert!(p[2] > p[3] && p[3] > p[5] && p[5] > p[6], "{p:?}");
        // the longer the characters are that are known, the more it says
        assert!(after(&mut l, "甲乙")[2] > after(&mut l, "辛乙")[2]);
        // nothing is known about this place
        let p = after(&mut l, "辛");
        assert!(p.iter().all(|x| (x - 1.0 / 9.0).abs() < 0.02), "{p:?}");
    }
    #[test]
    fn another_kind_of_text_is_left_alone() {
        let mut l = lessons("甲乙丙\n甲乙丙\n甲乙丙\n甲乙丁");
        let more = |l: &mut Lessons| after(l, "甲乙")[2] - 1.0 / 9.0;
        let much = more(&mut l);
        l.same.set(0.1);
        assert!(much > 0.1 && more(&mut l) < much / 5.0);
    }
    #[test]
    fn words_of_the_subject_tell_what_is_being_written() {
        let text = "甲乙".repeat(300);
        let trust = Trust { evidence: 1.0, ..Default::default() };
        let mut l = Lessons::new(&model(), [text.as_str()].into_iter(), &[1.0; 9], trust);
        l.begin(&[0, 1]);
        let same = l.same.get();
        l.begin(&[5, 6]);
        assert!(same > 0.5 && l.same.get() < 0.5, "{same} {}", l.same.get());
    }
    #[test]
    fn a_line_break_is_a_space() {
        let l = lessons("甲乙\n丙丁");
        assert_eq!((l.counts().seen(&['乙', ' ']), l.counts().seen(&['乙', '丙'])), (1.0, 0.0));
        assert_eq!(l.counts().len(), 5);
    }
}
