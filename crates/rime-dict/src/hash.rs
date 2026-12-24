// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! A small fast hasher (FxHash) and a content fingerprint. No protection against hostile keys is
//! needed: every key comes from the user's own dictionaries.
use std::hash::{BuildHasherDefault, Hasher};

#[derive(Default, Clone, Copy)]
pub struct Fx(u64);
const K: u64 = 0x517c_c1b7_2722_0a95;
impl Hasher for Fx {
    #[inline]
    fn write(&mut self, mut b: &[u8]) {
        while b.len() >= 8 {
            self.write_u64(u64::from_le_bytes(b[..8].try_into().unwrap()));
            b = &b[8..];
        }
        if b.len() >= 4 {
            self.write_u64(u32::from_le_bytes(b[..4].try_into().unwrap()) as u64);
            b = &b[4..];
        }
        for &x in b {
            self.write_u64(x as u64);
        }
    }
    #[inline]
    fn write_u64(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(K);
    }
    #[inline]
    fn write_u32(&mut self, v: u32) {
        self.write_u64(v as u64);
    }
    #[inline]
    fn write_u8(&mut self, v: u8) {
        self.write_u64(v as u64);
    }
    #[inline]
    fn write_usize(&mut self, v: usize) {
        self.write_u64(v as u64);
    }
    #[inline]
    fn finish(&self) -> u64 {
        // the multiplication mixes upwards only; hash tables look at both ends
        self.0 ^ (self.0 >> 29)
    }
}
pub type FxBuild = BuildHasherDefault<Fx>;
pub type FxHashMap<K, V> = std::collections::HashMap<K, V, FxBuild>;
pub type FxHashSet<K> = std::collections::HashSet<K, FxBuild>;

pub fn hash_bytes(b: &[u8]) -> u64 {
    let mut h = Fx::default();
    h.write(b);
    h.write_usize(b.len());
    h.finish()
}

/// Fingerprint of file contents, four lanes wide: about 20 GB/s, so checking whether a
/// dictionary changed costs less than opening it.
pub fn fingerprint(seed: u64, data: &[u8]) -> u64 {
    const P: [u64; 4] =
        [0x9e37_79b9_7f4a_7c15, 0xc2b2_ae3d_27d4_eb4f, 0x1656_67b1_9e37_79f9, 0x85eb_ca77_c2b2_ae63];
    let mut lanes = [seed ^ P[0], seed ^ P[1], seed ^ P[2], seed ^ P[3]];
    let mut chunks = data.chunks_exact(32);
    for c in &mut chunks {
        for (i, l) in lanes.iter_mut().enumerate() {
            let v = u64::from_le_bytes(c[i * 8..i * 8 + 8].try_into().unwrap());
            *l = (*l ^ v).wrapping_mul(P[i]).rotate_left(29);
        }
    }
    let mut h = lanes.iter().fold(data.len() as u64, |h, l| (h ^ l).wrapping_mul(P[0]).rotate_left(31));
    for &b in chunks.remainder() {
        h = (h ^ b as u64).wrapping_mul(P[1]);
    }
    h ^= h >> 32;
    h = h.wrapping_mul(P[2]);
    h ^ (h >> 29)
}
