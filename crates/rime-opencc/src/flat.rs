// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The whole conversion flattened to one entry per code point.
//!
//! Where no phrase of any stage can apply to a word, converting it is converting its
//! characters one by one, and that result is computed at load time. Everything else is left to
//! the dictionaries: this module only ever answers when it is certain.

use crate::bytes::{Reader, Writer};
use crate::lex::Lex;
use crate::matcher::Matcher;
use std::collections::HashMap;

/// Low bits: the character after all conversion steps, 0 when it stays itself.
const TARGET: u32 = (1 << 21) - 1;
/// Some adjacent pair starting with this character may match a phrase.
const PAIR_FIRST: u32 = 1 << 22;
/// Not expressible per character (normalization, description sequences, longer replacements).
const COMPLEX: u32 = 1 << 23;
/// Some dictionary has a key starting here. An entry of 0 means the character is inert.
const KEY: u32 = 1 << 24;

const PAGES: usize = 0x1100;

pub struct Flat {
    /// A fixed size spares a bounds check on the hottest lookup.
    pages: Box<[u16; PAGES]>,
    blocks: Vec<[u32; 256]>,
    /// Open addressing set of character pairs, 0 is empty.
    pairs: Vec<u64>,
    shift: u32,
}

/// What the table knows about a piece of text.
pub enum Scan {
    /// No character of it is involved in any dictionary.
    Inert,
    /// Character by character: whether any of them changes.
    Simple { changed: bool },
    Fallback,
}

/// One dictionary application: its matcher and the files it is made of.
pub struct Stage<'a> {
    pub matcher: &'a Matcher,
    pub dicts: Vec<&'a Lex>,
}

#[inline]
fn pair_key(a: char, b: char) -> u64 {
    (u64::from(a) << 21 | u64::from(b)) + 1
}

/// `Some` when the one-character word converts to exactly one character in this dictionary.
fn step(dict: &Matcher, c: char) -> Option<char> {
    let mut buf = [0; 4];
    let s: &str = c.encode_utf8(&mut buf);
    let Some(m) = dict.exact(s) else { return Some(c) };
    if m.count() == 0 {
        return Some(c);
    }
    let mut chars = m.first().chars();
    match (chars.next(), chars.next()) {
        (Some(to), None) if to != '\0' => Some(to),
        _ => None,
    }
}

impl Flat {
    #[inline]
    fn get(&self, c: char) -> u32 {
        let c = c as usize;
        self.blocks[usize::from(self.pages[c >> 8])][c & 255]
    }

    fn entry(&mut self, c: char) -> &mut u32 {
        let c = c as usize;
        if self.pages[c >> 8] == 0 {
            self.pages[c >> 8] = self.blocks.len() as u16;
            self.blocks.push([0; 256]);
        }
        &mut self.blocks[usize::from(self.pages[c >> 8])][c & 255]
    }

    #[inline]
    fn has_pair(&self, a: char, b: char) -> bool {
        let key = pair_key(a, b);
        let mask = self.pairs.len() - 1;
        let mut i = (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> self.shift) as usize;
        loop {
            match self.pairs[i] {
                0 => return false,
                k if k == key => return true,
                _ => i = (i + 1) & mask,
            }
        }
    }

    pub fn build(normalization: &[Stage], segmentation: Option<&Stage>, chain: &[Stage]) -> Flat {
        let mut flat = Flat { pages: Box::new([0; PAGES]), blocks: vec![[0; 256]], pairs: Vec::new(), shift: 0 };
        // Every character that starts a key anywhere.
        let mut firsts = Vec::new();
        for stage in normalization.iter().chain(segmentation).chain(chain) {
            for lex in &stage.dicts {
                for (key, _) in lex.entries() {
                    if let Some(c) = key.chars().next() {
                        let e = flat.entry(c);
                        if *e == 0 {
                            *e = KEY;
                            firsts.push(c);
                        }
                    }
                }
            }
        }
        for c in '\u{2FF0}'..='\u{2FFF}' {
            *flat.entry(c) |= COMPLEX;
        }
        // Normalization only applies to whole text, not to words, so it is never flattened.
        for stage in normalization {
            for lex in &stage.dicts {
                for (key, _) in lex.entries() {
                    let mut chars = key.chars();
                    if let (Some(c), None) = (chars.next(), chars.next()) {
                        *flat.entry(c) |= COMPLEX;
                    }
                }
            }
        }

        // Walk the chain: before each stage, record which original characters can make up the
        // start of one of its phrases.
        let mut now: Vec<char> = firsts.clone();
        let mut pairs = Vec::new();
        for (k, stage) in chain.iter().enumerate() {
            // The segmentation and normalization see the text before the first stage.
            let phrased: Vec<&Lex> = if k == 0 {
                normalization.iter().chain(segmentation).chain(Some(stage)).flat_map(|s| s.dicts.iter().copied()).collect()
            } else {
                stage.dicts.clone()
            };
            collect_pairs(&phrased, &firsts, &now, &mut pairs);
            for (c, cur) in firsts.iter().zip(&mut now) {
                match step(stage.matcher, *cur) {
                    Some(to) => *cur = to,
                    None => *flat.entry(*c) |= COMPLEX,
                }
            }
        }
        if chain.is_empty() {
            let phrased: Vec<&Lex> = normalization.iter().chain(segmentation).flat_map(|s| s.dicts.iter().copied()).collect();
            collect_pairs(&phrased, &firsts, &now, &mut pairs);
        }
        for (&c, &to) in firsts.iter().zip(&now) {
            if to != c {
                *flat.entry(c) |= u32::from(to);
            }
        }

        let bits = (pairs.len() * 2).max(16).next_power_of_two().trailing_zeros();
        flat.pairs = vec![0; 1 << bits];
        flat.shift = 64 - bits;
        let mask = flat.pairs.len() - 1;
        for (a, b) in pairs {
            let key = pair_key(a, b);
            let mut i = (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> flat.shift) as usize;
            while flat.pairs[i] != 0 && flat.pairs[i] != key {
                i = (i + 1) & mask;
            }
            flat.pairs[i] = key;
            *flat.entry(a) |= PAIR_FIRST;
        }
        flat
    }

    #[inline]
    pub fn scan(&self, text: &str) -> Scan {
        let (mut any, mut changed) = (0, 0);
        let mut previous = ('\0', 0);
        for c in text.chars() {
            let e = self.get(c);
            any |= e;
            changed |= e & TARGET;
            if e & COMPLEX != 0 || (previous.1 & PAIR_FIRST != 0 && self.has_pair(previous.0, c)) {
                return Scan::Fallback;
            }
            previous = (c, e);
        }
        if any == 0 { Scan::Inert } else { Scan::Simple { changed: changed != 0 } }
    }

    /// The per-character conversion; only valid after `scan` said `Simple`.
    #[inline]
    pub fn map(&self, text: &str) -> String {
        // Exact: most replacements keep the byte length, and some Windows heap states make other
        // small sizes far slower.
        let mut out = String::with_capacity(text.len());
        for c in text.chars() {
            let to = self.get(c) & TARGET;
            out.push(if to == 0 { c } else { char::from_u32(to).unwrap_or(c) });
        }
        out
    }

    /// The same without making a string, if the text is short.
    #[inline]
    pub fn map_with(&self, text: &str, f: &mut dyn FnMut(&str)) {
        let mut out = [0u8; 128];
        if text.len() > out.len() / 4 {
            return f(&self.map(text));
        }
        let mut n = 0;
        for c in text.chars() {
            let to = self.get(c) & TARGET;
            let c = if to == 0 { c } else { char::from_u32(to).unwrap_or(c) };
            n += c.encode_utf8(&mut out[n..]).len();
        }
        f(std::str::from_utf8(&out[..n]).unwrap_or(text));
    }

    pub fn write(&self, w: &mut Writer) {
        w.u16s(&self.pages[..]);
        w.u32(self.blocks.len() as u32);
        self.blocks.iter().flatten().for_each(|&v| w.u32(v));
        w.u64s(&self.pairs);
    }

    pub fn read(r: &mut Reader) -> Option<Flat> {
        let pages: Box<[u16; PAGES]> = r.u16s()?.into_boxed_slice().try_into().ok()?;
        let count = r.u32()? as usize;
        let data = r.u32_block(count.checked_mul(256)?)?;
        let blocks: Vec<[u32; 256]> = data.as_chunks::<256>().0.to_vec();
        let pairs = r.u64s()?;
        // Every index stays in range and every probe finds an end.
        let valid = pages.iter().all(|&p| usize::from(p) < blocks.len())
            && pairs.len().is_power_of_two()
            && pairs.len() > 1
            && pairs.contains(&0);
        let shift = 64 - pairs.len().checked_ilog2()?;
        valid.then_some(Flat { pages, blocks, pairs, shift })
    }
}

/// Original character pairs that look like the start of a phrase once converted up to here.
fn collect_pairs(dicts: &[&Lex], originals: &[char], now: &[char], out: &mut Vec<(char, char)>) {
    let mut from: HashMap<char, Vec<char>> = HashMap::new();
    let mut moved: HashMap<char, char> = HashMap::new();
    for (&c, &to) in originals.iter().zip(now) {
        if c != to {
            from.entry(to).or_default().push(c);
            moved.insert(c, to);
        }
    }
    for lex in dicts {
        for (key, _) in lex.entries() {
            let mut chars = key.chars();
            let (Some(x), Some(y)) = (chars.next(), chars.next()) else { continue };
            let unmoved = |c: char| (!moved.contains_key(&c)).then_some(c);
            let preimages = |c: char| from.get(&c).into_iter().flatten().copied().chain(unmoved(c));
            if from.is_empty() {
                out.push((x, y));
                continue;
            }
            for a in preimages(x) {
                out.extend(preimages(y).map(|b| (a, b)));
            }
        }
    }
}
