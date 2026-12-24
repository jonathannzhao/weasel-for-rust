// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Read-only reader of a LevelDB directory. Only `File::open` is used: no
//! LOCK, no recovery, no compaction, not one byte written.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use rayon::prelude::*;

use crate::merge::{Run, merge_runs};
use crate::{Error, Snapshot, Value, snappy};

const LOG_BLOCK: usize = 32768;
const FOOTER: usize = 48;
const MAGIC: u64 = 0xdb47_7524_8b80_fb57;

/// How a LevelDB directory was read. Counts only.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ReadReport {
    /// CURRENT or MANIFEST was unusable, so every table and log was taken.
    pub salvaged: bool,
    pub tables: usize,
    pub logs: usize,
    /// Tables, blocks or log fragments that could not be read and were skipped.
    pub damaged: usize,
}

/// Opens a LevelDB directory read-only.
pub fn read_leveldb(dir: &Path) -> Result<Snapshot, Error> {
    read_leveldb_with_report(dir).map(|r| r.0)
}

/// [`read_leveldb`] that also says whether anything was damaged.
pub fn read_leveldb_with_report(dir: &Path) -> Result<(Snapshot, ReadReport), Error> {
    // a running engine may compact a file away between listing and reading it
    let mut attempts = 0;
    loop {
        match read_once(dir) {
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound && attempts < 3 => {
                attempts += 1;
            }
            done => return done,
        }
    }
}

fn read_once(dir: &Path) -> Result<(Snapshot, ReadReport), Error> {
    let mut tables: Vec<(u64, PathBuf)> = Vec::new();
    let mut logs: Vec<(u64, PathBuf)> = Vec::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let number = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.parse().ok());
        let (Some(number), Some(ext)) = (number, path.extension()) else {
            continue;
        };
        if ext == "ldb" || ext == "sst" {
            tables.push((number, path));
        } else if ext == "log" {
            logs.push((number, path));
        }
    }
    tables.sort();
    logs.sort();

    // A usable manifest names the live tables; one that names a missing file
    // is as damaged as a missing one (LevelDB then runs RepairDB).
    let manifest = read_manifest(dir).filter(|m| {
        m.live
            .iter()
            .all(|n| tables.binary_search_by_key(n, |t| t.0).is_ok())
    });
    let salvaged = manifest.is_none();
    if let Some(m) = manifest {
        tables.retain(|t| m.live.contains(&t.0));
        logs.retain(|l| l.0 >= m.log_number || l.0 == m.prev_log_number);
    }
    if tables.is_empty() && logs.is_empty() && salvaged {
        return Err(Error::Corrupt("no table, log or manifest"));
    }

    let files: Vec<(bool, &PathBuf)> = tables
        .iter()
        .map(|t| (true, &t.1))
        .chain(logs.iter().map(|l| (false, &l.1)))
        .collect();
    let decoded: Vec<Decoded> = files
        .par_iter()
        .map(|&(is_table, path)| {
            let data = fs::read(path)?;
            let mut d = Decoded::default();
            if is_table {
                d.table(&data)?;
            } else {
                d.log(&data)?;
            }
            d.run.ensure_sorted();
            Ok(d)
        })
        .collect::<Result<_, Error>>()?;

    let mut report = ReadReport {
        salvaged,
        tables: tables.len(),
        logs: logs.len(),
        damaged: 0,
    };
    let mut meta = Vec::new();
    let mut runs = Vec::with_capacity(decoded.len());
    for d in decoded {
        report.damaged += d.damaged;
        meta.extend(d.meta);
        runs.push(d.run);
    }
    // newest first within a key, then keep that one
    meta.sort_by(|a, b| a.key.cmp(&b.key).then(b.tag.cmp(&a.tag)));
    meta.dedup_by(|later, first| later.key == first.key);
    let meta = meta
        .into_iter()
        .filter(|m| m.tag & 0xff != 0)
        .map(|m| (lossy(&m.key), lossy(&m.value)))
        .collect();
    Ok((
        Snapshot {
            meta,
            entries: merge_runs(runs)?,
        },
        report,
    ))
}

fn lossy(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

struct Meta {
    key: Vec<u8>,
    tag: u64,
    value: Vec<u8>,
}

#[derive(Default)]
struct Decoded {
    run: Run,
    meta: Vec<Meta>,
    damaged: usize,
}

impl Decoded {
    /// Routes a record the way `LevelDb::QueryMetadata` and `QueryAll` see it:
    /// metadata keys start with 0x01, entries start at " ".
    fn record(&mut self, key: &[u8], tag: u64, value: &[u8]) -> Result<(), Error> {
        match key.first() {
            Some(1) => self.meta.push(Meta {
                key: key[1..].to_vec(),
                tag,
                value: value.to_vec(),
            }),
            Some(&b) if b >= b' ' => {
                let mut v = Value::default();
                if tag & 0xff != 0 {
                    v.unpack(value);
                }
                self.run.push(&[key], tag, v)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn table(&mut self, data: &[u8]) -> Result<(), Error> {
        let Some(mut footer) = data
            .len()
            .checked_sub(FOOTER)
            .map(|at| &data[at..])
            .filter(|f| le64(&f[40..]) == Some(MAGIC))
        else {
            self.damaged += 1;
            return Ok(());
        };
        let mut index = Vec::new();
        let mut scratch = Vec::new();
        let handles = (|| {
            let _metaindex = handle(&mut footer)?;
            handle(&mut footer)
        })();
        let Some(index_block) = handles.and_then(|h| read_block(data, h, &mut index)) else {
            self.damaged += 1;
            return Ok(());
        };
        let mut blocks = Vec::new();
        let whole = for_each_in_block(index_block, |_, mut v| {
            match handle(&mut v) {
                Some(h) => blocks.push(h),
                None => self.damaged += 1,
            }
            Ok(())
        })?;
        self.damaged += usize::from(!whole);
        self.run = Run::with_capacity(data.len() * 2, data.len() / 20);
        for h in blocks {
            let Some(block) = read_block(data, h, &mut scratch) else {
                self.damaged += 1;
                continue;
            };
            let whole = for_each_in_block(block, |internal, value| {
                match internal.len().checked_sub(8) {
                    Some(n) => {
                        let tag = le64(&internal[n..]).unwrap_or(0);
                        self.record(&internal[..n], tag, value)
                    }
                    None => {
                        self.damaged += 1;
                        Ok(())
                    }
                }
            })?;
            self.damaged += usize::from(!whole);
        }
        Ok(())
    }

    fn log(&mut self, data: &[u8]) -> Result<(), Error> {
        let mut records = Vec::new();
        self.damaged += log_records(data, |r| records.push(r.to_vec()));
        for r in records {
            if !self.batch(&r)? {
                self.damaged += 1;
            }
        }
        Ok(())
    }

    /// One `WriteBatch`; false if it is cut short (earlier records stay).
    fn batch(&mut self, r: &[u8]) -> Result<bool, Error> {
        let Some((header, mut rest)) = r.split_at_checked(12) else {
            return Ok(false);
        };
        let mut seq = le64(header).unwrap_or(0);
        while let Some((&kind, tail)) = rest.split_first() {
            rest = tail;
            let Some(key) = slice(&mut rest) else {
                return Ok(false);
            };
            let value = match kind {
                0 => &[][..],
                1 => match slice(&mut rest) {
                    Some(v) => v,
                    None => return Ok(false),
                },
                _ => return Ok(false),
            };
            self.record(key, seq << 8 | u64::from(kind), value)?;
            seq = seq.wrapping_add(1) & (u64::MAX >> 8);
        }
        Ok(true)
    }
}

struct Manifest {
    live: BTreeSet<u64>,
    log_number: u64,
    prev_log_number: u64,
}

fn read_manifest(dir: &Path) -> Option<Manifest> {
    let current = fs::read_to_string(dir.join("CURRENT")).ok()?;
    let name = current.strip_suffix('\n')?;
    if !name.starts_with("MANIFEST-") || name.contains(['/', '\\']) {
        return None;
    }
    let data = fs::read(dir.join(name)).ok()?;
    let mut records = Vec::new();
    if log_records(&data, |r| records.push(r.to_vec())) != 0 {
        return None;
    }
    let mut files = BTreeSet::new(); // (level, number)
    let (mut log_number, mut prev_log_number) = (None, 0);
    for record in &records {
        let mut r = &record[..];
        while !r.is_empty() {
            match varint(&mut r)? {
                1 => {
                    slice(&mut r)?;
                }
                2 => log_number = Some(varint(&mut r)?),
                3 | 4 => {
                    varint(&mut r)?;
                }
                5 => {
                    varint(&mut r)?;
                    slice(&mut r)?;
                }
                6 => {
                    let key = (varint(&mut r)?, varint(&mut r)?);
                    files.remove(&key);
                }
                7 => {
                    let key = (varint(&mut r)?, varint(&mut r)?);
                    varint(&mut r)?;
                    slice(&mut r)?;
                    slice(&mut r)?;
                    files.insert(key);
                }
                9 => prev_log_number = varint(&mut r)?,
                _ => return None,
            }
        }
    }
    Some(Manifest {
        live: files.into_iter().map(|f| f.1).collect(),
        log_number: log_number?,
        prev_log_number,
    })
}

/// Reassembles the records of a log file as `log::Reader` does, skipping what
/// fails its checksum. Returns the number of places where data was dropped; a
/// record cut off at the end of the file is a normal crash tail and not counted.
fn log_records(data: &[u8], mut emit: impl FnMut(&[u8])) -> usize {
    let mut dropped = 0;
    let mut partial: Option<Vec<u8>> = None;
    for block in data.chunks(LOG_BLOCK) {
        let mut rest = block;
        while rest.len() >= 7 {
            let len = usize::from(u16::from_le_bytes([rest[4], rest[5]]));
            let kind = rest[6];
            if kind == 0 && len == 0 {
                break; // preallocated zeros
            }
            let Some(payload) = rest.get(7..7 + len) else {
                if block.len() == LOG_BLOCK {
                    dropped += 1;
                    partial = None;
                }
                break;
            };
            if unmask(&rest[..4]) != crc32c(&rest[6..7 + len]) {
                dropped += 1;
                partial = None;
                break;
            }
            rest = &rest[7 + len..];
            match kind {
                1 => {
                    partial = None;
                    emit(payload);
                }
                2 => partial = Some(payload.to_vec()),
                3 => match &mut partial {
                    Some(p) => p.extend_from_slice(payload),
                    None => dropped += 1,
                },
                4 => match partial.take() {
                    Some(mut p) => {
                        p.extend_from_slice(payload);
                        emit(&p);
                    }
                    None => dropped += 1,
                },
                _ => {
                    dropped += 1;
                    partial = None;
                }
            }
        }
    }
    dropped
}

/// Checks and decompresses the block at `(offset, size)`.
fn read_block<'a>(data: &'a [u8], h: (u64, u64), scratch: &'a mut Vec<u8>) -> Option<&'a [u8]> {
    let start = usize::try_from(h.0).ok()?;
    let end = start.checked_add(usize::try_from(h.1).ok()?)?;
    let raw = data.get(start..end.checked_add(1)?)?;
    let crc = data.get(end + 1..end.checked_add(5)?)?;
    if unmask(crc) != crc32c(raw) {
        return None;
    }
    let (kind, body) = raw.split_last()?;
    match kind {
        0 => Some(body),
        1 => {
            snappy::decompress(body, scratch)?;
            Some(scratch)
        }
        _ => None, // zstd: librime's LevelDB is built without it
    }
}

/// Visits the prefix-compressed entries of a block. Returns false if the block
/// is malformed part way.
fn for_each_in_block(
    block: &[u8],
    mut visit: impl FnMut(&[u8], &[u8]) -> Result<(), Error>,
) -> Result<bool, Error> {
    let Some(end) = block.len().checked_sub(4).and_then(|at| {
        let restarts = u32::from_le_bytes(block[at..].try_into().ok()?) as usize;
        at.checked_sub(restarts.checked_mul(4)?)
    }) else {
        return Ok(false);
    };
    let mut rest = &block[..end];
    let mut key = Vec::with_capacity(64);
    while !rest.is_empty() {
        let entry = (|| {
            let shared = usize::try_from(varint(&mut rest)?).ok()?;
            let unshared = usize::try_from(varint(&mut rest)?).ok()?;
            let value_len = usize::try_from(varint(&mut rest)?).ok()?;
            let (suffix, tail) = rest.split_at_checked(unshared)?;
            let (value, tail) = tail.split_at_checked(value_len)?;
            rest = tail;
            (shared <= key.len()).then_some((shared, suffix, value))
        })();
        let Some((shared, suffix, value)) = entry else {
            return Ok(false);
        };
        key.truncate(shared);
        key.extend_from_slice(suffix);
        visit(&key, value)?;
    }
    Ok(true)
}

pub(crate) fn varint(r: &mut &[u8]) -> Option<u64> {
    // almost every length in a user db fits one byte
    if let Some((&b, rest)) = r.split_first()
        && b < 0x80
    {
        *r = rest;
        return Some(u64::from(b));
    }
    let mut n = 0u64;
    for shift in (0..64).step_by(7) {
        let (&b, rest) = r.split_first()?;
        *r = rest;
        n |= u64::from(b & 0x7f) << shift;
        if b < 0x80 {
            return Some(n);
        }
    }
    None
}

fn slice<'a>(r: &mut &'a [u8]) -> Option<&'a [u8]> {
    let n = usize::try_from(varint(r)?).ok()?;
    let (s, rest) = r.split_at_checked(n)?;
    *r = rest;
    Some(s)
}

fn handle(r: &mut &[u8]) -> Option<(u64, u64)> {
    Some((varint(r)?, varint(r)?))
}

fn le64(b: &[u8]) -> Option<u64> {
    b.first_chunk::<8>().map(|c| u64::from_le_bytes(*c))
}

fn unmask(stored: &[u8]) -> u32 {
    let m = stored
        .first_chunk::<4>()
        .map_or(0, |c| u32::from_le_bytes(*c));
    m.wrapping_sub(0xa282_ead8).rotate_left(15)
}

/// CRC-32C (Castagnoli).
pub(crate) fn crc32c(data: &[u8]) -> u32 {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("sse4.2") {
        // SAFETY: the feature was detected on this CPU
        return unsafe { crc32c_sse42(data) };
    }
    let mut c = !0u32;
    for &b in data {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = (c >> 1) ^ (0x82f6_3b78 & (c & 1).wrapping_neg());
        }
    }
    !c
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse4.2")]
fn crc32c_sse42(data: &[u8]) -> u32 {
    use std::arch::x86_64::{_mm_crc32_u8, _mm_crc32_u64};
    let (words, tail) = data.as_chunks::<8>();
    let mut c = u64::from(!0u32);
    for w in words {
        c = _mm_crc32_u64(c, u64::from_le_bytes(*w));
    }
    let mut c = c as u32;
    for &b in tail {
        c = _mm_crc32_u8(c, b);
    }
    !c
}
