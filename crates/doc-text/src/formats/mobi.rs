// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! PalmDOC and HUFF/CDIC, the compression inside mobi/azw/azw3/prc.
//!
//! The public crate for this format prints a line for every decoded symbol
//! and recurses without a limit, so a damaged book could fill the disk or the
//! stack. This reader is the same algorithm (HUFF/CDIC as described by
//! KindleUnpack, GPL-3.0) with every length checked and the output capped.
use crate::Error;

/// Output may grow to this before the caller's MAX_CHARS cap is applied.
const MAX_OUT: usize = 64 << 20;

pub struct Book {
    pub text: Vec<u8>,
    pub encoding: u32,
}

pub fn read(bytes: &[u8]) -> Result<Book, Error> {
    let records = records(bytes)?;
    if records.len() < 2 {
        return Err(Error::Damaged("mobi: no records".into()));
    }
    parse_header(bytes, &records)
}

#[derive(Clone)]
struct Record {
    at: usize,
    end: usize,
}

fn be16(b: &[u8], at: usize) -> u16 {
    if at + 2 <= b.len() { u16::from_be_bytes([b[at], b[at + 1]]) } else { 0 }
}
fn be32(b: &[u8], at: usize) -> u32 {
    if at + 4 <= b.len() { u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) } else { 0 }
}
fn records(bytes: &[u8]) -> Result<Vec<Record>, Error> {
    if bytes.len() < 78 {
        return Err(Error::Damaged("mobi: short header".into()));
    }
    let n = be16(bytes, 76) as usize;
    if n == 0 || n > 65_535 {
        return Err(Error::Damaged("mobi: bad record count".into()));
    }
    let list = 78usize;
    if list + n * 8 + 2 > bytes.len() {
        return Err(Error::Damaged("mobi: record list past end".into()));
    }
    let mut offsets = Vec::with_capacity(n);
    for i in 0..n {
        let at = list + i * 8;
        let off = be32(bytes, at) as usize;
        if off > bytes.len() {
            return Err(Error::Damaged("mobi: record offset past end".into()));
        }
        if let Some(prev) = offsets.last() {
            if off < *prev {
                return Err(Error::Damaged("mobi: record offsets backwards".into()));
            }
        }
        offsets.push(off);
    }
    // Palm databases may keep a few padding bytes at the end of every record;
    // they are not part of the compressed stream.
    let extra = be16(bytes, list + n * 8) as usize;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let at = offsets[i];
        let end = if i + 1 < n {
            offsets[i + 1].saturating_sub(extra).max(at).min(bytes.len())
        } else {
            bytes.len()
        };
        out.push(Record { at, end });
    }
    Ok(out)
}

struct Header {
    encoding: u32,
    first_content: usize,
    first_non_book: usize,
    compression: u16,
    first_huff: usize,
    huff_count: usize,
    text_length: usize,
    record_size: usize,
    boundary: Option<usize>,
}

fn parse_header(bytes: &[u8], records: &[Record]) -> Result<Book, Error> {
    let h = header(bytes, records, 0)?;
    let mut data = content(bytes, records, &h)?;
    if data.is_empty() {
        // A KF8-only or dual book: the second MOBI header sits at the EXTH
        // boundary record, usually after a "BOUNDARY" marker.
        if let Some(boundary) = h.boundary {
            if boundary < records.len() {
                let rec = &bytes[records[boundary].at..records[boundary].end];
                let skip = if rec.starts_with(b"BOUNDARY") { 16 } else { 0 };
                let shifted = Record { at: records[boundary].at + skip, end: records[boundary].end };
                let mut recs = records.to_vec();
                recs[boundary] = shifted;
                if let Ok(h2) = header(bytes, &recs, boundary) {
                    data = content(bytes, &recs, &h2)?;
                    return Ok(Book { text: data, encoding: h2.encoding });
                }
            }
        }
    }
    Ok(Book { text: data, encoding: h.encoding })
}

fn header(bytes: &[u8], records: &[Record], base: usize) -> Result<Header, Error> {
    let rec = &bytes[records[base].at..records[base].end];
    if rec.len() < 16 + 8 {
        return Err(Error::Damaged("mobi: short record 0".into()));
    }
    let compression = be16(rec, 0);
    let text_length = be32(rec, 4) as usize;
    let record_size = be16(rec, 10) as usize;
    let encryption = be16(rec, 12);
    let drm_offset = be32(rec, 168);
    if encryption != 0 || drm_offset != 0xFFFF_FFFF {
        return Err(Error::Locked);
    }
    if &rec[16..20] != b"MOBI" {
        return Err(Error::Damaged("mobi: no MOBI header".into()));
    }
    let mobi_len = be32(rec, 20) as usize;
    if mobi_len < 8 || 16 + mobi_len > rec.len() {
        return Err(Error::Damaged("mobi: bad MOBI header length".into()));
    }
    let fields = 24usize;
    let encoding = be32(rec, fields + 4);
    let first_non_book = be32(rec, fields + 56) as usize;
    let first_huff = be32(rec, fields + 88) as usize;
    let huff_count = be32(rec, fields + 92) as usize;
    let exth_flags = be32(rec, fields + 104);
    let first_content = be16(rec, fields + 168) as usize;
    let mut boundary = None;
    if exth_flags & 0x40 != 0 {
        let exth = 16 + mobi_len;
        if exth + 12 <= rec.len() && &rec[exth..exth + 4] == b"EXTH" {
            let count = be32(rec, exth + 8) as usize;
            let mut at = exth + 12;
            for _ in 0..count.min(4096) {
                if at + 8 > rec.len() {
                    break;
                }
                let kind = be32(rec, at);
                let len = be32(rec, at + 4) as usize;
                if len < 8 || at + len > rec.len() {
                    break;
                }
                if kind == 121 && len >= 12 {
                    boundary = Some(be32(rec, at + 8) as usize);
                }
                at += len;
            }
        }
    }
    if compression != 1 && compression != 2 && compression != 17480 {
        return Err(Error::Damaged("mobi: unknown compression".into()));
    }
    Ok(Header {
        encoding,
        first_content,
        first_non_book,
        compression,
        first_huff,
        huff_count,
        text_length,
        record_size: if record_size == 0 { 4096 } else { record_size },
        boundary,
    })
}

fn content(bytes: &[u8], records: &[Record], h: &Header) -> Result<Vec<u8>, Error> {
    if h.first_content >= records.len() {
        return Err(Error::Damaged("mobi: content starts past end".into()));
    }
    let end = h.first_non_book.min(records.len()).max(h.first_content + 1);
    let cap = if h.text_length > 0 { h.text_length.min(MAX_OUT) } else { MAX_OUT };
    let mut out = Vec::with_capacity(cap.min(1 << 20));
    if h.compression == 17480 {
        let huff_end = (h.first_huff + h.huff_count).min(records.len());
        if h.first_huff >= records.len() || h.first_huff >= huff_end {
            return Err(Error::Damaged("mobi: no huffman records".into()));
        }
        let mut huff = Huff::new();
        let first = &bytes[records[h.first_huff].at..records[h.first_huff].end];
        huff.load_huff(first)?;
        for i in h.first_huff + 1..huff_end {
            let rec = &bytes[records[i].at..records[i].end];
            huff.load_cdic(rec)?;
            if huff.dictionary.len() > 1_000_000 {
                return Err(Error::Damaged("mobi: huge dictionary".into()));
            }
        }
        for i in h.first_content..end {
            let rec = &bytes[records[i].at..records[i].end];
            let room = cap.saturating_sub(out.len()).min(h.record_size);
            let part = huff.unpack(rec, room)?;
            out.extend_from_slice(&part);
            if out.len() >= cap {
                break;
            }
        }
    } else {
        for i in h.first_content..end {
            let rec = &bytes[records[i].at..records[i].end];
            let room = cap.saturating_sub(out.len()).min(h.record_size);
            let part = if h.compression == 2 {
                palmdoc(rec, room)?
            } else {
                rec[..rec.len().min(room)].to_vec()
            };
            out.extend_from_slice(&part);
            if out.len() >= cap {
                break;
            }
        }
    }
    out.truncate(cap);
    Ok(out)
}

fn palmdoc(data: &[u8], cap: usize) -> Result<Vec<u8>, Error> {
    let mut out = Vec::with_capacity(data.len().saturating_mul(2).min(cap));
    let mut i = 0usize;
    while i < data.len() && out.len() < cap {
        let b = data[i];
        i += 1;
        match b {
            0x00 => out.push(0),
            0x01..=0x08 => {
                let n = b as usize;
                let end = (i + n).min(data.len());
                out.extend_from_slice(&data[i..end]);
                i = end;
            }
            0x09..=0x7F => out.push(b),
            0x80..=0xBF => {
                let Some(&b2) = data.get(i) else { break };
                i += 1;
                let distance = (((b as usize) & 0x3F) << 5) | ((b2 as usize) >> 3);
                let length = ((b2 as usize) & 7) + 3;
                if distance == 0 {
                    // The reference decoder reads the byte just written, which
                    // is still zero; damaged records use this as padding.
                    for _ in 0..length {
                        if out.len() >= cap {
                            break;
                        }
                        out.push(0);
                    }
                } else if distance > out.len() {
                    // A distance past the start of this record is damage; the
                    // reference decoder simply emits nothing.
                } else {
                    for _ in 0..length {
                        if out.len() >= cap {
                            break;
                        }
                        let c = out[out.len() - distance];
                        out.push(c);
                    }
                }
            }
            _ => {
                out.push(b' ');
                out.push(b ^ 0x80);
            }
        }
    }
    out.truncate(cap);
    Ok(out)
}

struct Huff {
    dict1: [(u8, bool, u64); 256],
    min: [u64; 33],
    max: [u64; 33],
    dictionary: Vec<Option<(Vec<u8>, bool)>>,
}

impl Huff {
    fn new() -> Self {
        Huff { dict1: [(0, false, 0); 256], min: [0; 33], max: [0; 33], dictionary: Vec::new() }
    }

    fn load_huff(&mut self, data: &[u8]) -> Result<(), Error> {
        if data.len() < 12 || &data[0..4] != b"HUFF" || be32(data, 4) != 0x18 {
            return Err(Error::Damaged("mobi: bad HUFF header".into()));
        }
        let off1 = be32(data, 8) as usize;
        let off2 = be32(data, 12) as usize;
        if off1 + 1024 > data.len() || off2 + 256 > data.len() {
            return Err(Error::Damaged("mobi: HUFF tables past end".into()));
        }
        for (i, slot) in self.dict1.iter_mut().enumerate() {
            let v = be32(data, off1 + 4 * i);
            let codelen = (v & 0x1F) as u8;
            let term = v & 0x80 != 0;
            if codelen == 0 || codelen > 32 {
                return Err(Error::Damaged("mobi: bad huffman code length".into()));
            }
            if codelen <= 8 && !term {
                return Err(Error::Damaged("mobi: bad huffman terminator".into()));
            }
            let maxcode = ((u64::from(v >> 8) + 1) << (32 - codelen)) - 1;
            *slot = (codelen, term, maxcode);
        }
        for codelen in 1..=32usize {
            let lo = be32(data, off2 + 8 * (codelen - 1));
            let hi = be32(data, off2 + 8 * (codelen - 1) + 4);
            self.min[codelen] = u64::from(lo) << (32 - codelen);
            self.max[codelen] = ((u64::from(hi) + 1) << (32 - codelen)) - 1;
        }
        Ok(())
    }

    fn load_cdic(&mut self, data: &[u8]) -> Result<(), Error> {
        if data.len() < 16 || &data[0..4] != b"CDIC" || be32(data, 4) != 0x10 {
            return Err(Error::Damaged("mobi: bad CDIC header".into()));
        }
        let phrases = be32(data, 8) as usize;
        let bits = be32(data, 12);
        if bits > 16 {
            return Err(Error::Damaged("mobi: bad CDIC bits".into()));
        }
        let room = phrases.saturating_sub(self.dictionary.len());
        let n = (1usize << bits).min(room);
        if 16 + 2 * n > data.len() {
            return Err(Error::Damaged("mobi: CDIC offsets past end".into()));
        }
        for i in 0..n {
            let off = be16(data, 16 + 2 * i) as usize;
            let at = 16 + off;
            if at + 2 > data.len() {
                return Err(Error::Damaged("mobi: CDIC phrase past end".into()));
            }
            let blen = be16(data, at) as usize;
            let len = blen & 0x7FFF;
            let at = at + 2;
            if at + len > data.len() {
                return Err(Error::Damaged("mobi: CDIC phrase past end".into()));
            }
            self.dictionary.push(Some((data[at..at + len].to_vec(), blen & 0x8000 != 0)));
        }
        Ok(())
    }

    fn unpack(&mut self, data: &[u8], cap: usize) -> Result<Vec<u8>, Error> {
        self.unpack_depth(data, cap, 0)
    }

    fn unpack_depth(&mut self, data: &[u8], cap: usize, depth: usize) -> Result<Vec<u8>, Error> {
        if depth > 16 {
            return Err(Error::Damaged("mobi: huffman nesting too deep".into()));
        }
        let mut out = Vec::with_capacity(cap.min(data.len().saturating_mul(4)).min(1 << 20));
        if data.is_empty() {
            return Ok(out);
        }
        let padded_len = data.len() + 8;
        let byte = |at: usize| -> u8 { data.get(at).copied().unwrap_or(0) };
        let read64 = |at: usize| -> u64 {
            if at + 8 <= padded_len {
                let mut v = 0u64;
                for k in 0..8 {
                    v = (v << 8) | u64::from(byte(at + k));
                }
                v
            } else {
                0
            }
        };
        let mut bits_left = (data.len() as i64) * 8;
        let mut pos = 0usize;
        let mut x = read64(0);
        let mut n = 32i64;
        loop {
            if n <= 0 {
                pos += 4;
                x = read64(pos);
                n += 32;
            }
            let code = ((x >> n) & 0xFFFF_FFFF) as u32;
            let (mut codelen, term, mut maxcode) = self.dict1[(code >> 24) as usize];
            if !term {
                while (codelen as usize) < 33 && u64::from(code) < self.min[codelen as usize] {
                    codelen += 1;
                }
                if codelen > 32 {
                    return Err(Error::Damaged("mobi: huffman code too long".into()));
                }
                maxcode = self.max[codelen as usize];
            }
            n -= i64::from(codelen);
            bits_left -= i64::from(codelen);
            if bits_left < 0 {
                break;
            }
            let index = ((maxcode.wrapping_sub(u64::from(code))) >> (32 - codelen)) as usize;
            let Some(slot) = self.dictionary.get(index) else {
                return Err(Error::Damaged("mobi: huffman index past dictionary".into()));
            };
            let Some((slice, flag)) = slot.clone() else {
                return Err(Error::Damaged("mobi: huffman phrase loops".into()));
            };
            let piece = if flag {
                slice
            } else {
                self.dictionary[index] = None;
                let decoded = self.unpack_depth(&slice, cap.saturating_sub(out.len()), depth + 1)?;
                self.dictionary[index] = Some((decoded.clone(), true));
                decoded
            };
            let room = cap.saturating_sub(out.len());
            if room == 0 {
                break;
            }
            if piece.len() > room {
                out.extend_from_slice(&piece[..room]);
                break;
            }
            out.extend_from_slice(&piece);
        }
        Ok(out)
    }
}
