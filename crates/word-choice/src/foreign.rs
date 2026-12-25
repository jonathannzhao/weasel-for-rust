// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Foreign of other languages among Chinese ones. People type them letter by letter and expect them to be understood without
//! telling before that now comes something else: "woyongwindows" is 我用Windows.
//!
//! How likely is such a word in some place? The model has read Chinese texts, with only few of these words, and spells them in
//! pieces. How likely it is that anything but Chinese comes next, it knows well; which word that is, better tell counts:
//! of texts of others, and of what this user has written. The first piece is what both know something about. On sentences that
//! were not used for counting, the logarithms of the probabilities were -12.96 for the model alone (which would have to read
//! 2.7 pieces for that), -13.98 for "something else" and the counts, -13.20 for the first piece and the counts, and -12.73
//! for the mean of the last two, which is taken here (`examples/latin.rs`).
//!
//! One word out of twelve is not known to anybody. Whether letters look like one, the known words tell: how often each letter
//! comes after the two before it.
use crate::LanguageModel;
use crate::hash::Direct;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Tokens from here on are words, not pieces of the model; and from there on words that nobody knows: they are the letters
/// from some position on.
pub(crate) const WORD: u32 = 1 << 24;
pub(crate) const UNKNOWN: u32 = 1 << 25;
/// Words that nobody knows are not shorter; and they are looked for only up to this length.
const SHORTEST: usize = 3;
const LETTERS: usize = 27;
const NONE: u32 = u32::MAX;
const LONGEST: usize = 24;
/// A word of a text counts as if it had been typed so often at most.
const GIVEN: f32 = 5.0;
/// Of the first words of a user nothing much follows yet.
const FIRST: f32 = 200.0;

struct Word {
    /// Where it is in the texts.
    at: u32,
    len: u16,
    /// The piece that it begins with.
    first: u32,
    /// How often others have written it, and this user; and how often it is in texts that he has given.
    count: f32,
    own: f32,
    given: f32,
    /// Another one with the same letters.
    next: u32,
}

/// All words that are known, and how often they are written.
#[derive(Default)]
pub struct Foreign {
    texts: String,
    list: Vec<Word>,
    /// By their letters, the last one first.
    known: HashMap<u64, u32, Direct>,
    /// Pieces of the model that are neither Chinese nor anything else but letters.
    latin: Vec<u32>,
    /// How often words begin with a piece.
    begins: HashMap<u32, (f32, f32)>,
    total: (f32, f32),
    /// How many different words the user has written.
    kinds: f32,
    /// The logarithm of the probability of each letter after two others, where 0 is the beginning or the end.
    letters: Vec<f32>,
    /// The logarithm of the probability that a word is not known.
    pub unknown: f32,
    file: Option<PathBuf>,
    changed: bool,
}
fn next_hash(hash: u64, letter: u8) -> u64 {
    let x = (hash ^ letter as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    x ^ x >> 29
}
/// 0 is for what is no letter.
fn number(letter: u8) -> usize {
    let l = letter.to_ascii_lowercase();
    if l.is_ascii_lowercase() { (l - b'a') as usize + 1 } else { 0 }
}
fn hash(letters: &str) -> u64 {
    letters.bytes().rev().fold(0, next_hash)
}

impl Foreign {
    /// `lines`: a word in each line, how often it is written, and its letters if they are not simply those of the word in
    /// lower case ("A股", 12, "agu"), with tabs in between. `file`: the user's own words, which will be written there as well.
    pub fn new(model: &dyn LanguageModel, lines: &str, file: Option<&Path>) -> Foreign {
        let mut w = Foreign::default();
        w.file = file.map(Path::to_path_buf);
        let is_latin = |t: &u32| {
            let piece = model.piece(*t).trim_start();
            !piece.is_empty() && piece.bytes().all(|b| b.is_ascii_alphabetic())
        };
        w.latin = (0..model.num_tokens() as u32).filter(is_latin).collect();
        for l in lines.lines() {
            w.read_line(model, l, false);
        }
        let own = file.and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
        for l in own.lines() {
            w.read_line(model, l, true);
        }
        w.learn_letters();
        w.unknown = -2.0;
        w
    }
    fn learn_letters(&mut self) {
        let mut counts = vec![0.0f32; LETTERS * LETTERS * LETTERS];
        for w in &self.list {
            let text = &self.texts[w.at as usize..w.at as usize + w.len as usize];
            if text.bytes().all(|b| b.is_ascii_alphabetic()) {
                let (mut a, mut b) = (0, 0);
                for l in text.bytes().map(number).chain([0]) {
                    counts[(a * LETTERS + b) * LETTERS + l] += 1.0;
                    (a, b) = (b, l);
                }
            }
        }
        // where there are few words, the letter before counts, and then any letter
        let sum = |f: &dyn Fn(usize) -> usize| -> Vec<f32> {
            let mut s = vec![0.0; LETTERS * LETTERS];
            counts.iter().enumerate().for_each(|(i, c)| s[f(i)] += c);
            s
        };
        let two = sum(&|i| i % (LETTERS * LETTERS));
        let one = sum(&|i| i % LETTERS);
        let all: f32 = one.iter().sum::<f32>();
        const FEW: f32 = 5.0;
        self.letters = (0..counts.len())
            .map(|i| {
                let (l, pair, first) = (i % LETTERS, i % (LETTERS * LETTERS), i / LETTERS * LETTERS);
                let single = (one[l] + 1.0) / (all + LETTERS as f32);
                let begin = pair / LETTERS * LETTERS;
                let after_one = (two[pair] + FEW * single) / (two[begin..begin + LETTERS].iter().sum::<f32>() + FEW);
                ((counts[i] + FEW * after_one) / (counts[first..first + LETTERS].iter().sum::<f32>() + FEW)).ln()
            })
            .collect();
    }
    /// Where words that nobody knows may begin if they end with the last one of these letters, and how likely it is for a word
    /// to look like that, as a logarithm.
    pub(crate) fn unknown_ending(&self, letters: &[u8]) -> Vec<(usize, f32)> {
        let n = letters.len();
        let long = letters.iter().rev().take(LONGEST).take_while(|l| l.is_ascii_lowercase()).count();
        if long < SHORTEST || self.letters.is_empty() {
            return Vec::new();
        }
        let at = |a: usize, b: usize, c: usize| self.letters[(a * LETTERS + b) * LETTERS + c];
        let l = |i: usize| number(letters[i]);
        // the end, and before it each letter that has two others of the word before it
        let mut rest = at(l(n - 2), l(n - 1), 0);
        let mut out = Vec::new();
        for from in (n - long..n - 2).rev() {
            rest += at(l(from), l(from + 1), l(from + 2));
            if from + SHORTEST <= n {
                out.push((from, self.unknown + at(0, 0, l(from)) + at(0, l(from), l(from + 1)) + rest));
            }
        }
        out
    }
    fn read_line(&mut self, model: &dyn LanguageModel, line: &str, own: bool) {
        let mut f = line.trim_start_matches('\u{feff}').split('\t');
        let (Some(text), Some(n)) = (f.next(), f.next().and_then(|n| n.trim().parse::<f32>().ok())) else { return };
        let letters = f.next().map_or_else(|| text.to_ascii_lowercase(), |l| l.trim().to_string());
        if n > 0.0 && n.is_finite() {
            self.add(model, text, &letters, if own { (0.0, n) } else { (n, 0.0) });
        }
    }
    fn add(&mut self, model: &dyn LanguageModel, text: &str, letters: &str, more: (f32, f32)) {
        if !(2..=LONGEST).contains(&letters.len()) || !letters.bytes().all(|b| b.is_ascii_lowercase()) || text.is_empty() || text.len() > 64 {
            return;
        }
        let key = hash(letters);
        let known = self.same(key).find(|&i| self.text(i) == text);
        let i = known.unwrap_or_else(|| {
            let mut pieces = Vec::new();
            model.encode(text, &mut pieces);
            let at = self.texts.len() as u32;
            self.texts.push_str(text);
            let i = self.list.len() as u32;
            let next = self.known.insert(key, i).unwrap_or(NONE);
            self.list.push(Word { at, len: text.len() as u16, first: pieces.first().copied().unwrap_or(0), count: 0.0, own: 0.0, given: 0.0, next });
            i
        });
        let w = &mut self.list[i as usize];
        self.kinds += (w.own == 0.0 && more.1 > 0.0) as u8 as f32;
        for (to, by) in [(&mut w.count, more.0), (&mut w.own, more.1)] {
            *to += by;
        }
        let b = self.begins.entry(w.first).or_default();
        *b = (b.0 + more.0, b.1 + more.1);
        self.total = (self.total.0 + more.0, self.total.1 + more.1);
    }
    fn same(&self, key: u64) -> impl Iterator<Item = u32> + '_ {
        let first = self.known.get(&key).copied();
        std::iter::successors(first, |&i| Some(self.list[i as usize].next).filter(|&n| n != NONE))
    }
    pub fn len(&self) -> usize {
        self.list.len()
    }
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
    pub(crate) fn text(&self, word: u32) -> &str {
        let w = &self.list[word as usize];
        &self.texts[w.at as usize..w.at as usize + w.len as usize]
    }
    /// The words that end with the last one of these letters, and where each begins.
    pub(crate) fn ending(&self, letters: &[u8]) -> impl Iterator<Item = (usize, u32)> + '_ {
        let n = letters.len();
        let mut key = 0;
        let mut keys = [0; LONGEST + 1];
        let mut long = 0;
        for &l in letters.iter().rev().take(LONGEST).take_while(|l| l.is_ascii_lowercase()) {
            key = next_hash(key, l);
            long += 1;
            keys[long] = key;
        }
        (2..=long).flat_map(move |len| self.same(keys[len]).map(move |i| (n - len, i)))
    }
    /// How likely one of these words is to begin with something, as often as others and the user have written that.
    fn share(&self, (count, own): (f32, f32)) -> f32 {
        let trust = self.total.1 / (self.total.1 + self.kinds + FIRST);
        (1.0 - trust) * count / self.total.0.max(1.0) + trust * own / self.total.1.max(1.0)
    }
    /// How likely the model finds it that anything but Chinese comes next.
    pub(crate) fn mass(&self, row: &[f32]) -> f32 {
        self.latin.iter().map(|&t| row[t as usize].exp()).sum()
    }
    /// The logarithm of the probability of a word where the model expects `row`, `mass` of which are such words.
    pub(crate) fn score(&self, word: u32, row: &[f32], mass: f32) -> f32 {
        let w = &self.list[word as usize];
        let begin = self.share(self.begins.get(&w.first).copied().unwrap_or_default());
        let known = 0.5 * mass + 0.5 * row[w.first as usize].exp() / begin.max(1e-9);
        self.share((w.count, w.own)).max(1e-12).ln() + known.max(1e-30).ln()
    }
    /// The greatest `score` can be, whatever the row: the mass is at most 1 and so is the probability of the first piece,
    /// of which `score` takes half. A hair is added for rounding. So a row need not be read if even this is too little.
    pub(crate) fn reaches(&self, word: u32) -> f32 {
        let w = &self.list[word as usize];
        let begin = self.share(self.begins.get(&w.first).copied().unwrap_or_default()).max(1e-9);
        let known = 0.5 * (1.0 + 1.0 / begin) * 1.000_001;
        self.share((w.count, w.own)).max(1e-12).ln() + known.max(1e-30).ln()
    }
    /// Learns the words of a text of the user, once. They are not written to the file with his words.
    pub fn read(&mut self, model: &dyn LanguageModel, text: &str) {
        let mut found: HashMap<&str, f32> = HashMap::new();
        for w in text.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| w.len() > 1 && w.bytes().all(|b| b.is_ascii_alphabetic())) {
            *found.entry(w).or_default() += 1.0;
        }
        let mut found: Vec<(&str, f32)> = found.into_iter().collect();
        found.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
        for (w, n) in found {
            // in the long run what is typed counts more
            let n = n.min(GIVEN);
            self.add(model, w, &w.to_ascii_lowercase(), (0.0, n));
            let last = self.same(hash(&w.to_ascii_lowercase())).find(|&i| self.text(i) == w);
            if let Some(i) = last {
                self.list[i as usize].given += n;
            }
        }
    }
    /// The user has written this word.
    pub fn say(&mut self, model: &dyn LanguageModel, text: &str, letters: &str) {
        self.add(model, text, letters, (0.0, 1.0));
        self.changed = true;
    }
    /// Has anybody written it?
    pub(crate) fn knows(&self, letters: &[u8]) -> bool {
        self.known.contains_key(&letters.iter().rev().fold(0, |h, &l| next_hash(h, l)))
    }
    /// Writes the user's words to the file.
    pub fn save(&mut self) -> std::io::Result<()> {
        let Some(file) = self.file.as_ref().filter(|_| self.changed) else { return Ok(()) };
        let mut own: Vec<(f32, &str)> = (0..self.list.len()).map(|i| (self.list[i].own - self.list[i].given, self.text(i as u32))).filter(|w| w.0 > 0.0).collect();
        own.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(b.1)));
        let lines: String = own.iter().filter(|w| w.1.bytes().all(|b| b.is_ascii())).map(|(n, t)| format!("{t}\t{n}\n")).collect();
        let new = file.with_extension("new");
        std::fs::write(&new, lines)?;
        std::fs::rename(&new, file)?;
        self.changed = false;
        Ok(())
    }
}
impl Drop for Foreign {
    fn drop(&mut self) {
        let _ = self.save();
    }
}
