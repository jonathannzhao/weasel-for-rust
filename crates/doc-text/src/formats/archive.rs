// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Reading zip containers without letting a bomb fill the memory.
//!
//! The `zip` crate was tried first, but a single flipped byte in the central
//! directory can make its constructor run for minutes. This reader parses the
//! same structures with every count, offset and length checked before use, so
//! a damaged archive is a quick error, and an entry never unpacks past a cap.
use crate::Error;
use std::collections::HashMap;
use std::io::Read;

/// No single member may unpack to more than this, nor all of them together.
const MAX_ENTRY: usize = 96 << 20;
const MAX_TOTAL: usize = 192 << 20;
/// Deflate cannot expand beyond roughly this factor; a corrupt size field is
/// not allowed to make us reserve 96 MB for a 600 byte member.
const MAX_RATIO: usize = 1032;

struct Entry {
    name: String,
    method: u16,
    flags: u16,
    packed: usize,
    unpacked: usize,
    local: usize,
}

pub struct Archive<'a> {
    bytes: &'a [u8],
    entries: Vec<Entry>,
    by_name: HashMap<String, usize>,
    total: usize,
}

impl<'a> Archive<'a> {
    pub fn new(bytes: &'a [u8]) -> Result<Self, Error> {
        let eocd = eocd_offset(bytes).ok_or_else(|| Error::Damaged("zip: no end of directory".into()))?;
        if eocd + 22 > bytes.len() {
            return Err(Error::Damaged("zip: short end of directory".into()));
        }
        let disk = u16(bytes, eocd + 4);
        let cd_disk = u16(bytes, eocd + 6);
        let on_disk = u16(bytes, eocd + 8) as usize;
        let total = u16(bytes, eocd + 10) as usize;
        let cd_size = u32(bytes, eocd + 12) as usize;
        let cd_at = u32(bytes, eocd + 16) as usize;
        if disk != 0 || cd_disk != 0 || on_disk != total {
            return Err(Error::Damaged("zip: multi-disk archive".into()));
        }
        if total > 100_000 {
            return Err(Error::Damaged("zip: too many members".into()));
        }
        if cd_at.checked_add(cd_size).is_none_or(|end| end > bytes.len()) {
            return Err(Error::Damaged("zip: directory past end".into()));
        }
        let mut entries = Vec::with_capacity(total);
        let mut at = cd_at;
        for _ in 0..total {
            if at + 46 > bytes.len() || u32(bytes, at) != 0x0201_4b50 {
                return Err(Error::Damaged("zip: bad directory entry".into()));
            }
            let flags = u16(bytes, at + 8);
            let method = u16(bytes, at + 10);
            let packed = u32(bytes, at + 20) as usize;
            let unpacked = u32(bytes, at + 24) as usize;
            let name_len = u16(bytes, at + 28) as usize;
            let extra_len = u16(bytes, at + 30) as usize;
            let comment_len = u16(bytes, at + 32) as usize;
            let local = u32(bytes, at + 42) as usize;
            if name_len > 4096 || at + 46 + name_len + extra_len + comment_len > bytes.len() {
                return Err(Error::Damaged("zip: bad directory name".into()));
            }
            if packed == u16::MAX as usize || unpacked == u16::MAX as usize || local == u32::MAX as usize {
                return Err(Error::Damaged("zip: zip64 is not supported".into()));
            }
            let name = String::from_utf8_lossy(&bytes[at + 46..at + 46 + name_len]).into_owned();
            entries.push(Entry { name, method, flags, packed, unpacked, local });
            at += 46 + name_len + extra_len + comment_len;
        }
        let mut by_name = HashMap::with_capacity(entries.len());
        for (i, e) in entries.iter().enumerate() {
            by_name.insert(e.name.clone(), i);
        }
        Ok(Archive { bytes, entries, by_name, total: 0 })
    }

    pub fn names(&self) -> Vec<String> {
        self.entries.iter().map(|e| e.name.clone()).collect()
    }

    pub fn read(&mut self, name: &str) -> Result<Option<Vec<u8>>, Error> {
        self.read_with(name, MAX_ENTRY)
    }

    pub fn read_with(&mut self, name: &str, limit: usize) -> Result<Option<Vec<u8>>, Error> {
        let Some(&index) = self.by_name.get(name) else { return Ok(None) };
        let entry = &self.entries[index];
        if entry.flags & 1 != 0 {
            return Err(Error::Locked);
        }
        let budget = MAX_TOTAL.saturating_sub(self.total);
        if budget == 0 {
            return Ok(None);
        }
        let cap = limit.min(MAX_ENTRY).min(budget);
        let b = self.bytes;
        if entry.local + 30 > b.len() || u32(b, entry.local) != 0x0403_4b50 {
            return Err(Error::Damaged("zip: bad local header".into()));
        }
        let name_len = u16(b, entry.local + 26) as usize;
        let extra_len = u16(b, entry.local + 28) as usize;
        let start = entry.local + 30 + name_len + extra_len;
        let end = start.checked_add(entry.packed).ok_or_else(|| Error::Damaged("zip: bad size".into()))?;
        if start > b.len() || end > b.len() {
            return Err(Error::Damaged("zip: member past end".into()));
        }
        let packed = &b[start..end];
        let mut out = Vec::new();
        match entry.method {
            0 => {
                let n = packed.len().min(entry.unpacked).min(cap);
                out.extend_from_slice(&packed[..n]);
            }
            8 => {
                let ratio_cap = packed.len().saturating_mul(MAX_RATIO).saturating_add(1024);
                let take = cap.min(ratio_cap).min(entry.unpacked.saturating_add(1));
                let mut decoder = flate2::read::DeflateDecoder::new(packed);
                decoder
                    .by_ref()
                    .take(take as u64)
                    .read_to_end(&mut out)
                    .map_err(|e| Error::Damaged(format!("zip: {e}")))?;
            }
            _ => return Err(Error::Damaged("zip: unsupported compression".into())),
        }
        if out.len() > cap {
            out.truncate(cap);
        }
        self.total = self.total.saturating_add(out.len());
        Ok(Some(out))
    }
}

fn eocd_offset(bytes: &[u8]) -> Option<usize> {
    let start = bytes.len().saturating_sub(65_557);
    memchr::memmem::rfind(&bytes[start..], b"PK\x05\x06").map(|at| start + at)
}

fn u16(b: &[u8], at: usize) -> u16 {
    if at + 2 <= b.len() { u16::from_le_bytes([b[at], b[at + 1]]) } else { 0 }
}
fn u32(b: &[u8], at: usize) -> u32 {
    if at + 4 <= b.len() { u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) } else { 0 }
}
