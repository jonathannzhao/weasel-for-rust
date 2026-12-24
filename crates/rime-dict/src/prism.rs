// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! The compiled spelling index: spelling → syllables. A byte trie in breadth-first order; each
//! node has a bitmap of the bytes that lead on, so a step is a bit test and a population count.
use crate::algebra::{Props, Script, SpellingType};
use crate::blob::{Blob, BlobBuf, Slice, cast_mut};
use crate::parallel::{by_piece, cut};
use compact_str::CompactString;
use rayon::prelude::*;
use std::path::Path;

const MAGIC: &[u8; 8] = b"WRprsm01";
pub const NONE: u32 = u32::MAX;

#[derive(Clone)]
pub struct Prism {
    blob: Blob,
    mask: Slice<[u64; 4]>,
    first: Slice<u32>,
    value: Slice<u32>,
    start: Slice<u32>,
    syllable: Slice<u32>,
    kind: Slice<u8>,
    credibility: Slice<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Match {
    pub spelling: u32,
    pub len: usize,
}

impl Prism {
    /// `script` maps spellings to syllable ids.
    pub fn build(script: &Script, fingerprints: [u64; 2]) -> BlobBuf {
        let keys = &script.0;
        let items = keys.iter().map(|k| k.1.len()).sum();
        let mut blob = Self::build_index(keys.len(), items, &|i| keys[i].0.as_bytes(), fingerprints);
        let mut sections = blob.sections().into_iter().skip(3);
        let mut next = || sections.next().expect("there are seven sections");
        let (start, syllable, kind, credibility) = (cast_mut::<u32>(next()), cast_mut::<u32>(next()), next(), cast_mut::<f32>(next()));
        let mut at = 0;
        for ((_, sources), start) in keys.iter().zip(&mut start[1..]) {
            // ascending syllable ids, as in the syllable graph
            let mut s: Vec<_> = sources.iter().collect();
            s.sort_by_key(|x| x.0);
            for (id, p) in s {
                syllable[at] = *id;
                kind[at] = p.ty as u8 | (p.is_correction as u8) << 7;
                credibility[at] = p.credibility as f32;
                at += 1;
            }
            *start = at as u32;
        }
        blob
    }
    /// The prism of a dictionary without spelling algebra: every syllable is typed as it is.
    pub fn of_syllables(syllables: &[CompactString], fingerprints: [u64; 2]) -> BlobBuf {
        let n = syllables.len();
        let mut blob = Self::build_index(n, n, &|i| syllables[i].as_bytes(), fingerprints);
        let mut sections = blob.sections().into_iter().skip(3);
        for (add, section) in [1, 0].into_iter().zip(&mut sections) {
            // `start` has one more, and begins with 0
            let numbers = &mut cast_mut::<u32>(section)[add..];
            (0u32..).zip(numbers).for_each(|(i, x)| *x = i + add as u32);
        }
        blob
    }
    /// Lays out the file and fills in the trie over `count` sorted keys.
    ///
    /// Nodes are numbered by depth, and at each depth in the order of the keys. A key adds the nodes behind what it
    /// shares with the key before it, so the number of every node follows from counts per depth, and pieces of the
    /// list can be written side by side.
    fn build_index<'k>(count: usize, items: usize, key: &(dyn Fn(usize) -> &'k [u8] + Sync), fingerprints: [u64; 2]) -> BlobBuf {
        let step = (count / (rayon::current_num_threads() * 4)).max(1024);
        let pieces: Vec<std::ops::Range<usize>> = (0..count).step_by(step).map(|i| i..(i + step).min(count)).collect();
        let shared = |i: usize| match i {
            0 => 0,
            _ => key(i - 1).iter().zip(key(i)).take_while(|(a, b)| a == b).count(),
        };
        let mut start: Vec<Vec<usize>> = pieces
            .par_iter()
            .map(|piece| {
                let mut nodes = vec![0; 2];
                for i in piece.clone() {
                    let (from, to) = (shared(i) + 1, key(i).len());
                    nodes.resize(nodes.len().max(to + 1), 0);
                    nodes[from..to.max(from - 1) + 1].iter_mut().for_each(|n| *n += 1);
                }
                nodes
            })
            .collect();
        let deepest = start.iter().map(|n| n.len() - 1).max().unwrap_or(1);
        start.iter_mut().for_each(|n| n.resize(deepest + 1, 0));
        let mut nodes = 1; // the root
        let mut lengths = Vec::with_capacity(deepest * pieces.len());
        for depth in 1..=deepest {
            for n in &mut start {
                lengths.push(n[depth]);
                nodes += std::mem::replace(&mut n[depth], nodes);
            }
        }
        let sizes = [nodes * 32, nodes * 4, nodes * 4, (count + 1) * 4, items * 4, items, items * 4];
        let mut blob = BlobBuf::new(MAGIC, [fingerprints[0], fingerprints[1], deepest.min(count * deepest) as u64, 0], &sizes);
        let mut sections = blob.sections().into_iter();
        let mut next = || sections.next().expect("there are seven sections");
        let (mask, first, value) = (cast_mut::<[u64; 4]>(next()), cast_mut::<u32>(next()), cast_mut::<u32>(next()));
        first[0] = 1;
        value[0] = NONE;
        let (masks, firsts, values) = (
            by_piece(cut(&mut mask[1..], lengths.iter().copied()), pieces.len()),
            by_piece(cut(&mut first[1..], lengths.iter().copied()), pieces.len()),
            by_piece(cut(&mut value[1..], lengths.iter().copied()), pieces.len()),
        );
        // children of nodes that belong to an earlier piece
        let outside: Vec<Vec<(usize, u8)>> = (&pieces, &start, masks, firsts, values)
            .into_par_iter()
            .map(|(piece, start, mut mask, mut first, mut value)| {
                let mut outside = Vec::new();
                let mut node = start.clone();
                node.push(nodes);
                // the nodes on the way to the key before
                let mut path: Vec<usize> = node.iter().map(|n| n.wrapping_sub(1)).collect();
                path[0] = 0;
                for i in piece.clone() {
                    let key = key(i);
                    for d in shared(i) + 1..=key.len() {
                        let (parent, byte) = (path[d - 1], key[d - 1]);
                        match parent.checked_sub(start[d - 1]).filter(|_| d > 1) {
                            Some(p) => mask[d - 2][p][byte as usize / 64] |= 1 << (byte % 64),
                            None => outside.push((parent, byte)),
                        }
                        let n = node[d] - start[d];
                        first[d - 1][n] = node[d + 1] as u32;
                        value[d - 1][n] = if d == key.len() { i as u32 } else { NONE };
                        path[d] = node[d];
                        node[d] += 1;
                    }
                }
                outside
            })
            .collect();
        for (parent, byte) in outside.into_iter().flatten() {
            mask[parent][byte as usize / 64] |= 1 << (byte % 64);
        }
        blob
    }
    pub fn open(path: &Path) -> Option<Prism> {
        Self::from_blob(Blob::open(path, MAGIC)?)
    }
    pub fn from_bytes(b: &[u8]) -> Option<Prism> {
        Self::from_blob(Blob::from_bytes(b, MAGIC)?)
    }
    fn from_blob(blob: Blob) -> Option<Prism> {
        let p = Prism {
            mask: blob.section(0)?,
            first: blob.section(1)?,
            value: blob.section(2)?,
            start: blob.section(3)?,
            syllable: blob.section(4)?,
            kind: blob.section(5)?,
            credibility: blob.section(6)?,
            blob,
        };
        let (nodes, spellings, items) = (p.mask.len(), p.start.len().checked_sub(1)?, p.syllable.len());
        let children = |i: usize| p.mask[i].iter().map(|m| m.count_ones() as usize).sum::<usize>();
        let ok = p.first.len() == nodes
            && p.value.len() == nodes
            && nodes > 0
            && (0..nodes).all(|i| p.first[i] as usize + children(i) <= nodes)
            && p.value.iter().all(|&v| v == NONE || (v as usize) < spellings)
            && p.start.is_sorted()
            && p.start[spellings] as usize == items
            && p.kind.len() == items
            && p.credibility.len() == items;
        ok.then_some(p)
    }
    /// [dictionary, spelling algebra]
    pub fn fingerprints(&self) -> [u64; 2] {
        [self.blob.tag(0), self.blob.tag(1)]
    }
    pub fn max_key_length(&self) -> usize {
        self.blob.tag(2) as usize
    }
    pub fn num_spellings(&self) -> usize {
        self.start.len() - 1
    }
    /// Follows one byte from a node (0 is the root); `NONE` when no spelling goes on that way.
    #[inline]
    pub fn step(&self, node: u32, byte: u8) -> u32 {
        let m = &self.mask[node as usize];
        let (w, bit) = (byte as usize / 64, byte % 64);
        if m[w] >> bit & 1 == 0 {
            return NONE;
        }
        let below = m[..w].iter().map(|x| x.count_ones()).sum::<u32>() + (m[w] & ((1 << bit) - 1)).count_ones();
        self.first[node as usize] + below
    }
    /// The spelling that ends at a node, or `NONE`.
    #[inline]
    pub fn value(&self, node: u32) -> u32 {
        self.value[node as usize]
    }
    pub fn walk(&self, key: &str) -> u32 {
        key.bytes().fold(0, |n, b| if n == NONE { NONE } else { self.step(n, b) })
    }
    pub fn find(&self, key: &str) -> Option<u32> {
        if key.is_empty() {
            return None;
        }
        let n = self.walk(key);
        (n != NONE && self.value(n) != NONE).then(|| self.value(n))
    }
    /// Syllables of a spelling, by ascending id.
    #[inline]
    pub fn syllables(&self, spelling: u32) -> &[u32] {
        &self.syllable[self.start[spelling as usize] as usize..self.start[spelling as usize + 1] as usize]
    }
    #[inline]
    pub fn props(&self, spelling: u32, i: usize) -> Props {
        let at = self.start[spelling as usize] as usize + i;
        let k = self.kind[at];
        Props {
            ty: SpellingType::from_u8(k & 0x7f),
            is_correction: k & 0x80 != 0,
            credibility: self.credibility[at] as f64,
        }
    }
    /// How each syllable is spelled as a whole: neither abbreviated nor corrected.
    pub fn whole_spellings(&self) -> Vec<(String, u32)> {
        let mut out = Vec::new();
        let mut stack = vec![(0, Vec::new())];
        while let Some((node, letters)) = stack.pop() {
            let v = self.value(node);
            if v != NONE
                && let Ok(s) = std::str::from_utf8(&letters)
            {
                let whole = |i: &usize| {
                    let p = self.props(v, *i);
                    p.ty == SpellingType::Normal && !p.is_correction
                };
                out.extend((0..self.syllables(v).len()).filter(whole).map(|i| (s.to_string(), self.syllables(v)[i])));
            }
            for b in 0..=255u8 {
                let n = self.step(node, b);
                if n != NONE {
                    stack.push((n, [&letters[..], &[b]].concat()));
                }
            }
        }
        out
    }
    /// All spellings that begin with `key`, shorter first, at most `limit`.
    pub fn expand(&self, key: &str, limit: usize) -> Vec<Match> {
        let mut out = Vec::new();
        let from = self.walk(key);
        if from == NONE {
            return out;
        }
        if self.value(from) != NONE {
            out.push(Match { spelling: self.value(from), len: key.len() });
        }
        // breadth-first numbering keeps the descendants of one level in one interval
        let (mut lo, mut hi, mut len) = (from, from + 1, key.len());
        while lo < hi && (limit == 0 || out.len() < limit) {
            let children = |n: u32| self.mask[n as usize].iter().map(|m| m.count_ones()).sum::<u32>();
            let next_lo = self.first[lo as usize];
            let next_hi = self.first[hi as usize - 1] + children(hi - 1);
            len += 1;
            for n in next_lo..next_hi {
                if self.value(n) != NONE {
                    out.push(Match { spelling: self.value(n), len });
                    if limit != 0 && out.len() >= limit {
                        return out;
                    }
                }
            }
            (lo, hi) = (next_lo, next_hi);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::algebra::Projection;
    #[test]
    fn a_syllable_list_is_a_script_without_rules() {
        let mut seed = 5u64;
        let mut names: Vec<CompactString> = (0..20_000)
            .map(|_| {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let digits = seed >> 36;
                (0..1 + (seed >> 33) % 13).map(|i| ['a', 'n', 'z', '\u{e9}'][(digits >> (2 * i) & 3) as usize]).collect()
            })
            .filter(|s: &CompactString| !s.is_empty())
            .collect();
        names.sort();
        names.dedup();
        assert!(names.len() > 5000);
        let s = Script::from_syllables(names.iter().map(|n| n.as_str()));
        assert!(*Prism::of_syllables(&names, [3, 4]) == *Prism::build(&s, [3, 4]));
        let p = Prism::from_bytes(&Prism::build(&s, [3, 4])).unwrap();
        for (i, n) in names.iter().enumerate() {
            assert_eq!((p.find(n), p.syllables(i as u32)), (Some(i as u32), &[i as u32][..]));
        }
        let ab = names.iter().filter(|n| n.starts_with("ann")).count();
        assert_eq!(p.expand("ann", 0).len(), ab);
        assert!(Prism::from_bytes(&Prism::of_syllables(&[], [0, 0])).is_some());
    }
    #[test]
    fn finds_and_expands() {
        let mut s = Script::from_syllables(["a", "ai", "ba", "bai", "zhong", "zi", "ü"]);
        Projection::load(["abbrev/^([a-z]).+$/$1/"]).unwrap().apply_script(&mut s);
        let p = Prism::from_bytes(&Prism::build(&s, [1, 2])).unwrap();
        assert_eq!((p.fingerprints(), p.max_key_length()), ([1, 2], 5));
        for (k, (name, sources)) in s.0.iter().enumerate() {
            assert_eq!(p.find(name), Some(k as u32));
            assert_eq!(p.syllables(k as u32).len(), sources.len());
        }
        assert_eq!(p.find("zh"), None);
        assert_eq!(p.find(""), None);
        let z = p.find("z").unwrap();
        assert_eq!(p.syllables(z), [4, 5]);
        assert_eq!(p.props(z, 0).ty, SpellingType::Abbreviation);
        let names = |k: &str, l| p.expand(k, l).iter().map(|m| (s.0[m.spelling as usize].0.to_string(), m.len)).collect::<Vec<_>>();
        assert_eq!(names("b", 0), [("b".into(), 1), ("ba".into(), 2), ("bai".into(), 3)]);
        assert_eq!(names("b", 2).len(), 2);
        assert_eq!(names("", 3), [("a".into(), 1), ("b".into(), 1), ("z".into(), 1)]);
        assert!(names("x", 0).is_empty());
    }
}
