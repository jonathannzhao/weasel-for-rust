// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! The compiled system dictionary and the reverse lookup table.
//! The C++ keeps three trie levels and lists of longer codes ("tails"); here the trie has full
//! depth, and `rank` remembers where an entry stood in its tail list, which decides ties.
use crate::blob::{Blob, BlobBuf, Slice, cast_mut};
use crate::encoder::EncoderSettings;
use crate::hash::hash_bytes;
use crate::parallel::{by_piece, cut, sort_parts, starts};
use crate::source::{Collected, Entry};
use compact_str::CompactString;
use crate::trie::{NONE, Trie};
use rayon::prelude::*;
use std::cmp::Ordering;
use std::path::Path;

const MAGIC: &[u8; 8] = b"WRtabl01";
const REVERSE_MAGIC: &[u8; 8] = b"WRrevr01";
/// Codes are indexed by up to this many syllables in librime.
pub const INDEX_LEN: usize = 3;

fn log_weight(w: f64) -> f64 {
    (if w > 0.0 { w } else { f64::EPSILON }).ln()
}

#[derive(Clone)]
pub struct Table {
    blob: Blob,
    pub trie: Trie,
    weight: Slice<f32>,
    text_at: Slice<u32>,
    texts: Slice<u8>,
    rank: Slice<u32>,
    syllable_at: Slice<u32>,
    syllable_names: Slice<u8>,
}

/// Packs as many leading syllables as fit into 64 bits, so that comparing keys compares codes. 0 marks the end.
struct Packing {
    bits: u32,
    count: usize,
}
impl Packing {
    fn new(num_syllables: usize) -> Packing {
        let bits = 64 - (num_syllables as u64 + 1).leading_zeros();
        Packing { bits, count: (64 / bits) as usize }
    }
    fn key(&self, code: &[u32]) -> u64 {
        let mut k = 0u64;
        for i in 0..self.count {
            k = (k << self.bits) | code.get(i).map_or(0, |&s| s as u64 + 1);
        }
        k
    }
    /// The code of a key in which it fits.
    fn unpack<'b>(&self, key: u64, buf: &'b mut [u32; 64]) -> &'b [u32] {
        let len = if key == 0 { 0 } else { self.count - (key.trailing_zeros() / self.bits) as usize };
        let mask = u64::MAX >> (64 - self.bits);
        for (i, s) in buf[..len].iter_mut().enumerate() {
            *s = ((key >> (self.bits as usize * (self.count - 1 - i))) & mask) as u32 - 1;
        }
        &buf[..len]
    }
}

/// An entry on its way to its place.
#[derive(Clone, Copy)]
struct Item {
    /// Its code, see [`Packing`].
    key: u64,
    /// Orders by weight, heaviest first; [`UNRANKED`] when the order of collection counts.
    weight: u64,
    part: u32,
    at: u32,
}
/// Codes that do not fit into the key of an [`Item`] have this bit in `part`.
const LONG: u32 = 1 << 31;

/// A number that is the smaller the larger `w` is.
fn descending(w: f64) -> u64 {
    let b = w.to_bits() as i64;
    !((b ^ (((b >> 63) as u64) >> 1) as i64) as u64 ^ 1 << 63)
}

/// The number that `d` was made from.
fn from_descending(d: u64) -> f64 {
    let b = (!d ^ 1 << 63) as i64;
    f64::from_bits((b ^ (((b >> 63) as u64) >> 1) as i64) as u64)
}
/// Not the result of [`descending`] for any number.
const UNRANKED: u64 = 0;

/// How many nodes, entries and bytes of text a piece has at each depth; later where they begin.
#[derive(Clone, Default)]
struct Counts {
    nodes: Vec<usize>,
    entries: Vec<usize>,
    bytes: Vec<usize>,
}
impl Counts {
    fn grow(&mut self, depth: usize) {
        for v in [&mut self.nodes, &mut self.entries, &mut self.bytes] {
            v.resize(v.len().max(depth + 1), 0);
        }
    }
}

/// The trie numbers its nodes by depth, and at each depth in the order of the codes. So when entries are sorted by
/// code, the place of everything that belongs to one of them follows from counts per depth, and pieces of the sorted
/// list can be written side by side.
struct Builder<'c> {
    c: &'c Collected<'c>,
    packing: Packing,
    sort_original: bool,
}
impl<'c> Builder<'c> {
    fn entry(&self, i: &Item) -> &'c Entry<'c> {
        &self.c.parts[(i.part & !LONG) as usize].entries[i.at as usize]
    }
    fn code<'b>(&self, i: &Item, buf: &'b mut [u32; 64]) -> &'b [u32]
    where
        'c: 'b,
    {
        if i.part & LONG != 0 { self.c.parts[(i.part & !LONG) as usize].code(self.entry(i)) } else { self.packing.unpack(i.key, buf) }
    }
    /// How many syllables two codes have in common in the beginning.
    fn shared(&self, a: &Item, b: &Item) -> usize {
        let differ = a.key ^ b.key;
        if differ != 0 {
            return self.packing.count - 1 - ((63 - differ.leading_zeros()) / self.packing.bits) as usize;
        }
        let (mut c, mut d) = ([0; 64], [0; 64]);
        self.code(a, &mut c).iter().zip(self.code(b, &mut d)).take_while(|(a, b)| a == b).count()
    }

    /// Sorted by code, weight and order of collection.
    fn sort(&self) -> crate::parallel::Sorted<Item> {
        // entries that share their first three syllables stay together, see `ranks`
        let rest = self.packing.bits * (self.packing.count.saturating_sub(INDEX_LEN)) as u32;
        let parts = &self.c.parts;
        let key = |part: usize, at: usize| self.packing.key(parts[part].code(&parts[part].entries[at]));
        let item = |part: usize, at: usize| {
            let e = &parts[part].entries[at];
            let len = e.code_len as usize;
            // entries with more than three syllables always compete by weight
            let by_weight = !self.sort_original || len > INDEX_LEN;
            Item {
                key: key(part, at),
                weight: if by_weight { descending(log_weight(e.weight)) } else { UNRANKED },
                part: part as u32 | if len > self.packing.count { LONG } else { 0 },
                at: at as u32,
            }
        };
        let lengths = parts.iter().map(|p| p.entries.len());
        let mut sorted = sort_parts(lengths, |p, i| Some(key(p, i) >> rest), item, |i| (i.key as u128) << 64 | i.weight as u128);
        // what the two numbers do not decide
        let seq = |a: &Item, b: &Item| self.entry(a).cmp_seq(self.entry(b));
        sorted.pieces_mut().into_par_iter().for_each(|piece| {
            for same in piece.chunk_by_mut(|a, b| a.key == b.key).filter(|s| s.len() > 1) {
                if same.iter().any(|i| i.part & LONG != 0) {
                    let (mut c, mut d) = ([0; 64], [0; 64]);
                    same.sort_unstable_by(|a, b| {
                        let order = self.code(a, &mut c).cmp(self.code(b, &mut d));
                        order.then(a.weight.cmp(&b.weight)).then_with(|| seq(a, b))
                    });
                } else {
                    let ties = same.chunk_by_mut(|a, b| a.weight == b.weight);
                    ties.filter(|t| t.len() > 1).for_each(|t| t.sort_unstable_by(seq));
                }
            }
        });
        sorted
    }

    /// Positions in the tail lists: entries with more than three syllables are ranked among those with the same first
    /// three.
    fn ranks(&self, piece: &[Item]) -> Vec<u32> {
        let mut rank = vec![0; piece.len()];
        let mut group: Vec<u32> = Vec::new();
        let mut buf = [0; 64];
        let mut lo = 0;
        while lo < piece.len() {
            if self.code(&piece[lo], &mut buf).len() <= INDEX_LEN {
                lo += 1;
                continue;
            }
            // what follows an entry with that many syllables and shares three of them has more than three as well
            let n = 1 + piece[lo + 1..].iter().take_while(|i| self.shared(&piece[lo], i) >= INDEX_LEN).count();
            group.clear();
            group.extend(lo as u32..(lo + n) as u32);
            if n > 1 {
                group.sort_unstable_by(|&a, &b| {
                    let (a, b) = (&piece[a as usize], &piece[b as usize]);
                    let w = if self.sort_original { Ordering::Equal } else { a.weight.cmp(&b.weight) };
                    w.then_with(|| self.entry(a).cmp_seq(self.entry(b)))
                });
            }
            for (r, &i) in (0..).zip(&group) {
                rank[i as usize] = r;
            }
            lo += n;
        }
        rank
    }
}

/// Numbers and names of the syllables, `CHUNK` of them at a time.
const CHUNK: usize = 4096;
/// The bytes in every chunk.
fn name_lengths(names: &[CompactString]) -> Vec<usize> {
    names.par_chunks(CHUNK).map(|names| names.iter().map(|n| n.len()).sum()).collect()
}
/// Writes names one after the other, and where each of them ends.
fn write_names(names: &[CompactString], lengths: &[usize], ends: &mut [u32], out: &mut [u8]) {
    let (first, _) = starts(lengths.iter().copied());
    let out = cut(out, lengths.iter().copied());
    (names.par_chunks(CHUNK), ends.par_chunks_mut(CHUNK), out, first).into_par_iter().for_each(|(names, ends, out, first)| {
        let mut at = 0;
        for (n, end) in names.iter().zip(ends) {
            out[at..at + n.len()].copy_from_slice(n.as_bytes());
            at += n.len();
            *end = (first + at) as u32;
        }
    });
}

impl Table {
    pub fn build(c: &Collected, sort_original: bool, fingerprint: u64) -> BlobBuf {
        let b = Builder { c, packing: Packing::new(c.syllables.len()), sort_original };
        let sorted = b.sort();
        let pieces = sorted.pieces();
        // the counts, and what is needed of the entries in the new order
        let counted: Vec<(Counts, Vec<(&str, f32)>)> = pieces
            .par_iter()
            .enumerate()
            .map(|(p, piece)| {
                let mut n = Counts::default();
                let mut buf = [0; 64];
                let mut before = p.checked_sub(1).and_then(|p| pieces[p].last());
                let texts = piece.iter().map(|i| {
                    let e = b.entry(i);
                    let len = b.code(i, &mut buf).len();
                    let shared = before.map_or(0, |before| b.shared(before, i));
                    n.grow(len);
                    // syllables have their nodes, whether or not anything begins with them
                    if let Some(new) = n.nodes.get_mut(shared.max(1) + 1..=len) {
                        new.iter_mut().for_each(|x| *x += 1);
                    }
                    n.entries[len] += 1;
                    n.bytes[len] += e.text.len();
                    before = Some(i);
                    let weight = if i.weight == UNRANKED { log_weight(e.weight) } else { from_descending(i.weight) };
                    (e.text, weight as f32)
                });
                let texts = texts.collect();
                (n, texts)
            })
            .collect();
        let (counts, sorted_texts): (Vec<_>, Vec<_>) = counted.into_iter().unzip();

        // where every piece begins at every depth
        let syllables = c.syllables.len();
        let deepest = counts.iter().map(|n| n.nodes.len()).max().unwrap_or(0).max(2);
        let mut start = counts;
        start.iter_mut().for_each(|n| n.grow(deepest));
        let mut total = [1 + syllables, 0, 0];
        for depth in 0..=deepest {
            for n in &mut start {
                for (total, v) in total.iter_mut().zip([&mut n.nodes, &mut n.entries, &mut n.bytes]) {
                    *total += std::mem::replace(&mut v[depth], *total);
                }
            }
        }
        let [nodes, entries, bytes] = total;
        let name_lengths = name_lengths(&c.syllables);
        let name_bytes: usize = name_lengths.iter().sum();
        let sizes = [nodes, nodes + 1, nodes + 1, nodes, entries, entries + 1].map(|n| n * 4);
        let sizes = [&sizes[..], &[bytes, entries * 4, (syllables + 1) * 4, name_bytes]].concat();
        let mut blob = BlobBuf::new(MAGIC, [fingerprint, 0, 0, 0], &sizes);
        let Ok([label, child, entry, parent, weight, text_at, texts, rank, names_at, names]) =
            <[&mut [u8]; 10]>::try_from(blob.sections())
        else {
            unreachable!("ten sizes were given");
        };
        write_names(&c.syllables, &name_lengths, &mut cast_mut(names_at)[1..], names);
        let [label, child, entry, parent, text_at, rank]: [&mut [u32]; 6] =
            [label, child, entry, parent, text_at, rank].map(cast_mut);
        // the root and the syllables; what they begin with is added up below
        label[0] = NONE;
        parent[0] = NONE;
        child[0] = 1;
        for (s, l) in label[1..=syllables].iter_mut().enumerate() {
            *l = s as u32;
        }
        (child[nodes], entry[nodes], text_at[entries]) = (nodes as u32, entries as u32, bytes as u32);

        // the ranges of all pieces, one depth after the other
        let first_node = 1 + syllables;
        let ends = |f: fn(&Counts) -> &Vec<usize>, end: usize| -> Vec<usize> {
            let mut at: Vec<usize> = (0..=deepest).flat_map(|d| start.iter().map(move |n| f(n)[d])).collect();
            at.push(end);
            at.windows(2).map(|w| w[1] - w[0]).collect()
        };
        let (n, e, t) = (ends(|n| &n.nodes, nodes), ends(|n| &n.entries, entries), ends(|n| &n.bytes, bytes));
        let count = start.len();
        let (syllable_child, child) = child[..nodes].split_at_mut(first_node);
        let (syllable_entry, entry) = entry[..nodes].split_at_mut(first_node);
        let of_nodes = [&mut label[first_node..], &mut parent[first_node..], child, entry];
        let of_nodes = of_nodes.map(|a| by_piece(cut(a, n.iter().copied()), count));
        let of_entries = [&mut rank[..], &mut text_at[..entries]].map(|a| by_piece(cut(a, e.iter().copied()), count));
        let [labels, parents, children, firsts] = of_nodes;
        let [ranks, text_at] = of_entries;
        let weights = by_piece(cut(cast_mut::<f32>(weight), e.iter().copied()), count);
        let texts = by_piece(cut(texts, t.iter().copied()), count);
        // for each piece: (syllable, words that are just this syllable, nodes below it)
        let used: Vec<Vec<(u32, u32, u32)>> = (0..count, &start, labels, parents, children, firsts, ranks, text_at, weights, texts)
            .into_par_iter()
            .map(|(p, start, mut label, mut parent, mut child, mut entry, mut rank, mut text_at, mut weight, mut text)| {
                let own_rank = b.ranks(pieces[p]);
                let mut buf = [0; 64];
                let mut before = p.checked_sub(1).and_then(|p| pieces[p].last());
                let (mut node, mut entries, mut bytes) = (start.nodes.clone(), start.entries.clone(), start.bytes.clone());
                node.push(nodes);
                // the nodes on the way to the entry before
                let mut path: Vec<usize> = node.iter().map(|n| n.wrapping_sub(1)).collect();
                let mut used: Vec<(u32, u32, u32)> = Vec::new();
                for ((item, own_rank), (string, w)) in pieces[p].iter().zip(own_rank).zip(&sorted_texts[p]) {
                    let code = b.code(item, &mut buf);
                    let len = code.len();
                    let shared = before.map_or(0, |before| b.shared(before, item));
                    before = Some(item);
                    if used.last().is_none_or(|u| u.0 != code[0]) {
                        used.push((code[0], 0, 0));
                    }
                    path[1] = 1 + code[0] as usize;
                    for d in shared.max(1) + 1..=len {
                        let i = node[d] - start.nodes[d];
                        label[d][i] = code[d - 1];
                        parent[d][i] = path[d - 1] as u32;
                        child[d][i] = node[d + 1] as u32;
                        entry[d][i] = entries[d] as u32;
                        path[d] = node[d];
                        node[d] += 1;
                        if d == 2 {
                            used.last_mut().expect("pushed above").2 += 1;
                        }
                    }
                    if len == 1 {
                        used.last_mut().expect("pushed above").1 += 1;
                    }
                    let i = entries[len] - start.entries[len];
                    weight[len][i] = *w;
                    rank[len][i] = own_rank;
                    text_at[len][i] = bytes[len] as u32;
                    let at = bytes[len] - start.bytes[len];
                    text[len][at..at + string.len()].copy_from_slice(string.as_bytes());
                    entries[len] += 1;
                    bytes[len] += string.len();
                }
                used
            })
            .collect();
        for (s, words, below) in used.into_iter().flatten() {
            syllable_entry[1 + s as usize] += words;
            syllable_child[1 + s as usize] += below;
        }
        let (mut words, mut below) = (0, first_node as u32);
        for (e, c) in syllable_entry[1..].iter_mut().zip(&mut syllable_child[1..]) {
            words += std::mem::replace(e, words);
            below += std::mem::replace(c, below);
        }
        blob
    }
    pub fn open(path: &Path) -> Option<Table> {
        Self::from_blob(Blob::open(path, MAGIC)?)
    }
    pub fn from_bytes(b: &[u8]) -> Option<Table> {
        Self::from_blob(Blob::from_bytes(b, MAGIC)?)
    }
    fn from_blob(blob: Blob) -> Option<Table> {
        let t = Table {
            trie: Trie::open(&blob, 0)?,
            weight: blob.section(4)?,
            text_at: blob.section(5)?,
            texts: blob.section(6)?,
            rank: blob.section(7)?,
            syllable_at: blob.section(8)?,
            syllable_names: blob.section(9)?,
            blob,
        };
        let n = t.weight.len();
        let ok = check_strings(&t.text_at, &t.texts, n)
            && t.rank.len() == n
            && t.trie.entries(t.trie.len() as u32 - 1).end as usize == n
            && check_strings(&t.syllable_at, &t.syllable_names, t.syllable_at.len().wrapping_sub(1));
        ok.then_some(t)
    }
    pub fn fingerprint(&self) -> u64 {
        self.blob.tag(0)
    }
    pub fn len(&self) -> usize {
        self.weight.len()
    }
    pub fn is_empty(&self) -> bool {
        self.weight.is_empty()
    }
    /// Logarithm of the word's frequency.
    #[inline]
    pub fn weight(&self, entry: u32) -> f32 {
        self.weight[entry as usize]
    }
    #[inline]
    pub fn weights(&self) -> &[f32] {
        &self.weight
    }
    #[inline]
    pub fn rank(&self, entry: u32) -> u32 {
        self.rank[entry as usize]
    }
    #[inline]
    pub fn text(&self, entry: u32) -> &str {
        string_at(&self.text_at, &self.texts, entry)
    }
    pub fn num_syllables(&self) -> usize {
        self.syllable_at.len() - 1
    }
    pub fn syllable(&self, id: u32) -> &str {
        if id as usize + 1 < self.syllable_at.len() { string_at(&self.syllable_at, &self.syllable_names, id) } else { "" }
    }
    pub fn syllables(&self) -> impl Iterator<Item = &str> {
        (0..self.num_syllables() as u32).map(|i| self.syllable(i))
    }
    pub fn syllable_id(&self, name: &str) -> Option<u32> {
        let (mut lo, mut hi) = (0, self.num_syllables() as u32);
        while lo < hi {
            let m = (lo + hi) / 2;
            match self.syllable(m).as_bytes().cmp(name.as_bytes()) {
                Ordering::Less => lo = m + 1,
                Ordering::Greater => hi = m,
                Ordering::Equal => return Some(m),
            }
        }
        None
    }
}

pub(crate) fn check_strings(at: &[u32], data: &[u8], n: usize) -> bool {
    at.len() == n.wrapping_add(1)
        && at.last().is_some_and(|&l| l as usize == data.len())
        && at.is_sorted()
        && std::str::from_utf8(data).is_ok_and(|s| at.iter().all(|&a| s.is_char_boundary(a as usize)))
}
#[inline]
pub(crate) fn string_at<'s>(at: &[u32], data: &'s [u8], i: u32) -> &'s str {
    let (a, b) = (at[i as usize] as usize, at[i as usize + 1] as usize);
    // SAFETY: check_strings has verified the encoding and the boundaries when the file was opened.
    unsafe { std::str::from_utf8_unchecked(&data[a..b]) }
}

/// Word → its codes ("hang xing"), and word → stems for rule-based encoders.
#[derive(Clone)]
pub struct ReverseDb {
    blob: Blob,
    slots: Slice<u32>,
    at: Slice<u32>,
    data: Slice<u8>,
    settings: Slice<u8>,
}
const STEM: &str = "\x1fstem";
impl ReverseDb {
    pub fn build(c: &Collected, encoder: Option<&EncoderSettings>, fingerprint: u64) -> BlobBuf {
        /// Texts of up to eight bytes are ordered by two numbers.
        #[derive(Clone, Copy)]
        struct Pair<'t> {
            head: u64,
            /// The length, 9 for all that are longer, and the syllable.
            tail: u64,
            text: &'t str,
        }
        let head = |text: &str| {
            let (b, mut head) = (text.as_bytes(), [0; 8]);
            let n = b.len().min(8);
            head[..n].copy_from_slice(&b[..n]);
            u64::from_be_bytes(head)
        };
        let class = |part: usize, i: usize| Some(&c.parts[part].entries[i]).filter(|e| e.code_len == 1).map(|e| head(e.text));
        let pair = |part: usize, i: usize| {
            let (e, codes) = (&c.parts[part].entries[i], &c.parts[part].codes);
            let tail = (e.text.len().min(9) as u64) << 32 | codes[e.code_at as usize] as u64;
            Pair { head: head(e.text), tail, text: e.text }
        };
        let lengths = c.parts.iter().map(|p| p.entries.len());
        let mut pieces = sort_parts(lengths, class, pair, |p| (p.head as u128) << 64 | p.tail as u128);
        pieces.pieces_mut().into_par_iter().for_each(|piece| {
            for long in piece.chunk_by_mut(|a, b| (a.head, a.tail >> 32) == (b.head, b.tail >> 32)) {
                if long.len() > 1 && long[0].tail >> 32 == 9 {
                    long.sort_unstable_by(|a, b| a.text.cmp(b.text).then(a.tail.cmp(&b.tail)));
                }
            }
        });
        let pieces = pieces.pieces();
        // strings alternate: key, value, key, value
        #[derive(Default)]
        struct Strings {
            ends: Vec<u32>,
            data: Vec<u8>,
            hashes: Vec<u32>,
        }
        impl Strings {
            fn end_key(&mut self) {
                let from = self.ends.last().map_or(0, |e| *e as usize);
                self.hashes.push(hash_bytes(&self.data[from..]) as u32);
                self.ends.push(self.data.len() as u32);
            }
        }
        let mut made: Vec<Strings> = pieces
            .par_iter()
            .map(|piece| {
                let mut s = Strings::default();
                s.data.reserve(piece.len() * 24);
                s.ends.reserve(piece.len() * 2);
                s.hashes.reserve(piece.len());
                for (i, &Pair { tail, text, .. }) in piece.iter().enumerate() {
                    let before = i.checked_sub(1).map(|i| &piece[i]).filter(|b| b.text == text);
                    if before.is_some_and(|b| b.tail == tail) {
                        continue;
                    }
                    if before.is_some() {
                        s.data.push(b' ');
                    } else {
                        if i > 0 {
                            s.ends.push(s.data.len() as u32);
                        }
                        s.data.extend_from_slice(text.as_bytes());
                        s.end_key();
                    }
                    s.data.extend_from_slice(c.syllables[tail as u32 as usize].as_bytes());
                }
                if !piece.is_empty() {
                    s.ends.push(s.data.len() as u32);
                }
                s
            })
            .collect();
        let mut stems = Strings::default();
        for (text, codes) in &c.stems {
            stems.data.extend_from_slice(text.as_bytes());
            stems.data.extend_from_slice(STEM.as_bytes());
            stems.end_key();
            stems.data.extend_from_slice(codes.iter().copied().collect::<Vec<_>>().join(" ").as_bytes());
            stems.ends.push(stems.data.len() as u32);
        }
        made.push(stems);

        let n: usize = made.iter().map(|s| s.hashes.len()).sum();
        let size = (n * 2).next_power_of_two().max(2);
        let settings = encoder.map(|e| e.to_bytes()).unwrap_or_default();
        let bytes = made.iter().map(|s| s.data.len()).sum();
        let sizes = [size * 4, (2 * n + 1) * 4, bytes, settings.len()];
        let mut blob = BlobBuf::new(REVERSE_MAGIC, [fingerprint, encoder.is_some() as u64, 0, 0], &sizes);
        let Ok([slots, at, data, settings_out]) = <[&mut [u8]; 4]>::try_from(blob.sections()) else {
            unreachable!("four sizes were given");
        };
        settings_out.copy_from_slice(&settings);
        let (slots, at): (&mut [u32], &mut [u32]) = (cast_mut(slots), cast_mut(at));
        let (firsts, _) = starts(made.iter().map(|s| s.data.len()));
        let place = || {
            let at = cut(&mut at[1..], made.iter().map(|s| s.ends.len()));
            let data = cut(data, made.iter().map(|s| s.data.len()));
            (&made, &firsts, at, data).into_par_iter().for_each(|(s, first, at, data)| {
                at.iter_mut().zip(&s.ends).for_each(|(a, e)| *a = *first as u32 + e);
                data.copy_from_slice(&s.data);
            });
        };
        let index = || {
            for (k, hash) in (1..).zip(made.iter().flat_map(|s| &s.hashes)) {
                let mut s = *hash as usize & (size - 1);
                while slots[s] != 0 {
                    s = (s + 1) & (size - 1);
                }
                slots[s] = k;
            }
        };
        rayon::join(place, index);
        blob
    }
    pub fn open(path: &Path) -> Option<ReverseDb> {
        let blob = Blob::open(path, REVERSE_MAGIC)?;
        let r = ReverseDb { slots: blob.section(0)?, at: blob.section(1)?, data: blob.section(2)?, settings: blob.section(3)?, blob };
        let n = r.at.len() / 2;
        let ok = check_strings(&r.at, &r.data, r.at.len().wrapping_sub(1))
            && r.slots.len().is_power_of_two()
            && r.slots.contains(&0)
            && r.slots.iter().all(|&s| s as usize <= n);
        ok.then_some(r)
    }
    pub fn fingerprint(&self) -> u64 {
        self.blob.tag(0)
    }
    fn find(&self, parts: [&str; 2]) -> Option<&str> {
        let joined;
        let key = if parts[1].is_empty() {
            parts[0]
        } else {
            joined = parts.concat();
            &joined
        };
        let mask = self.slots.len() - 1;
        let mut s = hash_bytes(key.as_bytes()) as usize & mask;
        loop {
            let k = self.slots[s].checked_sub(1)?;
            if string_at(&self.at, &self.data, 2 * k) == key {
                return Some(string_at(&self.at, &self.data, 2 * k + 1)).filter(|v| !v.is_empty());
            }
            s = (s + 1) & mask;
        }
    }
    pub fn lookup(&self, text: &str) -> Option<&str> {
        self.find([text, ""])
    }
    pub fn lookup_stems(&self, text: &str) -> Option<&str> {
        self.find([text, STEM])
    }
    pub fn encoder_settings(&self) -> Option<EncoderSettings> {
        if self.blob.tag(1) == 0 { None } else { EncoderSettings::from_bytes(&self.settings) }
    }
}
