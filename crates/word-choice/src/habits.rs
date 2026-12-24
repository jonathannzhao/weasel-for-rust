// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What this user chooses. Every choice moves a few weights: one of the word as such, one of the
//! word after the character before it, one of the word after the two characters before it.
//! The score of a word is what the language model says plus these weights.
//!
//! The step is that of a log-linear model: the more surprising the choice, the longer it is.
//! After it the chosen word is first in the same place whatever it was before; how much of that
//! carries over to other places depends on the shares in [`Rates`].
use crate::hash::Direct;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// The characters before a word.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Place {
    /// The last one, and the one before it; '\0' if there is none in the same line.
    pub last: [char; 2],
}
impl Place {
    pub fn after(text: &str) -> Place {
        let mut c = text.chars().rev().take_while(|&c| c != '\n');
        Place { last: [c.next().unwrap_or('\0'), c.next().unwrap_or('\0')] }
    }
    pub fn then(self, text: &str) -> Place {
        let mut c = text.chars().rev();
        match (c.next(), c.next()) {
            (Some(a), Some(b)) => Place { last: [a, b] },
            (Some(a), None) => Place { last: [a, self.last[0]] },
            _ => self,
        }
    }
}

/// How fast to learn.
#[derive(Clone, Copy, Debug)]
pub struct Rates {
    /// Steps for the word as such, after one character, and after two.
    pub steps: [f32; 3],
    /// Who makes up for what is still missing after the step to be the first.
    pub shares: [f32; 3],
    /// Factors for the first of both by the length of the word: which character is meant depends on
    /// the place (的, 得, 地), but a long phrase is the same everywhere.
    pub by_length: [f32; 3],
    /// By how much the chosen word has to lead afterwards.
    pub margin: f32,
    /// The part of what is missing that is taken from the best other word instead.
    pub rival: f32,
    /// Weights halve after so many choices.
    pub half_life: f32,
    /// No weight gets greater than this.
    pub limit: f32,
}
impl Default for Rates {
    fn default() -> Rates {
        Rates { steps: [1.0, 1.0, 1.0], shares: [0.2, 0.4, 0.4], by_length: [1.0, 1.5, 10.0], margin: 0.5, rival: 0.0, half_life: 20_000.0, limit: 12.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Weight {
    value: f32,
    /// When it was changed last.
    at: u32,
}

const MAGIC: &[u8; 8] = b"WRhabi01";
const RECORD: usize = 16;
/// Weights that are kept when there are too many.
const MOST: usize = 200_000;

#[derive(Default)]
pub struct Habits {
    weights: HashMap<u64, Weight, Direct>,
    /// Number of choices so far.
    clock: u32,
    pub rates: Rates,
    file: Option<PathBuf>,
    /// Records that are not in the file yet.
    unsaved: Vec<u8>,
    /// Number of records in the file.
    stored: usize,
    /// How to take back the last choice.
    undo: Vec<(u64, Option<Weight>)>,
    changes: usize,
}
pub(crate) fn mix(word: u64, a: u64, n: u64) -> u64 {
    let x = (word ^ a.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ n << 56).wrapping_mul(0xd6e8_feb8_6659_fd93);
    x ^ x >> 32
}
/// The weights that count for a word. The beginning of a text is a place, too: that is where most
/// messages are typed.
fn keys(place: Place, word: u64) -> [Option<u64>; 3] {
    let [a, b] = place.last.map(|c| c as u64);
    [Some(mix(word, 0, 0)), Some(mix(word, a, 1)), (a != 0).then(|| mix(word, a << 32 | b, 2))]
}

impl Habits {
    /// Goes on with what is in a file, and adds to it. A file that is missing or damaged is as good
    /// as an empty one; as much as can be read is used.
    pub fn open(path: &Path) -> Habits {
        let mut h = Habits::default();
        h.file = Some(path.to_path_buf());
        let mut bytes = Vec::new();
        if File::open(path).and_then(|mut f| f.read_to_end(&mut bytes)).is_err() || !bytes.starts_with(MAGIC) {
            return h;
        }
        for r in bytes[MAGIC.len()..].chunks_exact(RECORD) {
            let key = u64::from_le_bytes(r[..8].try_into().unwrap_or_default());
            let value = f32::from_le_bytes(r[8..12].try_into().unwrap_or_default());
            let at = u32::from_le_bytes(r[12..].try_into().unwrap_or_default());
            if value.is_finite() {
                h.clock = h.clock.max(at);
                h.weights.insert(key, Weight { value, at });
            }
            h.stored += 1;
        }
        if !(bytes.len() - MAGIC.len()).is_multiple_of(RECORD) {
            h.stored = usize::MAX / 2; // half a record: do not add to that
        }
        h
    }
    pub fn len(&self) -> usize {
        self.weights.len()
    }
    pub fn is_empty(&self) -> bool {
        self.weights.is_empty()
    }
    /// Another number if something has been learned, or taken back.
    pub fn changes(&self) -> usize {
        self.changes
    }
    fn now(&self, w: &Weight) -> f32 {
        let age = self.clock.saturating_sub(w.at) as f32;
        if age < 1.0 { w.value } else { w.value * (-age * std::f32::consts::LN_2 / self.rates.half_life).exp() }
    }
    fn get(&self, key: u64) -> f32 {
        self.weights.get(&key).map_or(0.0, |w| self.now(w))
    }
    /// What the user's habits add to the score of a word (given by its hash).
    #[inline]
    pub fn bias(&self, place: Place, word: u64) -> f32 {
        if self.weights.is_empty() {
            return 0.0;
        }
        keys(place, word).iter().flatten().map(|&k| self.get(k)).sum()
    }
    /// How much more likely it is that these letters are meant when those are typed, see `prefer`.
    pub fn preference(&self, typed: u64, meant: u64) -> f32 {
        if self.weights.is_empty() { 0.0 } else { self.get(mix(meant, typed, 3)) }
    }
    /// The user has typed something and chosen a word for it: either for just these letters, or for those that are meant
    /// if some of them went wrong. That is given with the score of the best word for it, and so are the `others` that
    /// might have been meant; all scores contain the preferences. Only the last choice is remembered. Which of the
    /// words for the same letters is the right one is not told here, but with `learn`.
    pub fn prefer(&mut self, typed: u64, (meant, score): (u64, f32), others: &[(u64, f32)]) {
        if others.iter().all(|o| o.1 <= score) {
            return;
        }
        let mut best = f32::NEG_INFINITY;
        for &(other, score) in others {
            let known = self.preference(typed, other);
            if known != 0.0 {
                self.change(mix(other, typed, 3), -known);
            }
            best = best.max(score - known);
        }
        let known = self.preference(typed, meant);
        self.change(mix(meant, typed, 3), (best - score + known).max(0.0) + self.rates.margin - known);
    }
    fn change(&mut self, key: u64, by: f32) {
        self.change_within(key, by, self.rates.limit);
    }
    fn change_within(&mut self, key: u64, by: f32, limit: f32) {
        let old = self.weights.get(&key).copied();
        if !self.undo.iter().any(|u| u.0 == key) {
            self.undo.push((key, old));
        }
        let value = (old.map_or(0.0, |w| self.now(&w)) + by).clamp(-limit, limit);
        self.put(key, Weight { value, at: self.clock });
    }
    /// How often something has happened, which is known by a key of its own. That is forgotten like everything else.
    pub(crate) fn count(&self, key: u64) -> f32 {
        self.get(key)
    }
    pub(crate) fn happened(&mut self, key: u64) {
        self.change_within(key, 1.0, f32::INFINITY);
    }
    fn put(&mut self, key: u64, w: Weight) {
        self.weights.insert(key, w);
        self.changes += 1;
        self.unsaved.extend_from_slice(&key.to_le_bytes());
        self.unsaved.extend_from_slice(&w.value.to_le_bytes());
        self.unsaved.extend_from_slice(&w.at.to_le_bytes());
    }
    /// What is learned from here on is taken back by `undo`.
    pub fn begin(&mut self) {
        self.undo.clear();
    }
    /// The user has chosen `words[chosen]`. Each word comes with its score, habits included; they
    /// are the candidates for the same letters.
    /// `len`: how many characters they have.
    pub fn learn(&mut self, place: Place, words: &[(u64, f32)], chosen: usize, len: usize) {
        self.clock += 1;
        self.changes += 1;
        let Some(&(word, score)) = words.get(chosen) else { return };
        let most = words.iter().map(|w| w.1).fold(f32::NEG_INFINITY, f32::max);
        if !most.is_finite() {
            return;
        }
        let total: f32 = words.iter().map(|w| (w.1 - most).exp()).sum();
        let probability = |s: f32| (s - most).exp() / total;
        // the step
        let (mut steps, mut shares) = (self.rates.steps, self.rates.shares);
        let factor = self.rates.by_length[len.clamp(1, 3) - 1];
        steps[0] *= factor.min(1.5);
        shares[0] *= factor;
        let mut after: Vec<f32> = Vec::with_capacity(words.len());
        for (i, &(w, s)) in words.iter().enumerate() {
            let by = (i == chosen) as u8 as f32 - probability(s);
            let mut moved = 0.0;
            if by.abs() > 1e-3 {
                for (k, step) in keys(place, w).into_iter().zip(steps) {
                    if let Some(k) = k {
                        self.change(k, by * step);
                        moved += by * step;
                    }
                }
            }
            after.push(s + moved);
        }
        // the rest
        let rival = (0..words.len()).filter(|&i| i != chosen && words[i].0 != word).max_by(|&a, &b| after[a].total_cmp(&after[b]));
        let Some(rival) = rival else { return };
        let missing = after[rival] + self.rates.margin - after[chosen];
        if missing > 0.0 && score.is_finite() {
            let there: f32 = keys(place, word).iter().zip(shares).filter(|k| k.0.is_some()).map(|k| k.1).sum();
            let part = self.rates.rival;
            for (i, sign) in [(chosen, 1.0 - part), (rival, -part)] {
                for (k, share) in keys(place, words[i].0).into_iter().zip(shares) {
                    if let Some(k) = k.filter(|_| sign != 0.0) {
                        self.change(k, sign * missing * share / there.max(1e-3));
                    }
                }
            }
        }
    }
    /// Never mind what was learned since `begin`.
    pub fn undo(&mut self) {
        for (key, old) in std::mem::take(&mut self.undo) {
            self.put(key, old.unwrap_or(Weight { value: 0.0, at: self.clock }));
        }
    }
    /// The user does not want to see this word.
    pub fn reject(&mut self, word: u64) {
        self.undo.clear();
        self.clock += 1;
        let limit = self.rates.limit;
        self.change(mix(word, 0, 0), -2.0 * limit);
    }
    /// Writes what has been learned to the file.
    pub fn save(&mut self) -> std::io::Result<()> {
        let Some(path) = self.file.clone() else { return Ok(()) };
        if self.unsaved.is_empty() {
            return Ok(());
        }
        self.stored += self.unsaved.len() / RECORD;
        if self.stored > 2 * self.weights.len() + 10_000 || !path.exists() {
            return self.rewrite(&path);
        }
        File::options().append(true).open(&path)?.write_all(&self.unsaved)?;
        self.unsaved.clear();
        Ok(())
    }
    fn rewrite(&mut self, path: &Path) -> std::io::Result<()> {
        if self.weights.len() > MOST {
            let mut all: Vec<(u64, f32)> = self.weights.iter().map(|(&k, w)| (k, self.now(w).abs())).collect();
            all.select_nth_unstable_by(MOST * 3 / 4, |a, b| b.1.total_cmp(&a.1));
            for (k, _) in &all[MOST * 3 / 4..] {
                self.weights.remove(k);
            }
        }
        let mut bytes = Vec::with_capacity(MAGIC.len() + self.weights.len() * RECORD);
        bytes.extend_from_slice(MAGIC);
        for (k, w) in &self.weights {
            bytes.extend_from_slice(&k.to_le_bytes());
            bytes.extend_from_slice(&w.value.to_le_bytes());
            bytes.extend_from_slice(&w.at.to_le_bytes());
        }
        let new = path.with_extension("new");
        std::fs::write(&new, &bytes)?;
        std::fs::rename(&new, path)?;
        self.stored = self.weights.len();
        self.unsaved.clear();
        Ok(())
    }
}
impl Drop for Habits {
    fn drop(&mut self) {
        let _ = self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash_text;

    fn ranked(h: &Habits, place: &str, words: &[(&str, f32)]) -> Vec<(u64, f32)> {
        words.iter().map(|w| (hash_text(w.0), w.1 + h.bias(Place::after(place), hash_text(w.0)))).collect()
    }
    fn first(words: &[(u64, f32)]) -> usize {
        (0..words.len()).max_by(|&a, &b| words[a].1.total_cmp(&words[b].1)).unwrap()
    }

    #[test]
    fn once_is_enough() {
        let mut h = Habits::default();
        let words = [("张伟", -2.0), ("章威", -9.0), ("张薇", -14.0)];
        let w = ranked(&h, "我找", &words);
        assert_eq!(first(&w), 0);
        h.learn(Place::after("我找"), &w, 2, 2);
        assert_eq!(first(&ranked(&h, "我找", &words)), 2);
        // elsewhere it has come closer, or is first already
        let w = ranked(&h, "和", &words);
        assert!(w[2].1 - w[0].1 > -8.0, "{w:?}");
        h.learn(Place::after("和"), &w, 2, 2);
        for p in ["给", "找", "叫"] {
            h.learn(Place::after(p), &ranked(&h, p, &words), 2, 2);
        }
        assert_eq!(first(&ranked(&h, "请", &words)), 2);
    }
    #[test]
    fn what_was_expected_teaches_nothing() {
        let mut h = Habits::default();
        // the model knows where each of them belongs
        for _ in 0..50 {
            h.learn(Place::after("我"), &ranked(&h, "我", &[("的", -0.1), ("得", -6.0)]), 0, 2);
            h.learn(Place::after("跑"), &ranked(&h, "跑", &[("的", -5.0), ("得", -0.2)]), 1, 2);
        }
        assert_eq!(first(&ranked(&h, "看", &[("的", -2.0), ("得", -1.0)])), 1);
        assert_eq!(first(&ranked(&h, "你", &[("的", -1.0), ("得", -2.0)])), 0);
    }
    #[test]
    fn letters_that_went_wrong() {
        let mut h = Habits::default();
        let (typed, meant, other) = (hash_text("shuibian"), hash_text("suibian"), hash_text("shuibia"));
        let of = |h: &Habits, w: u64| (w, h.preference(typed, w) + if w == typed { -5.0 } else { -8.0 });
        let first = |h: &Habits| if of(h, typed).1 > of(h, meant).1 { typed } else { meant };
        assert_eq!(first(&h), typed);
        // whatever is chosen comes first the next time, and it does not get harder to change that
        for i in 0..50 {
            let (chosen, rest) = if i % 2 == 0 { (meant, typed) } else { (typed, meant) };
            h.prefer(typed, of(&h, chosen), &[of(&h, rest)]);
            assert_eq!(first(&h), chosen, "{i}");
            assert!(h.preference(typed, chosen) < 4.0 && h.preference(typed, rest) == 0.0);
        }
        assert_eq!(h.preference(other, meant), 0.0);
    }
    #[test]
    fn undone_and_rejected() {
        let mut h = Habits::default();
        let words = [("是", -1.0), ("事", -3.0)];
        let before = ranked(&h, "", &words);
        h.begin();
        h.learn(Place::default(), &before, 1, 2);
        assert_ne!(ranked(&h, "", &words), before);
        h.undo();
        assert_eq!(ranked(&h, "", &words), before);
        h.reject(hash_text("是"));
        assert_eq!(first(&ranked(&h, "", &words)), 1);
    }
    #[test]
    fn kept_in_a_file() {
        let path = std::env::temp_dir().join(format!("habits-{}.bin", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let words = [("实施", -1.0), ("事实", -2.0), ("试试", -3.0)];
        let mut h = Habits::open(&path);
        for i in 0..3000 {
            let place = Place::after(["在", "的", "我们"][i % 3]);
            let w: Vec<(u64, f32)> = words.iter().map(|w| (hash_text(w.0), w.1 + h.bias(place, hash_text(w.0)))).collect();
            h.learn(place, &w, i * 7 % 3, 2);
            if i % 5 == 0 {
                h.save().unwrap();
            }
        }
        let expected = ranked(&h, "我们", &words);
        drop(h);
        // a crash while writing leaves half a record
        File::options().append(true).open(&path).unwrap().write_all(&[1, 2, 3]).unwrap();
        let again = Habits::open(&path);
        for (a, b) in ranked(&again, "我们", &words).iter().zip(&expected) {
            assert!((a.1 - b.1).abs() < 1e-3, "{a:?} {b:?}");
        }
        assert!(std::fs::metadata(&path).unwrap().len() < 400_000);
        std::fs::remove_file(&path).unwrap();
    }
}
