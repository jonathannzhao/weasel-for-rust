// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! The order in which librime (built with boost 1.8x) goes through a `boost::unordered_map` whose keys
//! are strings. It decides between sentences of equal weight.
fn mulx(x: u64, y: u64) -> u64 {
    let r = x as u128 * y as u128;
    r as u64 ^ (r >> 64) as u64
}
/// boost::hash<std::string>
pub fn hash(s: &[u8]) -> u64 {
    const Q: u64 = 0x9e37_79b9_7f4a_7c15;
    const K: u64 = 0xdf44_2d22_ce48_59b9;
    let mut w = mulx(Q, K);
    let mut h = w ^ s.len() as u64;
    let mut chunks = s.chunks_exact(8);
    let read = |b: &[u8]| b.iter().rev().fold(0u64, |v, &x| v << 8 | x as u64);
    for c in &mut chunks {
        w = w.wrapping_add(Q);
        h ^= mulx(read(c).wrapping_add(w), K);
    }
    // the C++ reads the rest in overlapping pieces, which comes to the same number
    w = w.wrapping_add(Q);
    h ^= mulx(read(chunks.remainder()).wrapping_add(w), K);
    mulx(h.wrapping_add(w), K)
}
const SIZES: [usize; 12] = [13, 29, 53, 97, 193, 389, 769, 1543, 3079, 6151, 12289, 24593];
fn position(hash: u64, size: usize) -> usize {
    (hash as u32).wrapping_add((hash >> 32) as u32) as usize % size
}
/// Buckets, and the groups of 64 buckets in the order they are visited.
struct Table {
    buckets: Vec<Vec<usize>>,
    groups: Vec<usize>,
}
impl Table {
    fn new(size: usize) -> Table {
        Table { buckets: vec![Vec::new(); size], groups: Vec::new() }
    }
    fn insert(&mut self, item: usize, hash: u64) {
        let b = position(hash, self.buckets.len());
        // the last group always comes last; of the others, the one that was filled last comes first
        let g = b / 64;
        if g != self.buckets.len() / 64 && !self.groups.contains(&g) {
            self.groups.insert(0, g);
        }
        self.buckets[b].insert(0, item);
    }
    fn iterate(&self) -> impl Iterator<Item = usize> + '_ {
        let last = self.buckets.len() / 64;
        self.groups.iter().copied().chain([last]).flat_map(move |g| {
            self.buckets[g * 64..((g + 1) * 64).min(self.buckets.len())].iter().flatten().copied()
        })
    }
}
/// Keys are given in the order of insertion; the result refers to them by number.
pub fn iteration<'a>(keys: impl Iterator<Item = &'a str>) -> Vec<usize> {
    let hashes: Vec<u64> = keys.map(|k| hash(k.as_bytes())).collect();
    let mut size = 0;
    let mut t = Table::new(SIZES[0]);
    for (i, &h) in hashes.iter().enumerate() {
        if i >= SIZES[size] && size + 1 < SIZES.len() {
            size += 1;
            let mut bigger = Table::new(SIZES[size]);
            for b in &t.buckets {
                b.iter().for_each(|&k| bigger.insert(k, hashes[k]));
            }
            t = bigger;
        }
        t.insert(i, h);
    }
    t.iterate().collect()
}
