// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The model file: one header, a table of sections, then the sections, each aligned to 64 bytes and little endian.
//! Sections hold exactly what the kernels read, so the file is mapped and used in place.

use std::fs::File;
use std::marker::PhantomData;
use std::ops::Deref;
use std::path::Path;
use std::sync::Arc;

use memmap2::Mmap;

pub const MAGIC: [u8; 8] = *b"IMELM\r\n\x1a";
/// Raised whenever the layout of any section changes.
pub const VERSION: u32 = 1;
const HEADER: usize = 64;
const ENTRY: usize = 32;

/// What a section holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum Kind {
    Config = 1,
    /// Tokenizer: double array over the bytes of the pieces.
    Trie = 10,
    Scores = 11,
    Types = 12,
    TextEnds = 13,
    Text = 14,
    Position = 20,
    AttentionNorm = 21,
    FfnNorm = 22,
    FinalNorm = 23,
    /// Matrices. `Scale` and `Sum` go with an int8 matrix, one value per output.
    Qkv = 30,
    QkvScale = 31,
    QkvSum = 32,
    Projection = 33,
    ProjectionScale = 34,
    ProjectionSum = 35,
    /// The gate (first half of the outputs) and the up projection of the feed-forward part.
    GateUp = 36,
    GateUpScale = 37,
    GateUpSum = 38,
    Down = 39,
    DownScale = 40,
    DownSum = 41,
    /// The output layer.
    Head = 42,
    HeadScale = 43,
    HeadSum = 44,
    /// Token embedding, the same numbers as the output layer, but i16: [token][dimension]. Only the rows of the tokens
    /// that occur are ever read, so precision costs nothing here. Missing in an f32 file, where `Head` serves.
    Embedding = 45,
    EmbeddingScale = 46,
}

/// Plain values that may be read from any bytes.
///
/// # Safety
/// Every bit pattern has to be a valid value and there must be no padding.
pub unsafe trait Plain: Copy + 'static {}
unsafe impl Plain for u8 {}
unsafe impl Plain for i8 {}
unsafe impl Plain for i16 {}
unsafe impl Plain for u32 {}
unsafe impl Plain for i32 {}
unsafe impl Plain for u64 {}
unsafe impl Plain for f32 {}

/// A typed part of the mapped file; keeps the mapping alive.
pub struct Section<T> {
    ptr: *const T,
    len: usize,
    map: Arc<Mmap>,
    _type: PhantomData<T>,
}
// Read-only memory that lives as long as the mapping.
unsafe impl<T: Plain + Sync> Send for Section<T> {}
unsafe impl<T: Plain + Sync> Sync for Section<T> {}

impl<T> Section<T> {
    /// Asks the system to keep the whole file in memory. False if it does not; that does no harm.
    pub fn lock_file(&self) -> bool {
        lock(&self.map)
    }
}
#[cfg(windows)]
fn lock(bytes: &[u8]) -> bool {
    use windows_sys::Win32::System::Memory::VirtualLock;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessWorkingSetSize, SetProcessWorkingSetSize};
    // a process can lock what it is granted at least, less a little
    let room = bytes.len() + (4 << 20);
    let (mut least, mut most) = (0, 0);
    unsafe {
        let me = GetCurrentProcess();
        GetProcessWorkingSetSize(me, &mut least, &mut most) != 0
            && (least >= room || SetProcessWorkingSetSize(me, least + room, most.max(least) + room) != 0)
            && VirtualLock(bytes.as_ptr().cast(), bytes.len()) != 0
    }
}
#[cfg(not(windows))]
fn lock(_: &[u8]) -> bool {
    false
}

impl<T> Deref for Section<T> {
    type Target = [T];
    #[inline]
    fn deref(&self) -> &[T] {
        // The range and the alignment were checked in `Container::section`.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

/// An opened and checked file.
pub struct Container {
    map: Arc<Mmap>,
    table: Vec<Entry>,
}

#[derive(Clone, Copy)]
struct Entry {
    kind: u32,
    layer: u32,
    offset: usize,
    len: usize,
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

impl Container {
    pub fn open(path: &Path) -> Result<Container, String> {
        let fail = |what: &str| format!("{}: {what}", path.display());
        let file = File::open(path).map_err(|e| fail(&e.to_string()))?;
        // Nobody writes to an installed model; a new one gets a new file.
        let map = unsafe { Mmap::map(&file) }.map_err(|e| fail(&e.to_string()))?;
        let b: &[u8] = &map;
        if b.len() < HEADER || b[..8] != MAGIC {
            return Err(fail("not a language model file"));
        }
        let field = |at| u32_at(b, at).unwrap_or(0);
        if field(8) != VERSION {
            return Err(fail(&format!("format version {} instead of {VERSION}", field(8))));
        }
        let count = field(12) as usize;
        if u64_at(b, 16) != Some(b.len() as u64) || count > 4096 || b.len() < HEADER + count * ENTRY {
            return Err(fail("incomplete file"));
        }
        if u64_at(b, 24) != Some(hash(&b[HEADER..])) {
            return Err(fail("wrong checksum"));
        }
        let mut table = Vec::with_capacity(count);
        for i in 0..count {
            let at = HEADER + i * ENTRY;
            let wide = |at| usize::try_from(u64_at(b, at).unwrap_or(u64::MAX)).unwrap_or(usize::MAX);
            let e = Entry { kind: field(at), layer: field(at + 4), offset: wide(at + 16), len: wide(at + 24) };
            if !e.offset.is_multiple_of(64) || e.offset.checked_add(e.len).is_none_or(|end| end > b.len()) {
                return Err(fail("a section outside the file"));
            }
            table.push(e);
        }
        Ok(Container { map: Arc::new(map), table })
    }

    /// The section of `kind` for `layer`, which has to hold exactly `len` values.
    pub fn section<T: Plain>(&self, kind: Kind, layer: usize, len: usize) -> Result<Section<T>, String> {
        let s = self.any_section::<T>(kind, layer)?;
        if s.len != len {
            return Err(format!("{kind:?} of layer {layer} has {} values instead of {len}", s.len));
        }
        Ok(s)
    }

    pub fn any_section<T: Plain>(&self, kind: Kind, layer: usize) -> Result<Section<T>, String> {
        let e = (self.table.iter())
            .find(|e| e.kind == kind as u32 && e.layer as usize == layer)
            .ok_or_else(|| format!("{kind:?} of layer {layer} is missing"))?;
        let size = size_of::<T>();
        if e.len % size != 0 {
            return Err(format!("{kind:?} of layer {layer} is cut off"));
        }
        // Mappings start at a page and sections at a multiple of 64.
        let ptr = unsafe { self.map.as_ptr().add(e.offset) }.cast::<T>();
        debug_assert!(ptr.is_aligned());
        Ok(Section { ptr, len: e.len / size, map: self.map.clone(), _type: PhantomData })
    }
}

/// Collects sections and writes the file.
#[derive(Default)]
pub struct Builder {
    sections: Vec<(Kind, u32, Vec<u8>)>,
}

impl Builder {
    pub fn add<T: Plain>(&mut self, kind: Kind, layer: usize, values: &[T]) {
        // `Plain` has no padding; the machines this runs on are little endian.
        let bytes = unsafe { std::slice::from_raw_parts(values.as_ptr().cast::<u8>(), size_of_val(values)) };
        self.sections.push((kind, layer as u32, bytes.to_vec()));
    }

    pub fn finish(&self) -> Vec<u8> {
        let mut out = vec![0; HEADER + self.sections.len() * ENTRY];
        for (i, (kind, layer, bytes)) in self.sections.iter().enumerate() {
            out.resize(out.len().next_multiple_of(64), 0);
            let at = HEADER + i * ENTRY;
            out[at..at + 4].copy_from_slice(&(*kind as u32).to_le_bytes());
            out[at + 4..at + 8].copy_from_slice(&layer.to_le_bytes());
            let offset = out.len() as u64;
            out[at + 16..at + 24].copy_from_slice(&offset.to_le_bytes());
            out[at + 24..at + 32].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
            out.extend_from_slice(bytes);
        }
        out.resize(out.len().next_multiple_of(64), 0);
        let len = out.len() as u64;
        let sum = hash(&out[HEADER..]);
        out[..8].copy_from_slice(&MAGIC);
        out[8..12].copy_from_slice(&VERSION.to_le_bytes());
        out[12..16].copy_from_slice(&(self.sections.len() as u32).to_le_bytes());
        out[16..24].copy_from_slice(&len.to_le_bytes());
        out[24..32].copy_from_slice(&sum.to_le_bytes());
        out
    }
}

/// XXH64 with seed 0: fast enough to check the whole file on every start.
pub fn hash(data: &[u8]) -> u64 {
    const P1: u64 = 0x9E37_79B1_85EB_CA87;
    const P2: u64 = 0xC2B2_AE3D_27D4_EB4F;
    const P3: u64 = 0x1656_67B1_9E37_79F9;
    const P4: u64 = 0x85EB_CA77_C2B2_AE63;
    const P5: u64 = 0x27D4_EB2F_1656_67C5;
    let round = |acc: u64, v: u64| acc.wrapping_add(v.wrapping_mul(P2)).rotate_left(31).wrapping_mul(P1);
    let word = |b: &[u8]| u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]);
    let mut lanes = [P1.wrapping_add(P2), P2, 0, 0u64.wrapping_sub(P1)];
    let mut stripes = data.chunks_exact(32);
    for s in &mut stripes {
        for (lane, b) in lanes.iter_mut().zip(s.chunks_exact(8)) {
            *lane = round(*lane, word(b));
        }
    }
    let mut h = if data.len() >= 32 {
        let [a, b, c, d] = lanes;
        let mixed = (a.rotate_left(1).wrapping_add(b.rotate_left(7)))
            .wrapping_add(c.rotate_left(12))
            .wrapping_add(d.rotate_left(18));
        lanes.iter().fold(mixed, |h, &v| (h ^ round(0, v)).wrapping_mul(P1).wrapping_add(P4))
    } else {
        P5
    };
    h = h.wrapping_add(data.len() as u64);
    let mut words = stripes.remainder().chunks_exact(8);
    for b in &mut words {
        h = (h ^ round(0, word(b))).rotate_left(27).wrapping_mul(P1).wrapping_add(P4);
    }
    let mut rest = words.remainder();
    if rest.len() >= 4 {
        let v = u32::from_le_bytes([rest[0], rest[1], rest[2], rest[3]]) as u64;
        h = (h ^ v.wrapping_mul(P1)).rotate_left(23).wrapping_mul(P2).wrapping_add(P3);
        rest = &rest[4..];
    }
    for &b in rest {
        h = (h ^ (b as u64).wrapping_mul(P5)).rotate_left(11).wrapping_mul(P1);
    }
    h = (h ^ (h >> 33)).wrapping_mul(P2);
    h = (h ^ (h >> 29)).wrapping_mul(P3);
    h ^ (h >> 32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_is_xxh64() {
        // Values from the reference implementation (xxhsum -H1).
        assert_eq!(hash(b""), 0xEF46_DB37_51D8_E999);
        assert_eq!(hash(b"a"), 0xD24E_C4F1_A98C_6E5B);
        assert_eq!(hash(b"abc"), 0x44BC_2CF5_AD77_0999);
        assert_eq!(hash(b"The quick brown fox jumps over the lazy dog"), 0x0B24_2D36_1FDA_71BC);
    }
}
