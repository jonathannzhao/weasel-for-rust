// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The old binary Office formats: Word 97 and PowerPoint 97 in a compound file.
use super::util::{decode, Kind, Out};
use crate::{Error, Input, Progress, Text};
use std::io::{Cursor, Read};

const STREAM_LIMIT: u64 = 160 << 20;

fn compound(bytes: &[u8]) -> Result<cfb::CompoundFile<Cursor<&[u8]>>, Error> {
    cfb::OpenOptions::new()
        .open_with(Cursor::new(bytes))
        .map_err(|e| Error::Damaged(format!("compound: {e}")))
}

fn stream(c: &mut cfb::CompoundFile<Cursor<&[u8]>>, names: &[&str], limit: u64) -> Result<Option<Vec<u8>>, Error> {
    for name in names {
        if c.is_stream(name) {
            let mut s = c.open_stream(name).map_err(|e| Error::Damaged(format!("compound: {e}")))?;
            let mut buf = Vec::new();
            s.by_ref()
                .take(limit.saturating_add(1))
                .read_to_end(&mut buf)
                .map_err(|e| Error::Damaged(format!("compound: {e}")))?;
            return Ok(Some(buf));
        }
    }
    Ok(None)
}

pub fn doc(input: &Input) -> Result<Text, Error> {
    if super::util::kind(input.bytes) != Kind::Compound {
        return super::content(input).unwrap_or_else(|| Err(Error::Damaged("doc: not a compound file".into())));
    }
    let mut c = compound(input.bytes)?;
    if c.exists("EncryptedPackage") || c.exists("EncryptionInfo") {
        return Err(Error::Locked);
    }
    let Some(word) = stream(&mut c, &["WordDocument", "/WordDocument"], 160 << 20)? else {
        return super::from_compound(input);
    };
    let mut out = Out::with_capacity(word.len() / 3);
    doc_word(&word, &mut c, &mut out, input.progress)?;
    out.finish_wrapped_with(input.progress)
}

fn u16le(b: &[u8], at: usize) -> u16 {
    if at + 2 <= b.len() { u16::from_le_bytes([b[at], b[at + 1]]) } else { 0 }
}
fn u32le(b: &[u8], at: usize) -> u32 {
    if at + 4 <= b.len() { u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) } else { 0 }
}

fn doc_word(
    word: &[u8],
    c: &mut cfb::CompoundFile<Cursor<&[u8]>>,
    out: &mut Out,
    progress: &Progress,
) -> Result<(), Error> {
    if word.len() < 0x20 {
        return Err(Error::Damaged("doc: short FIB".into()));
    }
    let ident = u16le(word, 0);
    if ident != 0xA5EC && ident != 0xA5DC {
        return Err(Error::Damaged("doc: bad FIB".into()));
    }
    let flags = u16le(word, 0x0A);
    if flags & 0x0100 != 0 {
        return Err(Error::Locked);
    }
    let which = flags & 0x0200 != 0;
    let table_name = if which { "1Table" } else { "0Table" };
    let table = stream(c, &[table_name, "/1Table", "/0Table"], 160 << 20)?;

    if ident == 0xA5DC || word.len() < 0x1AA {
        // Word 6/95: one story, ANSI text between fcMin and fcMac.
        let fc_min = u32le(word, 0x18) as usize;
        let fc_mac = u32le(word, 0x1C) as usize;
        let lid = u16le(word, 0x06);
        let end = fc_mac.min(word.len());
        if fc_min < end {
            let enc = if matches!(lid, 0x0804 | 0x0404 | 0x0C04 | 0x1004) {
                encoding_rs::GBK
            } else {
                encoding_rs::WINDOWS_1252
            };
            let (cow, _, _) = enc.decode(&word[fc_min..end]);
            doc_chars(&cow, out);
        }
        return Ok(());
    }

    let ccp_text = u32le(word, 0x4C) as usize;
    let ccp_ftn = u32le(word, 0x50) as usize;
    let ccp_hdd = u32le(word, 0x54) as usize;
    let ccp_mcr = u32le(word, 0x58) as usize;
    let ccp_atn = u32le(word, 0x5C) as usize;
    let ccp_edn = u32le(word, 0x60) as usize;
    let ccp_txbx = u32le(word, 0x64) as usize;
    let ccp_hdrtxbx = u32le(word, 0x68) as usize;

    // The stories we keep: body, footnotes, annotations, endnotes, text boxes.
    // Headers, macros and header text boxes are pages of furniture, not prose.
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut at = 0usize;
    for (n, keep) in [
        (ccp_text, true),
        (ccp_ftn, true),
        (ccp_hdd, false),
        (ccp_mcr, false),
        (ccp_atn, true),
        (ccp_edn, true),
        (ccp_txbx, true),
        (ccp_hdrtxbx, false),
    ] {
        if n == 0 {
            continue;
        }
        if keep {
            ranges.push((at, at + n));
        }
        at += n;
    }

    let fc_clx = 0x1A2usize;
    let lcb_clx = 0x1A6usize;
    if let Some(t) = &table {
        let fc = u32le(word, fc_clx) as usize;
        let lcb = u32le(word, lcb_clx) as usize;
        if lcb > 0 && fc < t.len() && fc + lcb <= t.len() {
            let hidden = hidden_runs(word, Some(t));
            if extract_pieces(word, &t[fc..fc + lcb], &hidden, &ranges, out, progress)? {
                return Ok(());
            }
        }
    }
    // No piece table: the text is between fcMin and fcMac, Unicode in Word 97.
    let fc_min = u32le(word, 0x18) as usize;
    let fc_mac = u32le(word, 0x1C) as usize;
    let end = fc_mac.min(word.len());
    if fc_min < end {
        let bytes = &word[fc_min..end];
        if bytes.len() % 2 == 0 && bytes.iter().filter(|b| **b == 0).count() * 20 > bytes.len() {
            let (cow, _, _) = encoding_rs::UTF_16LE.decode(bytes);
            doc_chars(&cow, out);
        } else {
            let (cow, _, _) = encoding_rs::WINDOWS_1252.decode(bytes);
            doc_chars(&cow, out);
        }
    }
    Ok(())
}

fn extract_pieces(
    word: &[u8],
    clx: &[u8],
    hidden: &[(u32, u32)],
    ranges: &[(usize, usize)],
    out: &mut Out,
    progress: &Progress,
) -> Result<bool, Error> {
    let mut p = 0usize;
    let mut plc: Option<&[u8]> = None;
    while p < clx.len() {
        match clx[p] {
            0x01 => {
                if p + 3 > clx.len() {
                    return Ok(false);
                }
                let cb = u16le(clx, p + 1) as usize;
                p = p.saturating_add(3 + cb);
            }
            0x02 => {
                if p + 5 > clx.len() {
                    return Ok(false);
                }
                let lcb = u32le(clx, p + 1) as usize;
                let start = p + 5;
                if start + lcb > clx.len() || lcb < 4 {
                    return Ok(false);
                }
                plc = Some(&clx[start..start + lcb]);
                break;
            }
            _ => return Ok(false),
        }
    }
    let Some(plc) = plc else { return Ok(false) };
    let n = (plc.len() - 4) / 12;
    if n == 0 {
        return Ok(false);
    }
    let cp_at = 0usize;
    let pcd_at = 4 * (n + 1);
    if pcd_at + 8 * n > plc.len() {
        return Ok(false);
    }
    let mut fields = Fields { stack: Vec::new() };
    for i in 0..n {
        if i % 256 == 0 {
            progress.go_on()?;
            progress.set(i, n);
        }
        let cp_start = u32le(plc, cp_at + 4 * i) as usize;
        let cp_end = u32le(plc, cp_at + 4 * (i + 1)) as usize;
        if cp_end <= cp_start {
            continue;
        }
        let fc_raw = u32le(plc, pcd_at + 8 * i + 2);
        let compressed = fc_raw & 0x4000_0000 != 0;
        let mut fc = (fc_raw & 0x3FFF_FFFF) as usize;
        if compressed {
            fc /= 2;
        }
        let count = cp_end - cp_start;
        let bytes = if compressed { count } else { count.saturating_mul(2) };
        if fc >= word.len() {
            continue;
        }
        let end = fc.saturating_add(bytes).min(word.len());
        let slice = &word[fc..end];
        let cow = if compressed {
            // Compressed pieces are one byte per character (ANSI). A CJK
            // document keeps its text in Unicode pieces, so cp1252 is right
            // for the compressed ones.
            let (cow, _, _) = encoding_rs::WINDOWS_1252.decode(slice);
            cow
        } else {
            let even = slice.len() & !1;
            let (cow, _, _) = encoding_rs::UTF_16LE.decode(&slice[..even]);
            cow
        };
        // Only the selected stories, which are contiguous CP ranges. Hidden
        // and deleted text is marked by character properties at an FC offset,
        // so the FC of every character is followed as well.
        let mut cp = cp_start;
        let mut off = 0usize;
        for ch in cow.chars() {
            if cp >= cp_end {
                break;
            }
            let fc_here = (fc + off) as u32;
            let keep = ranges.iter().any(|(a, b)| cp >= *a && cp < *b);
            if keep && !is_hidden(hidden, fc_here) {
                doc_char_state(ch, out, &mut fields);
            }
            let units = ch.len_utf16();
            cp += units;
            off += if compressed { units } else { units * 2 };
        }
    }
    out.end_line();
    Ok(true)
}

fn is_hidden(ranges: &[(u32, u32)], fc: u32) -> bool {
    match ranges.binary_search_by(|(start, _)| start.cmp(&fc)) {
        Ok(_) => true,
        Err(i) => i > 0 && ranges[i - 1].1 > fc,
    }
}

/// Runs marked hidden (sprmCFVanish) or deleted (sprmCFRMarkDel) in the CHPX
/// formatting. Their file offsets are compared with each character's FC.
fn hidden_runs(word: &[u8], table: Option<&[u8]>) -> Vec<(u32, u32)> {
    let Some(table) = table else { return Vec::new() };
    let fc = u32le(word, 0xFA) as usize;
    let lcb = u32le(word, 0xFE) as usize;
    if lcb < 4 || fc.checked_add(lcb).is_none_or(|end| end > table.len()) {
        return Vec::new();
    }
    let plc = &table[fc..fc + lcb];
    let n = (plc.len() - 4) / 8;
    let pn_at = 4 * (n + 1);
    let mut runs = Vec::new();
    for i in 0..n {
        let pn = u32le(plc, pn_at + 4 * i) as usize;
        let Some(base) = pn.checked_mul(512) else { continue };
        if base + 512 > word.len() {
            continue;
        }
        let crun = word[base + 511] as usize;
        // Four FCs and one property byte per run must fit in the block.
        if crun == 0 || 5 * crun + 4 > 512 {
            continue;
        }
        for r in 0..crun {
            let start = u32le(word, base + 4 * r);
            let end = u32le(word, base + 4 * (r + 1));
            let off = word[base + 4 * (crun + 1) + r] as usize;
            if off == 0 || start >= end {
                continue;
            }
            let at = base + off;
            let Some(&cb) = word.get(at) else { continue };
            let cb = cb as usize;
            if cb == 0 || at + 1 + cb > word.len() {
                continue;
            }
            let grpprl = &word[at + 1..at + 1 + cb];
            let mut hidden = false;
            let mut k = 0usize;
            while k + 2 < grpprl.len() {
                let op = u16::from_le_bytes([grpprl[k], grpprl[k + 1]]);
                if op == 0x083C || op == 0x0801 {
                    hidden = grpprl[k + 2] != 0;
                    k += 3;
                } else {
                    // Walk byte by byte: the operand layout of every sprm is
                    // long, and a false negative only keeps a word too many.
                    k += 1;
                }
            }
            if hidden {
                runs.push((start, end));
            }
        }
    }
    runs.sort_unstable();
    let mut merged: Vec<(u32, u32)> = Vec::with_capacity(runs.len());
    for (start, end) in runs {
        if let Some(last) = merged.last_mut() {
            if start <= last.1 {
                last.1 = last.1.max(end);
                continue;
            }
        }
        merged.push((start, end));
    }
    merged
}

struct Fields {
    stack: Vec<u8>,
}

fn doc_chars(s: &str, out: &mut Out) {
    let mut fields = Fields { stack: Vec::new() };
    for ch in s.chars() {
        doc_char_state(ch, out, &mut fields);
    }
    out.end_line();
}

fn doc_char_state(ch: char, out: &mut Out, fields: &mut Fields) {
    match ch {
        '\r' | '\u{07}' | '\u{0B}' | '\u{0C}' => out.end_line(),
        '\u{1E}' => out.push_char('-'),
        '\u{1F}' | '\u{01}' | '\u{02}' | '\u{05}' | '\u{08}' | '\u{00}' => {}
        '\u{13}' => fields.stack.push(1),
        '\u{14}' => {
            if let Some(top) = fields.stack.last_mut() {
                *top = 2;
            }
        }
        '\u{15}' => {
            fields.stack.pop();
        }
        '\t' => out.space(),
        c if c.is_control() => {}
        c => {
            if fields.stack.last() != Some(&1) {
                out.push_char(c);
            }
        }
    }
}

// -------------------------------------------------------------------- PPT

pub fn ppt(input: &Input) -> Result<Text, Error> {
    if super::util::kind(input.bytes) != Kind::Compound {
        return super::content(input).unwrap_or_else(|| Err(Error::Damaged("ppt: not a compound file".into())));
    }
    let mut c = compound(input.bytes)?;
    if c.exists("EncryptedSummary") || c.exists("EncryptionInfo") || c.exists("EncryptedPackage") {
        return Err(Error::Locked);
    }
    let Some(doc) = stream(&mut c, &["PowerPoint Document", "/PowerPoint Document"], STREAM_LIMIT)? else {
        return super::from_compound(input);
    };
    let mut out = Out::with_capacity(doc.len() / 8);
    let mut walk = Walk { b: &doc, out: &mut out, in_slide: 0, records: 0, progress: input.progress };
    walk.records(0, doc.len(), 0)?;
    out.end_line();
    Ok(out.finish())
}

struct Walk<'a, 'b> {
    b: &'a [u8],
    out: &'b mut Out,
    in_slide: usize,
    records: usize,
    progress: &'b Progress,
}

impl Walk<'_, '_> {
    fn records(&mut self, mut at: usize, end: usize, depth: usize) -> Result<(), Error> {
        if depth > 64 {
            return Ok(());
        }
        while at + 8 <= end && at + 8 <= self.b.len() {
            let ver_inst = u16le(self.b, at);
            let rec_type = u16le(self.b, at + 2);
            let len = u32le(self.b, at + 4) as usize;
            let payload = at + 8;
            let stop = payload.saturating_add(len).min(end).min(self.b.len());
            self.records += 1;
            if self.records % 4096 == 0 {
                self.progress.go_on()?;
            }
            let ver = ver_inst & 0xF;
            match rec_type {
                0x03EE => {
                    // A slide: its text, not the outline duplicate.
                    if self.out.pages > 0 {
                        self.out.end_para();
                    }
                    self.out.pages += 1;
                    self.in_slide += 1;
                    self.records(payload, stop, depth + 1)?;
                    self.in_slide -= 1;
                    self.out.end_para();
                }
                0x03F0 | 0x0FF0 | 0x03F8 | 0x03E8 | 0x0FF1 => {
                    // Notes, SlideListWithText (a duplicate of the slides),
                    // masters, and the Document container.
                    if rec_type == 0x03E8 {
                        self.records(payload, stop, depth + 1)?;
                    }
                }
                _ if ver == 0xF => {
                    self.records(payload, stop, depth + 1)?;
                }
                0x0FA0 => {
                    // TextCharsAtom: UTF-16LE.
                    let even = (stop - payload) & !1;
                    let (cow, _, _) = encoding_rs::UTF_16LE.decode(&self.b[payload..payload + even]);
                    if self.in_slide > 0 {
                        self.out.push(&cow);
                        self.out.end_line();
                    }
                }
                0x0FA8 => {
                    // TextBytesAtom: 8-bit text. A handful of high bytes in a
                    // run of ASCII is a western accent, not a two-byte code
                    // page; many high bytes are Chinese or Japanese.
                    if self.in_slide > 0 {
                        let bytes = &self.b[payload..stop];
                        let high = bytes.iter().filter(|b| **b >= 0x80).count();
                        let cow = if high * 8 >= bytes.len() {
                            decode(bytes)
                        } else {
                            let (cow, _, _) = encoding_rs::WINDOWS_1252.decode(bytes);
                            cow
                        };
                        self.out.push(&cow);
                        self.out.end_line();
                    }
                }
                _ => {}
            }
            at = stop;
        }
        Ok(())
    }
}
