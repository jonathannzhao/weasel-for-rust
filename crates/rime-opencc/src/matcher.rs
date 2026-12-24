// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Longest-prefix and exact matching over flattened dictionaries.

use crate::bytes::{Reader, Writer};
use crate::lex::Lex;

/// Tier of a node that is only a prefix of longer keys.
const NO_ENTRY: u8 = u8::MAX;

/// The entry sits in the node itself: with a large dictionary every further indirection is
/// another cache miss per character.
#[derive(Clone, Copy)]
struct Node {
    /// The values, each NUL terminated, start here in the arena.
    start: u32,
    /// Byte length of the first value.
    len: u16,
    count: u16,
    /// Position in the short-circuit order; a lower tier beats any longer match of a higher one.
    tier: u8,
    has_children: bool,
}

/// An edge is `parent << 42 | char << 21 | child` in one word, so a probe costs one cache line
/// and the table stays small. Parent 0 does not exist, so 0 means empty.
const CHILD_BITS: u32 = 21;
/// Callers keep the total number of key characters below this, which bounds the node ids.
pub const MAX_NODES: usize = 1 << CHILD_BITS;

#[inline]
fn edge_key(node: u32, c: char) -> u64 {
    u64::from(node) << CHILD_BITS | u64::from(c)
}

/// A character trie. The root level is a direct two-stage table because most characters of
/// most text start no entry at all, and rejecting them must cost next to nothing.
pub struct Trie {
    /// Code point >> 8 to page number; page 0 is all empty.
    pages: Vec<u16>,
    roots: Vec<[u32; 256]>,
    /// Open addressing, see `CHILD_BITS`.
    edges: Vec<u64>,
    shift: u32,
    nodes: Vec<Node>,
    arena: String,
}

#[inline]
fn slot(key: u64, shift: u32) -> usize {
    (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> shift) as usize
}

impl Trie {
    /// `tiers[i]` are dictionaries of equal rank; within a tier the first one owning a key wins.
    pub fn build(tiers: &[Vec<&Lex>]) -> Trie {
        let keys: usize = tiers.iter().flatten().map(|l| l.len()).sum();
        let bits = (keys * 4).max(16).next_power_of_two().trailing_zeros();
        let none = Node { start: 0, len: 0, count: 0, tier: NO_ENTRY, has_children: false };
        let mut t = Trie {
            pages: vec![0; 0x1100],
            roots: vec![[0; 256]],
            edges: vec![0; 1 << bits],
            shift: 64 - bits,
            nodes: vec![none],
            arena: String::new(),
        };
        let mut used = 0;
        for (tier, dicts) in tiers.iter().enumerate() {
            let tier = tier.min(usize::from(NO_ENTRY) - 1) as u8;
            for lex in dicts {
                for (key, values) in lex.entries() {
                    let mut chars = key.chars();
                    let Some(c) = chars.next() else { continue };
                    let c = c as usize;
                    if t.pages[c >> 8] == 0 {
                        t.pages[c >> 8] = t.roots.len() as u16;
                        t.roots.push([0; 256]);
                    }
                    let page = usize::from(t.pages[c >> 8]);
                    let mut node = t.roots[page][c & 255];
                    if node == 0 {
                        node = t.nodes.len() as u32;
                        t.nodes.push(none);
                        t.roots[page][c & 255] = node;
                    }
                    for c in chars {
                        if (used + 1) * 2 > t.edges.len() {
                            t.grow();
                        }
                        let k = edge_key(node, c);
                        let i = t.probe(k);
                        if t.edges[i] == 0 {
                            t.edges[i] = k << CHILD_BITS | t.nodes.len() as u64;
                            t.nodes[node as usize].has_children = true;
                            t.nodes.push(none);
                            used += 1;
                        }
                        node = (t.edges[i] & (MAX_NODES as u64 - 1)) as u32;
                    }
                    if t.nodes[node as usize].tier != NO_ENTRY {
                        continue;
                    }
                    let start = t.arena.len() as u32;
                    let count = values.len().min(usize::from(u16::MAX)) as u16;
                    let mut len = 0;
                    for (i, v) in values.enumerate() {
                        if i == 0 {
                            len = v.len().min(usize::from(u16::MAX)) as u16;
                        }
                        t.arena.push_str(v);
                        t.arena.push('\0');
                    }
                    let n = &mut t.nodes[node as usize];
                    (n.start, n.len, n.count, n.tier) = (start, len, count, tier);
                }
            }
        }
        t
    }

    fn write(&self, w: &mut Writer) {
        w.u16s(&self.pages);
        w.u32(self.roots.len() as u32);
        self.roots.iter().flatten().for_each(|&v| w.u32(v));
        w.u64s(&self.edges);
        w.u32(self.nodes.len() as u32);
        for n in &self.nodes {
            w.u32(n.start);
            w.0.extend_from_slice(&n.len.to_le_bytes());
            w.0.extend_from_slice(&n.count.to_le_bytes());
            w.u8(n.tier);
            w.u8(u8::from(n.has_children));
        }
        w.str(&self.arena);
    }

    /// Checks everything a lookup indexes with, so that a damaged file cannot make it panic or
    /// spin.
    fn read(r: &mut Reader) -> Option<Trie> {
        let pages = r.u16s()?;
        let count = r.u32()? as usize;
        let roots: Vec<[u32; 256]> = r.u32_block(count.checked_mul(256)?)?.as_chunks::<256>().0.to_vec();
        let edges = r.u64s()?;
        let count = r.u32()? as usize;
        let nodes: Vec<Node> = r
            .records::<10>(count)?
            .iter()
            .map(|b| Node {
                start: u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                len: u16::from_le_bytes([b[4], b[5]]),
                count: u16::from_le_bytes([b[6], b[7]]),
                tier: b[8],
                has_children: b[9] != 0,
            })
            .collect();
        // Node offsets into the arena are not checked here: reading them is checked instead, which
        // costs a comparison per match rather than a pass over every node at load.
        let arena = r.str()?.to_owned();
        let valid = pages.len() == 0x1100
            && pages.iter().all(|&p| usize::from(p) < roots.len())
            && !nodes.is_empty()
            && roots.iter().flatten().all(|&n| (n as usize) < nodes.len())
            && edges.len().is_power_of_two()
            && edges.len() > 1
            && edges.contains(&0)
            && (edges.iter().fold(0, |most, &e| most.max(e & (MAX_NODES as u64 - 1))) as usize) < nodes.len();
        let shift = 64 - edges.len().checked_ilog2()?;
        valid.then_some(Trie { pages, roots, edges, shift, nodes, arena })
    }

    /// The slot holding `key`, or the empty slot where it would go.
    #[inline]
    fn probe(&self, key: u64) -> usize {
        let mask = self.edges.len() - 1;
        let mut i = slot(key, self.shift);
        while self.edges[i] != 0 && self.edges[i] >> CHILD_BITS != key {
            i = (i + 1) & mask;
        }
        i
    }

    fn grow(&mut self) {
        let size = self.edges.len() * 2;
        self.shift -= 1;
        let old = std::mem::replace(&mut self.edges, vec![0; size]);
        for e in old.into_iter().filter(|&e| e != 0) {
            let i = self.probe(e >> CHILD_BITS);
            self.edges[i] = e;
        }
    }

    #[inline]
    fn root(&self, c: char) -> u32 {
        let c = c as usize;
        self.roots[usize::from(self.pages[c >> 8])][c & 255]
    }

    #[inline]
    fn child(&self, node: u32, c: char) -> u32 {
        // An empty slot has child bits 0, which is "no child".
        (self.edges[self.probe(edge_key(node, c))] & (MAX_NODES as u64 - 1)) as u32
    }

    #[inline]
    fn longest(&self, s: &str) -> Option<Found<'_>> {
        let mut chars = s.chars();
        let mut node = self.root(chars.next()?);
        if node == 0 {
            return None;
        }
        let (mut len, mut best, mut tier) = (0, 0, NO_ENTRY);
        loop {
            let n = &self.nodes[node as usize];
            if n.tier != NO_ENTRY && n.tier <= tier {
                (len, best, tier) = (s.len() - chars.as_str().len(), node, n.tier);
            }
            if !n.has_children {
                break;
            }
            let Some(c) = chars.next() else { break };
            node = self.child(node, c);
            if node == 0 {
                break;
            }
        }
        (best != 0).then(|| Found { len, trie: self, node: self.nodes[best as usize] })
    }

    /// Longest match among the first tier only. A tier 0 hit can never be displaced by a lower
    /// ranked one, so filtering the overall result is exact.
    #[inline]
    fn longest_top(&self, s: &str) -> Option<Found<'_>> {
        self.longest(s).filter(|m| m.node.tier == 0)
    }

    #[inline]
    fn exact(&self, s: &str) -> Option<Found<'_>> {
        let mut chars = s.chars();
        let mut node = self.root(chars.next()?);
        for c in chars {
            if node == 0 {
                return None;
            }
            node = self.child(node, c);
        }
        // Node 0 is the never-terminal placeholder.
        let node = self.nodes[node as usize];
        (node.tier != NO_ENTRY).then_some(Found { len: s.len(), trie: self, node })
    }
}

/// A matched entry and the byte length of its key.
#[derive(Clone, Copy)]
pub struct Found<'a> {
    pub len: usize,
    trie: &'a Trie,
    node: Node,
}

impl<'a> Found<'a> {
    #[inline]
    pub fn count(&self) -> usize {
        usize::from(self.node.count)
    }

    pub fn values(&self) -> impl Iterator<Item = &'a str> {
        self.trie.arena.get(self.node.start as usize..).unwrap_or("").split('\0').take(self.count())
    }

    #[inline]
    pub fn first(&self) -> &'a str {
        let start = self.node.start as usize;
        self.trie.arena.get(start..start + usize::from(self.node.len)).unwrap_or("")
    }

    /// The first value; an entry without values converts to itself.
    #[inline]
    pub fn default<'k: 'r, 'r>(&self, key: &'k str) -> &'r str
    where
        'a: 'r,
    {
        if self.count() == 0 { key } else { self.first() }
    }
}

/// A dictionary or dictionary group. Most configs collapse into a single trie; the two group
/// variants only remain for nestings that one trie cannot express.
pub enum Matcher {
    Trie(Trie),
    First(Vec<Matcher>),
    Longest(Vec<Matcher>),
}

impl Matcher {
    #[inline]
    pub fn longest(&self, s: &str) -> Option<Found<'_>> {
        match self {
            Matcher::Trie(t) => t.longest(s),
            Matcher::First(m) => m.iter().find_map(|m| m.longest(s)),
            Matcher::Longest(m) => m.iter().filter_map(|m| m.longest(s)).reduce(|a, b| if b.len > a.len { b } else { a }),
        }
    }

    pub fn write(&self, w: &mut Writer) {
        match self {
            Matcher::Trie(t) => {
                w.u8(0);
                t.write(w);
            }
            Matcher::First(m) | Matcher::Longest(m) => {
                w.u8(if matches!(self, Matcher::First(_)) { 1 } else { 2 });
                w.u32(m.len() as u32);
                m.iter().for_each(|m| m.write(w));
            }
        }
    }

    pub fn read(r: &mut Reader, depth: u32) -> Option<Matcher> {
        let tag = r.u8()?;
        if tag == 0 {
            return Trie::read(r).map(Matcher::Trie);
        }
        if tag > 2 || depth > 20 {
            return None;
        }
        let count = r.u32()?;
        let mut items = Vec::new();
        for _ in 0..count {
            items.push(Matcher::read(r, depth + 1)?);
        }
        Some(if tag == 1 { Matcher::First(items) } else { Matcher::Longest(items) })
    }

    /// `longest` restricted to the first tier, for a trie shared with the segmentation.
    #[inline]
    pub fn longest_top(&self, s: &str) -> Option<Found<'_>> {
        match self {
            Matcher::Trie(t) => t.longest_top(s),
            // Only tries are built for the shape that enables sharing.
            Matcher::First(m) | Matcher::Longest(m) => m.first().and_then(|m| m.longest_top(s)),
        }
    }

    /// Exact lookup takes the first dictionary that has the key, in union groups too.
    pub fn exact(&self, s: &str) -> Option<Found<'_>> {
        match self {
            Matcher::Trie(t) => t.exact(s),
            Matcher::First(m) | Matcher::Longest(m) => m.iter().find_map(|m| m.exact(s)),
        }
    }
}
