// SPDX-FileCopyrightText: 2016 Google Inc.
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only AND Apache-2.0
//! SentencePiece Unigram, ported from `unigram_model.cc` (`EncodeOptimized`), `normalizer.cc` and
//! `sentencepiece_processor.cc` of version 0.2.1. Ids are the same as those of the original, one for one, because
//! the additions are done in the same order and in the same precision.
//!
//! The model uses the identity normalisation, keeps white space, adds no space in front and spells characters that it
//! does not know with one token per UTF-8 byte.

use crate::file::{Builder, Container, Kind, Section};

/// Types of pieces, numbered as in `sentencepiece_model.proto`; 2 and 3 are the unknown piece and control pieces.
pub const NORMAL: u8 = 1;
pub const USER_DEFINED: u8 = 4;
pub const UNUSED: u8 = 5;
pub const BYTE: u8 = 6;

/// SentencePiece writes a space as U+2581.
const SPACE: &str = "\u{2581}";
const NONE: u32 = u32::MAX;

/// One node of the double array: 24 bits child base, 24 bits parent, 16 bits token + 1.
#[derive(Clone, Copy)]
struct Unit(u64);

impl Unit {
    fn base(self) -> usize {
        (self.0 & 0xFF_FFFF) as usize
    }
    fn parent(self) -> usize {
        (self.0 >> 24 & 0xFF_FFFF) as usize
    }
    fn token(self) -> Option<u32> {
        (self.0 >> 48).checked_sub(1).map(|t| t as u32)
    }
}

/// Splits text into the tokens of the model.
pub struct Tokenizer {
    trie: Section<u64>,
    scores: Section<f32>,
    types: Section<u8>,
    text: String,
    text_ends: Section<u32>,
    byte_ids: [u32; 256],
    unknown_score: f32,
    user_score_per_byte: f32,
}

/// The best way to reach a position of the text.
#[derive(Clone, Copy)]
struct End {
    score: f32,
    start: u32,
    token: u32,
}
const UNREACHED: End = End { score: 0.0, start: NONE, token: NONE };

/// The search over one text, which can be continued with several endings: only the ending is searched again.
#[derive(Default)]
pub(crate) struct Lattice {
    text: Vec<u8>,
    ends: Vec<End>,
    /// Pieces that may reach beyond the end of the common text: where they start, and the node of the trie.
    open: Vec<(u32, u32)>,
    common: usize,
}

impl Tokenizer {
    pub(crate) fn load(file: &Container, vocab: usize) -> Result<Tokenizer, String> {
        let trie = file.any_section::<u64>(Kind::Trie, 0)?;
        let scores = file.section::<f32>(Kind::Scores, 0, vocab)?;
        let types = file.section::<u8>(Kind::Types, 0, vocab)?;
        let text_ends = file.section::<u32>(Kind::TextEnds, 0, vocab)?;
        let text = String::from_utf8(file.any_section::<u8>(Kind::Text, 0)?.to_vec())
            .map_err(|_| "the texts of the pieces are not UTF-8")?;
        let ordered = text_ends.windows(2).all(|w| w[0] <= w[1]);
        let inside = text_ends.iter().all(|&e| text.is_char_boundary(e as usize));
        if !ordered || !inside || trie.is_empty() || trie.iter().any(|&u| Unit(u).base() + 255 >= trie.len()) {
            return Err("broken tokenizer".into());
        }
        if trie.iter().any(|&u| Unit(u).token().is_some_and(|t| t as usize >= vocab)) {
            return Err("broken tokenizer".into());
        }
        // The original starts from FLT_MIN, so with negative scores only its maximum is a tiny positive number.
        let normal = || scores.iter().zip(types.iter()).filter(|(_, t)| **t == NORMAL).map(|(s, _)| *s);
        let lowest = normal().fold(f32::MAX, f32::min);
        let highest = normal().fold(f32::MIN_POSITIVE, f32::max);
        let mut byte_ids = [NONE; 256];
        let mut next = 0;
        for (id, _) in types.iter().enumerate().filter(|(_, t)| **t == BYTE) {
            // The converter checked that they are in order.
            *byte_ids.get_mut(next).ok_or("more than 256 byte pieces")? = id as u32;
            next += 1;
        }
        if next != 256 {
            return Err("not 256 byte pieces".into());
        }
        Ok(Tokenizer {
            trie,
            scores,
            types,
            text,
            text_ends,
            byte_ids,
            unknown_score: lowest - 10.0,
            user_score_per_byte: highest,
        })
    }

    /// Number of tokens.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.types.len()
    }

    /// The text a token stands for; "" for control tokens and for single bytes.
    pub fn piece(&self, token: u32) -> &str {
        let t = token as usize;
        let Some(&end) = self.text_ends.get(t) else { return "" };
        let start = if t == 0 { 0 } else { self.text_ends[t - 1] };
        &self.text[start as usize..end as usize]
    }

    /// What tells this tokenizer from any other: the pieces and their scores, not the weights of the network.
    /// What has been counted of some texts depends on the tokenizer alone, so this is what a file of counts names.
    pub fn fingerprint(&self) -> u64 {
        let mix = |h: u64, v: u64| (h ^ v).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29) ^ h >> 31;
        let mut h = 0x243f_6a88_85a3_08d3u64;
        for &s in self.scores.iter() {
            h = mix(h, s.to_bits() as u64);
        }
        for &t in self.types.iter() {
            h = mix(h, t as u64);
        }
        for &b in self.text.as_bytes() {
            h = mix(h, b as u64);
        }
        mix(h, self.types.len() as u64)
    }

    /// Appends the tokens of `text`, without BOS.
    pub fn encode(&self, text: &str, out: &mut Vec<u32>) {
        let mut lattice = Lattice::default();
        lattice.start(self, text);
        lattice.finish(self, "", out);
    }

    /// Follows `byte` from `node`.
    #[inline]
    fn step(&self, node: u32, byte: u8) -> Option<(u32, Unit)> {
        // `load` checked that every base leaves room for 256 children.
        let next = unsafe { Unit(*self.trie.get_unchecked(node as usize)) }.base() ^ byte as usize;
        let unit = Unit(*self.trie.get(next)?);
        (unit.parent() == node as usize && next != 0).then_some((next as u32, unit))
    }
}

impl Lattice {
    /// Searches the common beginning.
    pub fn start(&mut self, tokenizer: &Tokenizer, text: &str) {
        self.text.clear();
        self.ends.clear();
        self.open.clear();
        self.ends.push(UNREACHED);
        self.common = 0;
        self.append(text);
        self.search(tokenizer, 0, true);
        self.common = self.text.len();
    }

    /// Appends the tokens of the common beginning followed by `ending`.
    pub fn finish(&mut self, tokenizer: &Tokenizer, ending: &str, out: &mut Vec<u32>) {
        self.append(ending);
        // Pieces that began in the common text come first, as they do in the original: the order decides ties.
        for i in 0..self.open.len() {
            let (start, node) = self.open[i];
            self.walk(tokenizer, start as usize, self.common, node, false);
        }
        self.search(tokenizer, self.common, false);
        let first = out.len();
        let mut at = self.text.len();
        while at > 0 {
            let e = self.ends[at];
            let start = (e.start as usize).min(at - 1);
            if e.token == NONE {
                out.extend(self.text[start..at].iter().rev().map(|&b| tokenizer.byte_ids[b as usize]));
            } else {
                out.push(e.token);
            }
            at = start;
        }
        out[first..].reverse();
        self.text.truncate(self.common);
        self.ends.truncate(self.common + 1);
    }

    fn append(&mut self, text: &str) {
        for &b in text.as_bytes() {
            match b {
                b' ' => self.text.extend_from_slice(SPACE.as_bytes()),
                _ => self.text.push(b),
            }
        }
        self.ends.resize(self.text.len() + 1, UNREACHED);
    }

    fn search(&mut self, tokenizer: &Tokenizer, from: usize, keep_open: bool) {
        let mut start = from;
        while start < self.text.len() {
            let length = char_len(self.text[start]).min(self.text.len() - start);
            let single = self.walk(tokenizer, start, start, 0, keep_open);
            if !single {
                let score = tokenizer.unknown_score + self.ends[start].score;
                let end = &mut self.ends[start + length];
                if end.start == NONE || score > end.score {
                    *end = End { score, start: start as u32, token: NONE };
                }
            }
            start += length;
        }
    }

    /// Follows the pieces that start at `start`, reading from `at` on. True if one of them is a single character.
    #[inline]
    fn walk(&mut self, tokenizer: &Tokenizer, start: usize, at: usize, node: u32, keep_open: bool) -> bool {
        let before = self.ends[start].score;
        let one = char_len(self.text.get(start).copied().unwrap_or(0));
        let (mut node, mut single) = (node, false);
        for i in at..self.text.len() {
            let Some((next, unit)) = tokenizer.step(node, self.text[i]) else { return single };
            node = next;
            let Some(token) = unit.token() else { continue };
            let length = i + 1 - start;
            // The original adds in double precision because of the 0.1, compares so and stores single precision.
            let score = if tokenizer.types[token as usize] == USER_DEFINED {
                (length as f32 * tokenizer.user_score_per_byte) as f64 - 0.1
            } else {
                tokenizer.scores[token as usize] as f64
            };
            let score = score + before as f64;
            let end = &mut self.ends[i + 1];
            if end.start == NONE || score > end.score as f64 {
                *end = End { score: score as f32, start: start as u32, token };
            }
            single |= length == one;
        }
        if keep_open {
            self.open.push((start as u32, node));
        }
        single
    }
}

fn char_len(first: u8) -> usize {
    match first >> 4 {
        0xF => 4,
        0xE => 3,
        0xC | 0xD => 2,
        _ => 1,
    }
}

/// One entry of the vocabulary, for the converter.
pub struct Piece {
    pub text: String,
    pub score: f32,
    pub kind: u8,
}

/// Writes the tokenizer sections.
pub fn build(pieces: &[Piece], file: &mut Builder) -> Result<(), String> {
    if pieces.len() >= 0xFFFF {
        return Err("too many pieces".into());
    }
    let bytes = pieces.iter().filter(|p| p.kind == BYTE);
    if !bytes.enumerate().all(|(i, p)| p.text == format!("<0x{i:02X}>")) {
        return Err("byte pieces out of order".into());
    }
    let searched = |p: &Piece| matches!(p.kind, NORMAL | USER_DEFINED);
    if pieces.iter().any(|p| p.kind == UNUSED || p.kind == USER_DEFINED && p.text.contains(' ')) {
        return Err("pieces that this port does not handle".into());
    }
    let mut keys: Vec<(&[u8], u32)> =
        (pieces.iter().enumerate()).filter(|(_, p)| searched(p)).map(|(i, p)| (p.text.as_bytes(), i as u32)).collect();
    keys.sort();
    if keys.windows(2).any(|w| w[0].0 == w[1].0) {
        return Err("a piece twice".into());
    }
    file.add(Kind::Trie, 0, &double_array(&keys)?);
    file.add(Kind::Scores, 0, &pieces.iter().map(|p| p.score).collect::<Vec<_>>());
    file.add(Kind::Types, 0, &pieces.iter().map(|p| p.kind).collect::<Vec<_>>());
    let (mut text, mut ends) = (String::new(), Vec::new());
    for p in pieces {
        if searched(p) {
            text += &p.text.replace(SPACE, " ");
        }
        ends.push(text.len() as u32);
    }
    file.add(Kind::TextEnds, 0, &ends);
    file.add(Kind::Text, 0, text.as_bytes());
    Ok(())
}

fn double_array(keys: &[(&[u8], u32)]) -> Result<Vec<u64>, String> {
    let mut units = vec![0u64; 1];
    let mut used = vec![true];
    // (node, first key, last key, depth)
    let mut todo = std::collections::VecDeque::from([(0usize, 0usize, keys.len(), 0usize)]);
    let mut free = 1;
    while let Some((node, from, to, depth)) = todo.pop_front() {
        let mut children: Vec<(u8, usize, usize)> = Vec::new();
        let mut from = from;
        if keys[from].0.len() == depth {
            units[node] |= (keys[from].1 as u64 + 1) << 48;
            from += 1;
        }
        for (i, (key, _)) in keys.iter().enumerate().take(to).skip(from) {
            match children.last_mut() {
                Some(c) if c.0 == key[depth] => c.2 = i + 1,
                _ => children.push((key[depth], i, i + 1)),
            }
        }
        while used.get(free) == Some(&true) {
            free += 1;
        }
        let first = children.first().map_or(0, |c| c.0) as usize;
        let mut slot = free;
        // Every node gets a base with 256 places behind it, so that a lookup needs no check of the bounds.
        let base = loop {
            let base = slot ^ first;
            let fits = children.iter().all(|c| {
                let at = base ^ c.0 as usize;
                at != 0 && !used.get(at).copied().unwrap_or(false)
            });
            if fits {
                break base;
            }
            slot += 1;
        };
        let room = (base | 255) + 1;
        if room > units.len() {
            units.resize(room, 0);
            used.resize(room, false);
        }
        units[node] |= base as u64;
        for (byte, a, b) in children {
            let at = base ^ byte as usize;
            used[at] = true;
            units[at] = (node as u64) << 24;
            todo.push_back((at, a, b, depth + 1));
        }
    }
    // Free places must not look like children of the root.
    for (unit, used) in units.iter_mut().zip(&used) {
        if !used {
            *unit = 0xFF_FFFF << 24;
        }
    }
    let len = units.len() + 256;
    units.resize(len, 0xFF_FFFF << 24);
    if units.len() >= 0xFF_FFFF {
        return Err("the tokenizer is too large".into());
    }
    Ok(units)
}
