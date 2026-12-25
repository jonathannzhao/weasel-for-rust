// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Spreadsheets: xlsx/xlsm, xls/et, ods. Only words, one cell per line.
//!
//! All three are read here: the spreadsheet library that was tried first can
//! run for minutes on one corrupted byte of an old .xls, and the formats are
//! small enough to read directly. Every record length is checked first.
use super::archive::Archive;
use super::util::{decode, decode_entities, decode_xml, has_word, kind, Kind, Out};
use crate::{Error, Input, Progress, Text};
use quick_xml::events::Event;
use quick_xml::Reader as XmlReader;
use std::collections::HashSet;

pub fn read(input: &Input) -> Result<Text, Error> {
    let k = kind(input.bytes);
    match input.ending {
        "ods" => {
            if k == Kind::Zip {
                let probe = Archive::new(input.bytes)?;
                if probe.names().iter().any(|n| n == "content.xml") {
                    return read_ods(input);
                }
            } else {
                return super::content(input)
                    .unwrap_or_else(|| Err(Error::Damaged("spreadsheet: not a workbook".into())));
            }
        }
        "xls" | "et" => {
            if k == Kind::Compound {
                return read_xls(input);
            }
            return super::content(input)
                .unwrap_or_else(|| Err(Error::Damaged("spreadsheet: not a workbook".into())));
        }
        _ => {}
    }
    if k == Kind::Zip {
        let mut probe = Archive::new(input.bytes)?;
        if let Some(mime) = probe.read("mimetype")? {
            if String::from_utf8_lossy(&mime).to_ascii_lowercase().contains("spreadsheet") {
                return read_ods(input);
            }
        }
        let names = probe.names();
        if names.iter().any(|n| n == "xl/workbook.xml") {
            return read_xlsx(input);
        }
        if names.iter().any(|n| n == "content.xml") {
            return read_ods(input);
        }
        return super::from_zip(input);
    }
    if k == Kind::Compound {
        return read_xls(input);
    }
    super::content(input).unwrap_or_else(|| Err(Error::Damaged("spreadsheet: not a workbook".into())))
}

// -------------------------------------------------------------------- XLSX

fn read_xlsx(input: &Input) -> Result<Text, Error> {
    let mut archive = Archive::new(input.bytes)?;
    let Some(workbook) = archive.read("xl/workbook.xml")? else {
        return super::from_zip(input);
    };
    let sheets = xlsx_sheets(&workbook);
    let rels = match archive.read("xl/_rels/workbook.xml.rels")? {
        Some(r) => xlsx_rels(&r),
        None => Vec::new(),
    };
    let shared = match archive.read("xl/sharedStrings.xml")? {
        Some(s) => xlsx_shared(&s),
        None => Vec::new(),
    };
    let mut out = Out::new();
    out.pages = sheets.len().min(u32::MAX as usize) as u32;
    let mut seen: HashSet<String> = HashSet::new();
    for (i, (_, rid)) in sheets.iter().enumerate() {
        input.progress.go_on()?;
        input.progress.set(i, sheets.len().max(1));
        let Some(target) = rels.iter().find(|(id, _)| id == rid).map(|(_, t)| t.clone()) else { continue };
        let path = if let Some(stripped) = target.strip_prefix('/') {
            stripped.to_string()
        } else {
            format!("xl/{target}")
        };
        let Some(bytes) = archive.read(&path)? else { continue };
        xlsx_sheet(&bytes, &shared, &mut out, &mut seen, input.progress)?;
        if out.cut {
            break;
        }
    }
    if out.is_empty() && out.pages == 0 {
        return Ok(out.finish());
    }
    Ok(out.finish())
}

fn xlsx_sheets(workbook: &[u8]) -> Vec<(String, String)> {
    let decoded = decode_xml(workbook);
    let mut reader = XmlReader::from_reader(decoded.as_bytes());
    let mut buf = Vec::new();
    let mut sheets = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) if e.name().as_ref() == "sheet" => {
                let name = attr(&e, "name").unwrap_or_default();
                let rid = attr(&e, "r:id").or_else(|| attr(&e, "id")).unwrap_or_default();
                sheets.push((name, rid));
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    sheets
}

fn xlsx_rels(rels: &[u8]) -> Vec<(String, String)> {
    let decoded = decode_xml(rels);
    let mut reader = XmlReader::from_reader(decoded.as_bytes());
    let mut buf = Vec::new();
    let mut out = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) if e.name().as_ref() == "Relationship" => {
                if let (Some(id), Some(target)) = (attr(&e, "Id"), attr(&e, "Target")) {
                    out.push((id, target));
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

fn xlsx_shared(shared: &[u8]) -> Vec<String> {
    let decoded = decode_xml(shared);
    let mut reader = XmlReader::from_reader(decoded.as_bytes());
    let mut buf = Vec::new();
    let mut strings = Vec::new();
    let mut current = String::new();
    let mut in_t = 0usize;
    let mut in_si = false;
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match e.name().as_ref() {
                "si" => {
                    in_si = true;
                    current.clear();
                }
                "t" => in_t += 1,
                _ => {}
            },
            Ok(Event::Empty(e)) => {
                if e.name().as_ref() == "t" && in_si {
                    // empty run
                }
            }
            Ok(Event::End(e)) => match e.name().as_ref() {
                "t" => in_t = in_t.saturating_sub(1),
                "si" => {
                    in_si = false;
                    strings.push(std::mem::take(&mut current));
                }
                _ => {}
            },
            Ok(Event::Text(e)) => {
                if in_si && in_t > 0 {
                    current.push_str(&decode_entities(e.as_ref()));
                }
            }
            Ok(Event::CData(e)) => {
                if in_si && in_t > 0 {
                    current.push_str(e.as_ref());
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    strings
}

fn xlsx_sheet(
    bytes: &[u8],
    shared: &[String],
    out: &mut Out,
    seen: &mut HashSet<String>,
    progress: &Progress,
) -> Result<(), Error> {
    let decoded = decode_xml(bytes);
    let mut reader = XmlReader::from_reader(decoded.as_bytes());
    reader.config_mut().trim_text(false);
    let mut buf = Vec::new();
    let mut kind_attr = String::new();
    let mut in_v = 0usize;
    let mut in_is_t = 0usize;
    let mut value = String::new();
    let mut events = 0usize;
    loop {
        let event = match reader.read_event_into(&mut buf) {
            Ok(e) => e,
            Err(_) => break,
        };
        events += 1;
        if events % 8192 == 0 {
            progress.go_on()?;
        }
        match event {
            Event::Start(e) => match e.name().as_ref() {
                "c" => {
                    kind_attr = attr(&e, "t").unwrap_or_default();
                    value.clear();
                }
                "v" => in_v += 1,
                "t" if !kind_attr.is_empty() => in_is_t += 1,
                _ => {}
            },
            Event::End(e) => match e.name().as_ref() {
                "v" => in_v = in_v.saturating_sub(1),
                "t" if in_is_t > 0 => in_is_t = in_is_t.saturating_sub(1),
                "c" => {
                    let text = value.trim();
                    let keep = match kind_attr.as_str() {
                        "s" => text.parse::<usize>().ok().and_then(|i| shared.get(i)).cloned().unwrap_or_default(),
                        "inlineStr" | "str" | "d" => text.to_string(),
                        _ => String::new(),
                    };
                    if has_word(&keep) && seen.insert(keep.clone()) {
                        out.push(&keep);
                        out.end_line();
                    }
                    kind_attr.clear();
                    value.clear();
                }
                _ => {}
            },
            Event::Text(e) => {
                if in_v > 0 || in_is_t > 0 {
                    value.push_str(&decode_entities(e.as_ref()));
                }
            }
            Event::CData(e) => {
                if in_v > 0 || in_is_t > 0 {
                    value.push_str(e.as_ref());
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(())
}

fn attr(e: &quick_xml::events::BytesStart<'_>, wanted: &str) -> Option<String> {
    for a in e.attributes().flatten() {
        if a.key.as_ref() == wanted {
            return Some(a.value.to_string());
        }
    }
    None
}

// --------------------------------------------------------------------- XLS

fn read_xls(input: &Input) -> Result<Text, Error> {
    let mut compound = cfb::OpenOptions::new()
        .open_with(std::io::Cursor::new(input.bytes))
        .map_err(|e| Error::Damaged(format!("xls: {e}")))?;
    if compound.exists("EncryptedPackage") || compound.exists("EncryptionInfo") {
        return Err(Error::Locked);
    }
    let mut stream = ["Workbook", "Book"]
        .iter()
        .find(|name| compound.is_stream(name))
        .and_then(|name| compound.open_stream(name).ok());
    let Some(stream) = stream.as_mut() else {
        return super::content(input)
            .unwrap_or_else(|| Err(Error::Damaged("xls: no Workbook stream".into())));
    };
    let mut bytes = Vec::new();
    use std::io::Read;
    stream
        .by_ref()
        .take(160 << 20)
        .read_to_end(&mut bytes)
        .map_err(|e| Error::Damaged(format!("xls: {e}")))?;
    biff(&bytes, input.progress)
}

fn biff(stream: &[u8], progress: &Progress) -> Result<Text, Error> {
    let mut out = Out::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut shared: Vec<String> = Vec::new();
    let mut codepage = 1252u16;
    let mut biff8 = true;
    let mut pending_formula = false;
    let mut records = 0usize;
    let mut at = 0usize;
    while at + 4 <= stream.len() {
        let typ = u16le(stream, at);
        let len = u16le(stream, at + 2) as usize;
        if at + 4 + len > stream.len() {
            break;
        }
        let data = &stream[at + 4..at + 4 + len];
        at += 4 + len;
        records += 1;
        if records % 4096 == 0 {
            progress.go_on()?;
        }
        match typ {
            0x0809 | 0x0409 | 0x0209 | 0x0009 => {
                if len >= 2 {
                    biff8 = u16le(data, 0) >= 0x0600;
                }
            }
            0x0042 if len >= 2 => codepage = u16le(data, 0),
            0x0085 => {
                if sheet_name(data, biff8, codepage).is_some() {
                    out.pages = out.pages.saturating_add(1);
                }
            }
            0x00FC => {
                // SST and the CONTINUE records that continue its strings.
                let mut segments = vec![data];
                while at + 4 <= stream.len() && u16le(stream, at) == 0x003C {
                    let n = u16le(stream, at + 2) as usize;
                    if at + 4 + n > stream.len() {
                        break;
                    }
                    segments.push(&stream[at + 4..at + 4 + n]);
                    at += 4 + n;
                }
                shared = sst(&segments);
            }
            0x00FD if len >= 10 => {
                let index = u32le(data, 6) as usize;
                if let Some(s) = shared.get(index) {
                    keep(&mut out, &mut seen, s);
                }
            }
            0x0204 | 0x00D6 => {
                if let Some(s) = biff_string(data.get(6..).unwrap_or_default(), biff8, codepage) {
                    keep(&mut out, &mut seen, &s);
                }
            }
            0x0207 => {
                if pending_formula {
                    if let Some(s) = biff_string(data, biff8, codepage) {
                        keep(&mut out, &mut seen, &s);
                    }
                    pending_formula = false;
                }
            }
            0x0006 if len >= 14 => {
                pending_formula = data[6] == 0 && data[12] == 0xFF && data[13] == 0xFF;
            }
            _ => {}
        }
    }
    if out.pages == 0 && !out.is_empty() {
        out.pages = 1;
    }
    Ok(out.finish())
}

fn keep(out: &mut Out, seen: &mut HashSet<String>, s: &str) {
    let s = s.trim();
    if has_word(s) && seen.insert(s.to_string()) {
        out.push(s);
        out.end_line();
    }
}

fn sheet_name(data: &[u8], biff8: bool, codepage: u16) -> Option<String> {
    if data.len() < 8 {
        return None;
    }
    let cch = data[6] as usize;
    let mut at: usize = 7;
    let mut high = false;
    if biff8 {
        high = data.get(7)? & 1 != 0;
        at = 8;
    }
    let chars = if high { cch * 2 } else { cch };
    let end = at.checked_add(chars)?;
    let bytes = data.get(at..end)?;
    if high {
        Some(utf16(bytes))
    } else if biff8 {
        Some(bytes.iter().map(|b| *b as char).collect())
    } else {
        Some(decode_codepage(bytes, codepage))
    }
}

fn biff_string(data: &[u8], biff8: bool, codepage: u16) -> Option<String> {
    if data.len() < 2 {
        return None;
    }
    let cch = u16le(data, 0) as usize;
    let (high, at): (bool, usize) = if biff8 {
        (data.get(2)? & 1 != 0, 3)
    } else {
        (false, 2)
    };
    let chars = if high { cch.saturating_mul(2) } else { cch };
    let end = at.checked_add(chars)?;
    let bytes = data.get(at..end)?;
    if high {
        Some(utf16(bytes))
    } else if biff8 {
        // Compressed BIFF8 characters are one byte each, Latin-1.
        Some(bytes.iter().map(|b| *b as char).collect())
    } else {
        Some(decode_codepage(bytes, codepage))
    }
}

fn utf16(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    char::decode_utf16(units).map(|r| r.unwrap_or('\u{FFFD}')).collect()
}

fn decode_codepage(bytes: &[u8], codepage: u16) -> String {
    let enc = match codepage {
        936 => Some(encoding_rs::GBK),
        950 => Some(encoding_rs::BIG5),
        932 => Some(encoding_rs::SHIFT_JIS),
        949 => Some(encoding_rs::EUC_KR),
        65001 => Some(encoding_rs::UTF_8),
        _ => None,
    };
    match enc {
        Some(enc) => {
            let (cow, _, _) = enc.decode(bytes);
            cow.into_owned()
        }
        None => decode(bytes).into_owned(),
    }
}

/// Shared string table. `segments[0]` is the SST record, the rest are its
/// CONTINUE records; a CONTINUE that resumes character data starts with a new
/// one-byte option field.
fn sst(segments: &[&[u8]]) -> Vec<String> {
    if segments.is_empty() || segments[0].len() < 8 {
        return Vec::new();
    }
    let unique = u32le(segments[0], 4) as usize;
    let mut cursor = Sst { segments, si: 0, at: 8 };
    let mut out = Vec::new();
    for _ in 0..unique.min(1_000_000) {
        let before = cursor.position();
        let Some(s) = cursor.string() else { break };
        out.push(s);
        if cursor.position() == before {
            break;
        }
    }
    out
}

struct Sst<'a> {
    segments: &'a [&'a [u8]],
    si: usize,
    at: usize,
}

impl Sst<'_> {
    fn position(&self) -> (usize, usize) {
        (self.si, self.at)
    }

    fn segment(&self) -> &[u8] {
        self.segments.get(self.si).copied().unwrap_or_default()
    }

    fn read_u16(&mut self) -> Option<u16> {
        let s = self.segment();
        let v = u16::from_le_bytes([*s.get(self.at)?, *s.get(self.at + 1)?]);
        self.at += 2;
        Some(v)
    }

    fn read_u32(&mut self) -> Option<u32> {
        let s = self.segment();
        let v = u32::from_le_bytes([*s.get(self.at)?, *s.get(self.at + 1)?, *s.get(self.at + 2)?, *s.get(self.at + 3)?]);
        self.at += 4;
        Some(v)
    }

    fn skip(&mut self, mut n: usize) {
        while n > 0 {
            let left = self.segment().len().saturating_sub(self.at);
            if left == 0 {
                if self.si + 1 >= self.segments.len() {
                    self.si = self.segments.len();
                    self.at = 0;
                    return;
                }
                self.si += 1;
                self.at = 0;
                continue;
            }
            let take = left.min(n);
            self.at += take;
            n -= take;
        }
    }

    fn chars(&mut self, cch: usize, mut high: bool) -> Option<String> {
        let mut out = String::with_capacity(cch);
        let mut left = cch;
        while left > 0 {
            if self.at >= self.segment().len() {
                // Resume in the next CONTINUE; its first byte is the option
                // flags for the rest of the character data.
                self.si += 1;
                self.at = 0;
                let flags = *self.segment().first()?;
                high = flags & 1 != 0;
                self.at = 1;
            }
            let s = self.segment();
            let avail = s.len() - self.at;
            if high {
                let n = (avail / 2).min(left);
                if n == 0 {
                    self.at = s.len();
                    continue;
                }
                for k in 0..n {
                    let u = u16::from_le_bytes([s[self.at + 2 * k], s[self.at + 2 * k + 1]]);
                    out.push(char::from_u32(u32::from(u)).unwrap_or('\u{FFFD}'));
                }
                self.at += 2 * n;
                left -= n;
            } else {
                let n = avail.min(left);
                for &b in &s[self.at..self.at + n] {
                    out.push(b as char);
                }
                self.at += n;
                left -= n;
            }
        }
        Some(out)
    }

    fn string(&mut self) -> Option<String> {
        let cch = self.read_u16()? as usize;
        let flags = *self.segment().get(self.at)?;
        self.at += 1;
        let high = flags & 1 != 0;
        let runs = if flags & 0x8 != 0 { self.read_u16()? as usize } else { 0 };
        let ext = if flags & 0x4 != 0 { self.read_u32()? as usize } else { 0 };
        let s = self.chars(cch, high)?;
        self.skip(runs.saturating_mul(4));
        self.skip(ext);
        Some(s)
    }
}

fn u16le(b: &[u8], at: usize) -> u16 {
    if at + 2 <= b.len() { u16::from_le_bytes([b[at], b[at + 1]]) } else { 0 }
}
fn u32le(b: &[u8], at: usize) -> u32 {
    if at + 4 <= b.len() { u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) } else { 0 }
}

// --------------------------------------------------------------------- ODS

pub fn read_ods(input: &Input) -> Result<Text, Error> {
    let mut archive = Archive::new(input.bytes)?;
    let Some(content) = archive.read("content.xml")? else {
        return Err(Error::Damaged("ods: no content.xml".into()));
    };
    odf_table(&content, input.progress)
}

fn odf_table(bytes: &[u8], progress: &Progress) -> Result<Text, Error> {
    let decoded = decode_xml(bytes);
    let mut reader = XmlReader::from_reader(decoded.as_bytes());
    reader.config_mut().trim_text(false);
    let mut buf = Vec::new();
    let mut out = Out::new();
    let mut skip: Option<(String, usize)> = None;
    let mut numeric_cell = 0usize;
    let mut events = 0usize;
    loop {
        let event = match reader.read_event_into(&mut buf) {
            Ok(e) => e,
            Err(_) => break,
        };
        events += 1;
        if events % 4096 == 0 {
            progress.go_on()?;
        }
        match event {
            Event::Start(e) => {
                let name = e.name().into_inner();
                if let Some((skip_name, depth)) = skip.as_mut() {
                    if name == skip_name.as_str() {
                        *depth += 1;
                    }
                } else if matches!(
                    name,
                    "office:automatic-styles"
                        | "office:scripts"
                        | "office:font-face-decls"
                        | "office:styles"
                        | "office:settings"
                ) {
                    skip = Some((name.to_string(), 1));
                } else if name == "table:table" {
                    if out.pages > 0 {
                        out.end_para();
                    }
                    out.pages = out.pages.saturating_add(1);
                } else if name == "table:table-cell" {
                    if numeric_cell > 0 {
                        numeric_cell += 1;
                    } else if is_numeric_cell(&e) {
                        numeric_cell = 1;
                    }
                } else if name == "text:s" && numeric_cell == 0 {
                    let n = attr(&e, "text:c").and_then(|v| v.parse().ok()).unwrap_or(1);
                    out.push_spaces(n);
                } else if name == "text:tab" && numeric_cell == 0 {
                    out.space();
                } else if name == "text:line-break" && numeric_cell == 0 {
                    out.end_line();
                }
            }
            Event::Empty(e) => {
                let name = e.name().into_inner();
                if skip.is_none() && numeric_cell == 0 {
                    match name {
                        "text:s" => {
                            let n = attr(&e, "text:c").and_then(|v| v.parse().ok()).unwrap_or(1);
                            out.push_spaces(n);
                        }
                        "text:tab" => out.space(),
                        "text:line-break" | "text:p" | "text:h" | "table:table-cell" => out.end_line(),
                        _ => {}
                    }
                }
            }
            Event::End(e) => {
                let name = e.name().into_inner();
                if let Some((skip_name, depth)) = skip.as_mut() {
                    if name == skip_name.as_str() {
                        *depth -= 1;
                        if *depth == 0 {
                            skip = None;
                        }
                    }
                } else if name == "table:table-cell" {
                    if numeric_cell > 0 {
                        numeric_cell -= 1;
                        if numeric_cell == 0 {
                            out.end_line();
                        }
                    } else {
                        out.end_line();
                    }
                } else if name == "text:p" || name == "text:h" || name == "table:table-row" {
                    if numeric_cell == 0 {
                        out.end_line();
                    }
                } else if name == "table:table" {
                    out.end_para();
                }
            }
            Event::Text(e) => {
                if skip.is_none() && numeric_cell == 0 {
                    out.push(&decode_entities(e.as_ref()));
                }
            }
            Event::CData(e) => {
                if skip.is_none() && numeric_cell == 0 {
                    out.push(e.as_ref());
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(out.finish())
}

fn is_numeric_cell(e: &quick_xml::events::BytesStart<'_>) -> bool {
    matches!(
        attr(e, "office:value-type").as_deref(),
        Some("float" | "percentage" | "currency" | "date" | "time" | "boolean")
    )
}
