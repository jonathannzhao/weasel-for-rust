// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Static trie over syllable ids, stored as flat arrays in breadth-first order, so that the
//! children of a node lie side by side. Node 0 is the root; its children are all syllables.
use crate::blob::{Blob, BlobWriter, Slice};

pub const NONE: u32 = u32::MAX;

#[derive(Default)]
pub struct TrieData {
    /// The syllable leading to each node.
    pub label: Vec<u32>,
    /// `child[n]..child[n + 1]` are the children of `n`, by ascending label.
    pub child: Vec<u32>,
    /// `entry[n]..entry[n + 1]` are the entries of `n`.
    pub entry: Vec<u32>,
    pub parent: Vec<u32>,
}

impl TrieData {
    /// `count` items sorted by code, shorter codes first; `code(i)` gives the code of item i.
    /// Calls `emit` for every item in the order of the entry numbers.
    pub fn build<'c>(
        num_syllables: usize,
        count: usize,
        code: impl Fn(usize) -> &'c [u32],
        mut emit: impl FnMut(usize),
    ) -> TrieData {
        let mut t = TrieData::default();
        let nodes = num_syllables + 1 + count;
        t.label.reserve(nodes);
        t.child.reserve(nodes + 1);
        t.entry.reserve(nodes + 1);
        t.parent.reserve(nodes);
        // items of each node, and its depth
        let mut range: Vec<(u32, u32)> = Vec::with_capacity(nodes);
        t.label.push(NONE);
        t.parent.push(NONE);
        range.push((0, count as u32));
        let mut entries = 0u32;
        // level by level: nodes [from, to) have the same depth
        let (mut from, mut to, mut depth) = (0usize, 1usize, 0usize);
        while from < to {
            for n in from..to {
                let (mut lo, hi) = range[n];
                t.child.push(t.label.len() as u32);
                t.entry.push(entries);
                while lo < hi && code(lo as usize).len() == depth {
                    emit(lo as usize);
                    entries += 1;
                    lo += 1;
                }
                let mut add = |label: u32, r: (u32, u32)| {
                    t.label.push(label);
                    t.parent.push(n as u32);
                    range.push(r);
                };
                let mut next_dense = 0;
                while lo < hi {
                    let label = code(lo as usize)[depth];
                    // galloping search for the end of the group
                    let mut step = 1;
                    let mut end = lo + 1;
                    while end < hi && code(end as usize)[depth] == label {
                        end = (end + step).min(hi);
                        step *= 2;
                    }
                    let mut a = lo + 1 + (end - lo - 1) / 2;
                    if end - lo > 1 {
                        // binary search in (lo, end)
                        let (mut l, mut h) = (lo + 1, end);
                        while l < h {
                            let m = l + (h - l) / 2;
                            if code(m as usize)[depth] == label { l = m + 1 } else { h = m }
                        }
                        a = l;
                    } else {
                        a = a.max(lo + 1);
                    }
                    if depth == 0 {
                        for s in next_dense..label {
                            add(s, (lo, lo));
                        }
                        next_dense = label + 1;
                    }
                    add(label, (lo, a));
                    lo = a;
                }
                if depth == 0 {
                    for s in next_dense..num_syllables as u32 {
                        add(s, (hi, hi));
                    }
                }
            }
            from = to;
            to = t.label.len();
            depth += 1;
        }
        t.child.push(t.label.len() as u32);
        t.entry.push(entries);
        t
    }
    /// Adds four sections.
    pub fn write(&self, w: &mut BlobWriter) {
        w.add(&self.label).add(&self.child).add(&self.entry).add(&self.parent);
    }
}

#[derive(Clone)]
pub struct Trie {
    label: Slice<u32>,
    child: Slice<u32>,
    entry: Slice<u32>,
    parent: Slice<u32>,
}
impl Trie {
    pub fn open(b: &Blob, first_section: usize) -> Option<Trie> {
        let s = |i| b.section::<u32>(first_section + i);
        let t = Trie { label: s(0)?, child: s(1)?, entry: s(2)?, parent: s(3)? };
        let n = t.label.len();
        // the offsets are trusted by the queries below, so check them once
        let ok = n > 0
            && t.child.len() == n + 1
            && t.entry.len() == n + 1
            && t.parent.len() == n
            && t.child[n] as usize == n
            && t.child.is_sorted()
            && t.entry.is_sorted();
        ok.then_some(t)
    }
    pub fn len(&self) -> usize {
        self.label.len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() <= 1
    }
    #[inline]
    pub fn children(&self, node: u32) -> std::ops::Range<u32> {
        self.child[node as usize]..self.child[node as usize + 1]
    }
    #[inline]
    pub fn entries(&self, node: u32) -> std::ops::Range<u32> {
        self.entry[node as usize]..self.entry[node as usize + 1]
    }
    #[inline]
    pub fn label(&self, node: u32) -> u32 {
        self.label[node as usize]
    }
    #[inline]
    pub fn labels(&self) -> &[u32] {
        &self.label
    }
    pub fn parent(&self, node: u32) -> u32 {
        self.parent[node as usize]
    }
    #[inline]
    pub fn find(&self, node: u32, syllable: u32) -> u32 {
        let r = self.children(node);
        if node == 0 {
            return if syllable < r.end - r.start { r.start + syllable } else { NONE };
        }
        let l = &self.label[r.start as usize..r.end as usize];
        // branch-free binary search
        let (mut base, mut n) = (0usize, l.len());
        while n > 1 {
            let half = n / 2;
            base += (l[base + half] <= syllable) as usize * half;
            n -= half;
        }
        if n == 1 && l[base] == syllable { r.start + base as u32 } else { NONE }
    }
    /// The node a code leads to.
    pub fn walk(&self, code: &[u32]) -> u32 {
        code.iter().fold(0, |n, &s| if n == NONE { NONE } else { self.find(n, s) })
    }
    /// Appends the code of a node.
    pub fn code_into(&self, mut node: u32, out: &mut impl Extend<i32>) {
        let mut rev = [0i32; 64];
        let mut n = 0;
        while node != 0 && n < rev.len() {
            rev[n] = self.label(node) as i32;
            n += 1;
            node = self.parent(node);
        }
        out.extend(rev[..n].iter().rev().copied());
    }
    /// The node that owns an entry.
    pub fn node_of_entry(&self, entry: u32) -> u32 {
        self.entry.partition_point(|&e| e <= entry) as u32 - 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_a_map() {
        let mut seed = 7u64;
        let mut rnd = |n: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        for syllables in [1u64, 3, 40] {
            let mut codes: Vec<Vec<u32>> =
                (0..3000).map(|_| (0..1 + rnd(6)).map(|_| rnd(syllables) as u32).collect()).collect();
            codes.sort();
            let mut order = Vec::new();
            let t = TrieData::build(syllables as usize, codes.len(), |i| &codes[i], |i| order.push(i));
            let mut w = BlobWriter::new(b"testtrie", [0; 4], 0);
            t.write(&mut w);
            let t = Trie::open(&Blob::from_bytes(&w.finish(), b"testtrie").unwrap(), 0).unwrap();
            assert_eq!(order.len(), codes.len());
            for c in &codes {
                let n = t.walk(c);
                assert_ne!(n, NONE);
                let want = codes.iter().filter(|x| *x == c).count();
                assert_eq!(t.entries(n).len(), want);
                assert!(t.entries(n).all(|e| &codes[order[e as usize]] == c && t.node_of_entry(e) == n));
                let mut back: Vec<i32> = Vec::new();
                t.code_into(n, &mut back);
                assert!(back.iter().map(|x| *x as u32).eq(c.iter().copied()));
            }
            for _ in 0..3000 {
                let c: Vec<u32> = (0..1 + rnd(6)).map(|_| rnd(syllables + 1) as u32).collect();
                let exists = c.iter().all(|s| (*s as u64) < syllables)
                    && (c.len() == 1 || codes.iter().any(|x| x.starts_with(&c)));
                assert_eq!(t.walk(&c) != NONE, exists, "{c:?}");
            }
        }
    }
}
