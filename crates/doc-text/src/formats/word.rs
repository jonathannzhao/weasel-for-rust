// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Word processors: docx/docm/dotx/dotm, odt/fodt, rtf.
use super::archive::Archive;
use super::util::{decode_entities, decode_xml, Kind, Out};
use crate::{Error, Input, Progress, Text};
use quick_xml::events::Event;
use quick_xml::Reader;

pub fn docx(input: &Input) -> Result<Text, Error> {
    if super::util::kind(input.bytes) != Kind::Zip {
        return super::content(input).unwrap_or_else(|| {
            Err(Error::Damaged("docx: not a zip container".into()))
        });
    }
    let mut archive = Archive::new(input.bytes)?;
    if !archive.names().iter().any(|n| n == "word/document.xml") {
        return super::from_zip(input);
    }
    let mut out = Out::new();
    for (i, part) in ["word/document.xml", "word/footnotes.xml", "word/endnotes.xml", "word/comments.xml"]
        .iter()
        .enumerate()
    {
        input.progress.go_on()?;
        input.progress.set(i, 4);
        if let Some(bytes) = archive.read(part)? {
            docx_part(&bytes, &mut out, input.progress)?;
            out.end_line();
        }
    }
    Ok(out.finish())
}

struct DocxState {
    del: usize,
    instr: usize,
    fallback: usize,
    in_run: bool,
    in_rpr: bool,
    hidden: bool,
    in_text: usize,
}

pub fn docx_part(bytes: &[u8], out: &mut Out, progress: &Progress) -> Result<(), Error> {
    let decoded = decode_xml(bytes);
    let mut reader = Reader::from_reader(decoded.as_bytes());
    reader.config_mut().trim_text(false);
    let mut buf = Vec::new();
    let mut st = DocxState {
        del: 0,
        instr: 0,
        fallback: 0,
        in_run: false,
        in_rpr: false,
        hidden: false,
        in_text: 0,
    };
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
            Event::Start(e) => {
                let name = e.name();
                match name.as_ref() {
                    "w:del" | "w:moveFrom" => st.del += 1,
                    "mc:Fallback" => st.fallback += 1,
                    "w:instrText" => st.instr += 1,
                    "w:t" => st.in_text += 1,
                    "w:r" => {
                        st.in_run = true;
                        st.hidden = false;
                    }
                    "w:rPr" => st.in_rpr = true,
                    "w:vanish" if st.in_run && st.in_rpr => st.hidden = true,
                    "w:tab" | "w:ptab" => out.space(),
                    "w:br" | "w:cr" => out.end_line(),
                    "w:noBreakHyphen" => out.push_char('-'),
                    _ => {}
                }
            }
            Event::Empty(e) => {
                let name = e.name();
                match name.as_ref() {
                    "w:vanish" if st.in_run && st.in_rpr => st.hidden = true,
                    "w:tab" | "w:ptab" => out.space(),
                    "w:br" | "w:cr" => out.end_line(),
                    "w:noBreakHyphen" => out.push_char('-'),
                    "w:p" | "w:tc" | "w:tr" => out.end_line(),
                    _ => {}
                }
            }
            Event::End(e) => {
                let name = e.name();
                match name.as_ref() {
                    "w:del" | "w:moveFrom" => st.del = st.del.saturating_sub(1),
                    "mc:Fallback" => st.fallback = st.fallback.saturating_sub(1),
                    "w:instrText" => st.instr = st.instr.saturating_sub(1),
                    "w:t" => st.in_text = st.in_text.saturating_sub(1),
                    "w:r" => {
                        st.in_run = false;
                        st.hidden = false;
                    }
                    "w:rPr" => st.in_rpr = false,
                    "w:p" | "w:tc" | "w:tr" | "w:tbl" | "w:txbxContent" => out.end_line(),
                    _ => {}
                }
            }
            Event::Text(e) => {
                if st.in_text > 0 && st.del == 0 && st.instr == 0 && st.fallback == 0 && !st.hidden {
                    let text = decode_entities(e.as_ref());
                    out.push(&text);
                }
            }
            Event::CData(e) => {
                if st.in_text > 0 && st.del == 0 && st.instr == 0 && st.fallback == 0 && !st.hidden {
                    out.push(e.as_ref());
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(())
}

pub fn odt(input: &Input) -> Result<Text, Error> {
    let mut out = Out::new();
    if super::util::kind(input.bytes) == Kind::Zip {
        let mut archive = Archive::new(input.bytes)?;
        let Some(content) = archive.read("content.xml")? else {
            // A Word or PowerPoint file that was named .odt goes by content.
            let names = archive.names();
            if names.iter().any(|n| {
                n == "word/document.xml" || n == "ppt/presentation.xml" || n == "xl/workbook.xml" || n == "META-INF/container.xml"
            }) {
                return super::from_zip(input);
            }
            return Err(Error::Damaged("odt: no content.xml".into()));
        };
        odf_part(&content, &mut out, input.progress, false)?;
    } else {
        // Flat ODT is one XML file.
        odf_part(input.bytes, &mut out, input.progress, false)?;
    }
    Ok(out.finish())
}

pub fn odp(input: &Input) -> Result<Text, Error> {
    if super::util::kind(input.bytes) != Kind::Zip {
        return super::content(input).unwrap_or_else(|| Err(Error::Damaged("odp: not a zip".into())));
    }
    let mut archive = Archive::new(input.bytes)?;
    let Some(content) = archive.read("content.xml")? else {
        let names = archive.names();
        if names.iter().any(|n| {
            n == "word/document.xml" || n == "ppt/presentation.xml" || n == "xl/workbook.xml" || n == "META-INF/container.xml"
        }) {
            return super::from_zip(input);
        }
        return Err(Error::Damaged("odp: no content.xml".into()));
    };
    let mut out = Out::new();
    odf_part(&content, &mut out, input.progress, true)?;
    Ok(out.finish())
}

const ODF_SKIP: &[&str] = &[
    "office:automatic-styles", "office:scripts", "office:font-face-decls", "office:styles",
    "office:master-styles", "text:tracked-changes", "text:sequence-decls",
    "text:notes-configuration", "text:note-citation", "office:meta", "office:settings",
    "text:variable-decls", "text:user-field-decls", "text:alphabetical-index-source",
    "text:illustration-index-source", "text:table-of-content-source", "text:bibliography-source",
];

pub fn odf_part(bytes: &[u8], out: &mut Out, progress: &Progress, slides: bool) -> Result<(), Error> {
    let decoded = decode_xml(bytes);
    let deletions = odf_deletions(decoded.as_bytes());
    let mut reader = Reader::from_reader(decoded.as_bytes());
    reader.config_mut().trim_text(false);
    let mut buf = Vec::new();
    let mut skip: Option<(String, usize)> = None;
    let mut changes: Vec<bool> = Vec::new();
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
            Event::Start(e) => {
                let local = e.name().into_inner();
                if let Some((skip_name, depth)) = skip.as_mut() {
                    if local == skip_name.as_str() {
                        *depth += 1;
                    }
                } else if ODF_SKIP.contains(&local) {
                    skip = Some((local.to_string(), 1));
                } else {
                    if local == "text:change-start" {
                        let id = attribute(&e, "text:change-id").unwrap_or_default();
                        changes.push(deletions.contains(&id));
                    } else if local == "text:change-end" {
                        changes.pop();
                    }
                    match local {
                        "text:s" => out.push_spaces(attr_number(&e, "text:c").unwrap_or(1)),
                        "text:tab" => out.space(),
                        "text:line-break" => out.end_line(),
                        "draw:page" if slides => {
                            if out.pages > 0 {
                                out.end_para();
                            }
                            out.pages += 1;
                        }
                        _ => {}
                    }
                }
            }
            Event::Empty(e) => {
                let local = e.name().into_inner();
                if skip.is_none() && !ODF_SKIP.contains(&local) {
                    if local == "text:change-start" {
                        let id = attribute(&e, "text:change-id").unwrap_or_default();
                        changes.push(deletions.contains(&id));
                    } else if local == "text:change-end" {
                        changes.pop();
                    }
                    match local {
                        "text:s" => out.push_spaces(attr_number(&e, "text:c").unwrap_or(1)),
                        "text:tab" => out.space(),
                        "text:line-break" => out.end_line(),
                        "text:p" | "text:h" | "text:table-cell" | "text:table-row" => out.end_line(),
                        _ => {}
                    }
                }
            }
            Event::End(e) => {
                let local = e.name().into_inner();
                if let Some((skip_name, depth)) = skip.as_mut() {
                    if local == skip_name.as_str() {
                        *depth -= 1;
                        if *depth == 0 {
                            skip = None;
                        }
                    }
                } else {
                    if local == "text:change-end" {
                        changes.pop();
                    }
                    match local {
                        "text:p" | "text:h" | "text:table-cell" | "text:table-row" => out.end_line(),
                        "draw:page" if slides => out.end_para(),
                        _ => {}
                    }
                }
            }
            Event::Text(e) => {
                if skip.is_none() && changes.iter().all(|d| !*d) {
                    let text = decode_entities(e.as_ref());
                    out.push(&text);
                }
            }
            Event::CData(e) => {
                if skip.is_none() && changes.iter().all(|d| !*d) {
                    out.push(e.as_ref());
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    out.end_line();
    Ok(())
}

fn attr_number(e: &quick_xml::events::BytesStart<'_>, wanted: &str) -> Option<usize> {
    for a in e.attributes().flatten() {
        if a.key.as_ref() == wanted {
            return a.value.trim().parse().ok();
        }
    }
    None
}

fn attribute(e: &quick_xml::events::BytesStart<'_>, wanted: &str) -> Option<String> {
    for a in e.attributes().flatten() {
        if a.key.as_ref() == wanted {
            return Some(a.value.to_string());
        }
    }
    None
}

/// Ids of the tracked-change regions that are deletions. The deleted words are
/// still in the body, surrounded by text:change-start/end, and must not be read.
fn odf_deletions(bytes: &[u8]) -> std::collections::HashSet<String> {
    let mut reader = Reader::from_reader(bytes);
    let mut buf = Vec::new();
    let mut region: Option<String> = None;
    let mut out = std::collections::HashSet::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                let name = e.name().into_inner();
                if name == "text:changed-region" {
                    region = attribute(&e, "text:id");
                } else if name == "text:deletion" {
                    if let Some(id) = &region {
                        out.insert(id.clone());
                    }
                }
            }
            Ok(Event::End(e)) => {
                if e.name().into_inner() == "text:changed-region" {
                    region = None;
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

// --------------------------------------------------------------------- RTF

pub fn rtf(input: &Input) -> Result<Text, Error> {
    if !input.bytes.starts_with(b"{\\rtf") {
        return super::content(input).unwrap_or_else(|| Err(Error::Damaged("rtf: no header".into())));
    }
    let mut out = Out::with_capacity(input.bytes.len() / 3);
    let b = input.bytes;
    let mut i = 0usize;
    let mut stack: Vec<(bool, bool)> = Vec::new();
    let mut skip = false;
    let mut hidden = false;
    let mut codepage = 1252u32;
    let mut pending: Vec<u8> = Vec::new();
    let mut fallback = 0usize;
    let mut uc = 1usize;
    let mut groups = 0usize;

    let flush = |pending: &mut Vec<u8>, out: &mut Out, skip: bool, hidden: bool, cp: u32| {
        if pending.is_empty() {
            return;
        }
        if !skip && !hidden {
            // Escaped bytes are in the declared code page, but some writers
            // put raw UTF-8 in an RTF file; if it is valid UTF-8, that is
            // more likely than a code page that happens to form it.
            if let Ok(s) = std::str::from_utf8(pending) {
                out.push(s);
            } else {
                let enc = rtf_encoding(cp);
                let (cow, _, _) = enc.decode(pending);
                out.push(&cow);
            }
        }
        pending.clear();
    };

    while i < b.len() {
        match b[i] {
            b'{' => {
                flush(&mut pending, &mut out, skip, hidden, codepage);
                stack.push((skip, hidden));
                groups += 1;
                if groups % 4096 == 0 {
                    input.progress.go_on()?;
                    input.progress.set(i, b.len());
                }
                i += 1;
            }
            b'}' => {
                flush(&mut pending, &mut out, skip, hidden, codepage);
                if let Some((s, h)) = stack.pop() {
                    skip = s;
                    hidden = h;
                }
                i += 1;
            }
            b'\\' => {
                if i + 1 >= b.len() {
                    break;
                }
                if b[i + 1] == b'\'' {
                    if i + 3 >= b.len() {
                        break;
                    }
                    let hex = &b[i + 2..i + 4];
                    let v = std::str::from_utf8(hex).ok().and_then(|s| u8::from_str_radix(s, 16).ok());
                    if let Some(v) = v {
                        if fallback > 0 {
                            fallback -= 1;
                        } else {
                            pending.push(v);
                        }
                    }
                    i += 4;
                    continue;
                }
                if b[i + 1] == b'*' {
                    flush(&mut pending, &mut out, skip, hidden, codepage);
                    skip = true;
                    i += 2;
                    continue;
                }
                if b[i + 1].is_ascii_alphabetic() {
                    let start = i + 1;
                    let mut j = start;
                    while j < b.len() && b[j].is_ascii_alphabetic() {
                        j += 1;
                    }
                    let word = std::str::from_utf8(&b[start..j]).unwrap_or("");
                    let mut param: Option<i64> = None;
                    let mut k = j;
                    let negative = b.get(k) == Some(&b'-');
                    if negative {
                        k += 1;
                    }
                    let ds = k;
                    while k < b.len() && b[k].is_ascii_digit() {
                        k += 1;
                    }
                    if k > ds {
                        let n = std::str::from_utf8(&b[ds..k]).ok().and_then(|s| s.parse::<i64>().ok());
                        param = n.map(|n| if negative { -n } else { n });
                    }
                    // One space after a control word is part of the syntax.
                    if b.get(k) == Some(&b' ') {
                        k += 1;
                    }
                    flush(&mut pending, &mut out, skip, hidden, codepage);
                    match word {
                        "par" | "line" | "sect" | "page" => out.end_line(),
                        "tab" => out.space(),
                        "emdash" => out.push("—"),
                        "endash" => out.push("–"),
                        "bullet" => out.push("•"),
                        "lquote" => out.push("‘"),
                        "rquote" => out.push("’"),
                        "ldblquote" => out.push("“"),
                        "rdblquote" => out.push("”"),
                        "ansicpg" => {
                            if let Some(n) = param {
                                if n > 0 {
                                    codepage = n as u32;
                                }
                            }
                        }
                        "uc" => {
                            if let Some(n) = param {
                                uc = n.max(0) as usize;
                            }
                        }
                        "u" => {
                            if let Some(n) = param {
                                let cp = if n < 0 { n + 65536 } else { n } as u32;
                                if !skip && !hidden {
                                    if let Some(c) = char::from_u32(cp) {
                                        out.push_char(c);
                                    }
                                }
                                fallback = uc;
                            }
                        }
                        "v" => hidden = param != Some(0),
                        "plain" | "pard" => hidden = false,
                        "fldrslt" => {
                            skip = false;
                            hidden = false;
                        }
                        "fonttbl" | "colortbl" | "stylesheet" | "info" | "pict" | "object"
                        | "header" | "headerl" | "headerr" | "headerf" | "footer" | "footerl"
                        | "footerr" | "footerf" | "fldinst" | "datafield" | "xe" | "tc" | "txe"
                        | "bkmkstart" | "bkmkend" | "listtable" | "listoverridetable"
                        | "rsidtbl" | "generator" | "themefonttbl" | "latentstyles"
                        | "datastore" | "xmlnstbl" | "filetbl" | "revtbl" | "pgp" | "shppict"
                        | "nonshppict" | "mathPr" | "mmathPr" | "ud" | "deleted" | "headerich" => {
                            skip = true;
                        }
                        "bin" => {
                            if let Some(n) = param {
                                i = k.saturating_add(n.max(0) as usize).min(b.len());
                                continue;
                            }
                        }
                        _ => {}
                    }
                    i = k;
                    continue;
                }
                // A control symbol.
                let sym = b[i + 1];
                flush(&mut pending, &mut out, skip, hidden, codepage);
                match sym {
                    b'\\' | b'{' | b'}' => {
                        if fallback > 0 {
                            fallback -= 1;
                        } else if !skip && !hidden {
                            out.push_char(sym as char);
                        }
                    }
                    b'~' => out.space(),
                    b'_' => out.push_char('-'),
                    b'-' => {}
                    b'\n' | b'\r' => out.end_line(),
                    b' ' => out.space(),
                    _ => {}
                }
                i += 2;
            }
            b'\r' | b'\n' => {
                flush(&mut pending, &mut out, skip, hidden, codepage);
                i += 1;
            }
            c => {
                if fallback > 0 {
                    fallback -= 1;
                } else if !skip && !hidden {
                    if c >= 0x80 {
                        pending.push(c);
                    } else {
                        flush(&mut pending, &mut out, skip, hidden, codepage);
                        out.push_char(c as char);
                    }
                }
                i += 1;
            }
        }
    }
    flush(&mut pending, &mut out, skip, hidden, codepage);
    out.finish_wrapped_with(input.progress)
}

fn rtf_encoding(cp: u32) -> &'static encoding_rs::Encoding {
    match cp {
        936 => encoding_rs::GBK,
        950 => encoding_rs::BIG5,
        932 => encoding_rs::SHIFT_JIS,
        949 => encoding_rs::EUC_KR,
        65001 => encoding_rs::UTF_8,
        _ => encoding_rs::WINDOWS_1252,
    }
}
