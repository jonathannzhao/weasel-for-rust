// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Books: epub, fb2, mobi/azw/azw3/prc, chm.
use super::archive::Archive;
use super::util::{decode, decode_html, decode_xml, Out};
use crate::{Error, Input, Text};
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

pub fn read(input: &Input) -> Result<Text, Error> {
    match input.ending {
        "epub" => epub(input),
        "fb2" => fb2(input),
        "chm" => chm(input),
        _ => mobi_book(input),
    }
}

// -------------------------------------------------------------------- EPUB

pub fn epub(input: &Input) -> Result<Text, Error> {
    if super::util::kind(input.bytes) != super::util::Kind::Zip {
        return super::content(input).unwrap_or_else(|| Err(Error::Damaged("epub: not a zip".into())));
    }
    let mut archive = Archive::new(input.bytes)?;
    if let Some(enc) = archive.read("META-INF/encryption.xml")? {
        let text = String::from_utf8_lossy(&enc);
        if protects_text(&text) {
            return Err(Error::Locked);
        }
    }
    let opf_path = archive
        .read("META-INF/container.xml")?
        .and_then(|b| rootfile_path(&b))
        .unwrap_or_else(|| String::from("OEBPS/content.opf"));
    let (manifest, spine, title) = match archive.read(&opf_path)? {
        Some(opf) => parse_opf(&opf),
        None => (HashMap::new(), Vec::new(), None),
    };
    let base = directory(&opf_path);
    let mut chapters: Vec<String> = spine
        .iter()
        .filter_map(|id| manifest.get(id).cloned())
        .map(|href| resolve(&base, &href))
        .collect();
    if chapters.is_empty() {
        // No usable spine: every (X)HTML file in the container, in name order.
        chapters = archive
            .names()
            .into_iter()
            .filter(|n| {
                let l = n.to_ascii_lowercase();
                l.ends_with(".xhtml") || l.ends_with(".html") || l.ends_with(".htm")
            })
            .collect();
        chapters.sort();
        chapters.dedup();
    }
    let mut out = Out::new();
    if let Some(title) = title {
        let title = title.trim();
        if !title.is_empty() {
            out.push(title);
            out.end_line();
            out.end_para();
        }
    }
    let count = chapters.len();
    let mut read_pages = 0u32;
    for (i, name) in chapters.iter().enumerate() {
        input.progress.go_on()?;
        input.progress.set(i, count.max(1));
        let Some(bytes) = archive.read(name)? else { continue };
        let html = decode_html(&bytes);
        super::html::extract(&html, &mut out, input.progress)?;
        out.end_para();
        read_pages += 1;
        if out.cut {
            break;
        }
    }
    out.pages = read_pages;
    out.finish_wrapped_with(input.progress)
}

fn protects_text(encryption: &str) -> bool {
    let lower = encryption.to_ascii_lowercase();
    if !lower.contains("encrypteddata") {
        return false;
    }
    // Font obfuscation also uses this file; it does not protect the words.
    lower.contains(".xhtml") || lower.contains(".html") || lower.contains(".opf") || lower.contains("adobe")
}

fn rootfile_path(bytes: &[u8]) -> Option<String> {
    let decoded = decode_xml(bytes);
    let mut reader = Reader::from_reader(decoded.as_bytes());
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) if e.name().as_ref() == "rootfile" => {
                if let Some(path) = attribute(&e, "full-path") {
                    return Some(path);
                }
            }
            Ok(Event::Eof) | Err(_) => return None,
            _ => {}
        }
        buf.clear();
    }
}

fn parse_opf(bytes: &[u8]) -> (HashMap<String, String>, Vec<String>, Option<String>) {
    let decoded = decode_xml(bytes);
    let mut reader = Reader::from_reader(decoded.as_bytes());
    let mut buf = Vec::new();
    let mut manifest = HashMap::new();
    let mut spine = Vec::new();
    let mut title = None;
    let mut in_title = false;
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match e.name().as_ref() {
                "item" => {
                    if let (Some(id), Some(href)) = (attribute(&e, "id"), attribute(&e, "href")) {
                        manifest.insert(id, href);
                    }
                }
                "itemref" => {
                    if let Some(id) = attribute(&e, "idref") {
                        spine.push(id);
                    }
                }
                "dc:title" | "title" => in_title = true,
                _ => {}
            },
            Ok(Event::Empty(e)) => match e.name().as_ref() {
                "item" => {
                    if let (Some(id), Some(href)) = (attribute(&e, "id"), attribute(&e, "href")) {
                        manifest.insert(id, href);
                    }
                }
                "itemref" => {
                    if let Some(id) = attribute(&e, "idref") {
                        spine.push(id);
                    }
                }
                _ => {}
            },
            Ok(Event::Text(e)) if in_title => {
                let t = super::util::decode_entities(e.as_ref());
                title.get_or_insert_with(String::new).push_str(&t);
            }
            Ok(Event::End(e)) if matches!(e.name().as_ref(), "dc:title" | "title") => in_title = false,
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    (manifest, spine, title)
}

fn attribute(e: &BytesStart<'_>, wanted: &str) -> Option<String> {
    for a in e.attributes().flatten() {
        if a.key.as_ref() == wanted {
            return Some(a.value.to_string());
        }
    }
    None
}

fn directory(path: &str) -> String {
    match path.rfind('/') {
        Some(at) => path[..at].to_string(),
        None => String::new(),
    }
}

fn resolve(base: &str, href: &str) -> String {
    let href = href.split(['#', '?']).next().unwrap_or(href);
    let href = percent_decode(href);
    let joined = if href.starts_with('/') {
        href[1..].to_string()
    } else if base.is_empty() {
        href
    } else {
        format!("{base}/{href}")
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in joined.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    parts.join("/")
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0usize;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok();
            if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

// --------------------------------------------------------------------- FB2

pub fn fb2(input: &Input) -> Result<Text, Error> {
    let decoded = decode_xml(input.bytes);
    let mut reader = Reader::from_reader(decoded.as_bytes());
    reader.config_mut().trim_text(false);
    let mut buf = Vec::new();
    let mut out = Out::new();
    let mut skip: Option<(String, usize)> = None;
    let mut events = 0usize;
    loop {
        let event = match reader.read_event_into(&mut buf) {
            Ok(e) => e,
            Err(_) => break,
        };
        events += 1;
        if events % 8192 == 0 {
            input.progress.go_on()?;
        }
        match event {
            Event::Start(e) => {
                let name = e.name().into_inner().to_string();
                if let Some((skip_name, depth)) = skip.as_mut() {
                    if name == *skip_name {
                        *depth += 1;
                    }
                } else if matches!(name.as_str(), "binary" | "stylesheet" | "script") {
                    skip = Some((name, 1));
                } else if name == "section" {
                    out.pages = out.pages.saturating_add(1);
                    if out.pages > 1 {
                        out.end_para();
                    }
                }
            }
            Event::Empty(e) => {
                let name = e.name().into_inner().to_string();
                if skip.is_none() {
                    if name == "empty-line" {
                        out.end_line();
                    }
                }
            }
            Event::End(e) => {
                let name = e.name().into_inner().to_string();
                if let Some((skip_name, depth)) = skip.as_mut() {
                    if name == *skip_name {
                        *depth -= 1;
                        if *depth == 0 {
                            skip = None;
                        }
                    }
                } else if matches!(name.as_str(), "p" | "title" | "subtitle" | "v" | "text-author" | "book-title" | "annotation" | "stanza" | "epigraph") {
                    out.end_line();
                } else if name == "section" || name == "poem" {
                    out.end_para();
                }
            }
            Event::Text(e) => {
                if skip.is_none() {
                    out.push(&super::util::decode_entities(e.as_ref()));
                }
            }
            Event::CData(e) => {
                if skip.is_none() {
                    out.push(&e.as_ref());
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    out.end_line();
    out.finish_wrapped_with(input.progress)
}


// -------------------------------------------------------------------- MOBI

fn mobi_book(input: &Input) -> Result<Text, Error> {
    if super::util::kind(input.bytes) == super::util::Kind::Text {
        return super::plain::read(input);
    }
    if matches!(
        super::util::kind(input.bytes),
        super::util::Kind::Zip | super::util::Kind::Compound | super::util::Kind::Rtf | super::util::Kind::Html
    ) {
        if let Some(result) = super::content(input) {
            return result;
        }
    }
    let book = super::mobi::read(input.bytes)?;
    let content = match book.encoding {
        65001 => String::from_utf8_lossy(&book.text).into_owned(),
        1252 => {
            let (cow, _, _) = encoding_rs::WINDOWS_1252.decode(&book.text);
            cow.into_owned()
        }
        _ => decode(&book.text).into_owned(),
    };
    let mut out = Out::with_capacity(content.len() / 3);
    if content.contains('<') && content.contains('>') {
        let html = decode_html(content.as_bytes());
        super::html::extract(&html, &mut out, input.progress)?;
    } else {
        out.push(&content);
    }
    out.finish_wrapped_with(input.progress)
}

// --------------------------------------------------------------------- CHM

static TEMP: AtomicU64 = AtomicU64::new(0);

fn chm(input: &Input) -> Result<Text, Error> {
    if super::util::kind(input.bytes) != super::util::Kind::Compound
        && super::util::kind(input.bytes) != super::util::Kind::Binary
    {
        if let Some(result) = super::content(input) {
            return result;
        }
        if super::util::kind(input.bytes) == super::util::Kind::Text {
            return super::plain::read(input);
        }
    }
    // libchm reads from a File; a temporary copy is the only way to hand it
    // bytes that came from a memory-mapped input. Create it exclusively so a
    // planted symlink in the shared temporary folder cannot redirect the write.
    let (path, mut file) = {
        let mut opened = None;
        for _ in 0..16 {
            let n = TEMP.fetch_add(1, Ordering::Relaxed);
            let mut path: PathBuf = std::env::temp_dir();
            path.push(format!("doc-text-chm-{}-{n}.chm", std::process::id()));
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => {
                    opened = Some((path, file));
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(Error::Damaged(format!("chm: temp file: {e}"))),
            }
        }
        opened.ok_or_else(|| Error::Damaged("chm: cannot create a temporary file".into()))?
    };
    if let Err(e) = file.write_all(input.bytes) {
        drop(file);
        let _ = std::fs::remove_file(&path);
        return Err(Error::Damaged(format!("chm: temp file: {e}")));
    }
    drop(file);
    let result = chm_file(&path, input);
    let _ = std::fs::remove_file(&path);
    result
}

fn chm_file(path: &std::path::Path, input: &Input) -> Result<Text, Error> {
    let mut chm = libchm::ChmFile::open(path).map_err(|e| Error::Damaged(format!("chm: {e}")))?;
    let entries = chm
        .entries(libchm::EntrySel::NORMAL | libchm::EntrySel::FILES)
        .map_err(|e| Error::Damaged(format!("chm: {e}")))?;
    let mut pages: Vec<libchm::Entry> = entries
        .into_iter()
        .filter(|e| {
            let l = e.path.to_ascii_lowercase();
            (l.ends_with(".htm") || l.ends_with(".html") || l.ends_with(".xhtml") || l.ends_with(".txt"))
                && e.length <= 96 << 20
        })
        .collect();
    pages.sort_by(|a, b| a.path.cmp(&b.path));
    let mut out = Out::new();
    for (i, entry) in pages.iter().enumerate() {
        input.progress.go_on()?;
        input.progress.set(i, pages.len().max(1));
        let Ok(bytes) = chm.read(entry) else { continue };
        if entry.path.to_ascii_lowercase().ends_with(".txt") {
            out.push(&decode(&bytes));
        } else {
            let html = decode_html(&bytes);
            super::html::extract(&html, &mut out, input.progress)?;
        }
        out.end_para();
        out.pages += 1;
        if out.cut {
            break;
        }
    }
    out.finish_wrapped_with(input.progress)
}
