// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Mail and notes: eml, mhtml, and the HTML inside an Evernote export.
use super::util::{decode, decode_entities, decode_xml, Out};
use crate::{Error, Input, Progress, Text};
use quick_xml::events::Event;
use quick_xml::Reader;
use std::collections::HashMap;

pub fn read(input: &Input) -> Result<Text, Error> {
    match input.ending {
        "enex" => enex(input),
        "mhtml" | "mht" => mhtml(input),
        _ => eml(input),
    }
}

fn eml(input: &Input) -> Result<Text, Error> {
    let mut out = Out::with_capacity(input.bytes.len() / 3);
    parse_message(input.bytes, &mut out, 0, true, input.progress)?;
    out.finish_wrapped_with(input.progress)
}

fn mhtml(input: &Input) -> Result<Text, Error> {
    let mut out = Out::with_capacity(input.bytes.len() / 3);
    parse_message(input.bytes, &mut out, 0, true, input.progress)?;
    out.finish_wrapped_with(input.progress)
}

fn parse_message(
    bytes: &[u8],
    out: &mut Out,
    depth: usize,
    top: bool,
    progress: &Progress,
) -> Result<(), Error> {
    if depth > 32 || bytes.is_empty() {
        return Ok(());
    }
    progress.go_on()?;
    let (head, body) = split_headers(bytes);
    let headers = parse_headers(head);
    if top {
        if let Some(subject) = headers.get("subject") {
            let s = decode_rfc2047(subject);
            if !s.trim().is_empty() {
                out.push(s.trim());
                out.end_line();
            }
        }
    }
    let (media, params) = content_type(headers.get("content-type").map(String::as_str).unwrap_or("text/plain"));
    let disposition = headers.get("content-disposition").map(|s| s.to_ascii_lowercase()).unwrap_or_default();
    if disposition.contains("attachment") {
        return Ok(());
    }
    if media.starts_with("multipart/") {
        let Some(boundary) = params.get("boundary") else { return Ok(()) };
        for part in split_parts(body, boundary) {
            parse_message(part, out, depth + 1, false, progress)?;
            if out.cut {
                break;
            }
        }
        return Ok(());
    }
    if media == "text/html" || media == "text/xhtml" || media == "application/xhtml+xml" {
        let decoded = transfer_decode(body, headers.get("content-transfer-encoding"));
        let text = decode_charset(&decoded, params.get("charset"));
        super::html::extract(&text, out, progress)?;
    } else if media.starts_with("text/") && media != "text/css" && media != "text/javascript" {
        let decoded = transfer_decode(body, headers.get("content-transfer-encoding"));
        let text = decode_charset(&decoded, params.get("charset"));
        out.push(&text);
        out.end_line();
    }
    Ok(())
}

fn split_headers(bytes: &[u8]) -> (&[u8], &[u8]) {
    if let Some(at) = memchr::memmem::find(bytes, b"\r\n\r\n") {
        (&bytes[..at], &bytes[at + 4..])
    } else if let Some(at) = memchr::memmem::find(bytes, b"\n\n") {
        (&bytes[..at], &bytes[at + 2..])
    } else {
        (bytes, &[])
    }
}

fn parse_headers(head: &[u8]) -> HashMap<String, String> {
    let text = String::from_utf8_lossy(head);
    let mut map = HashMap::new();
    let mut current: Option<(String, String)> = None;
    for line in text.lines() {
        if line.starts_with(' ') || line.starts_with('\t') {
            if let Some((_, value)) = current.as_mut() {
                value.push(' ');
                value.push_str(line.trim());
            }
            continue;
        }
        if let Some((name, value)) = current.take() {
            map.insert(name, value);
        }
        if let Some((name, value)) = line.split_once(':') {
            current = Some((name.trim().to_ascii_lowercase(), value.trim().to_string()));
        }
    }
    if let Some((name, value)) = current {
        map.insert(name, value);
    }
    map
}

fn content_type(value: &str) -> (String, HashMap<String, String>) {
    let mut params = HashMap::new();
    let mut parts = value.split(';');
    let media = parts.next().unwrap_or("text/plain").trim().to_ascii_lowercase();
    for p in parts {
        if let Some((k, v)) = p.split_once('=') {
            let v = v.trim().trim_matches('"').trim_matches('\'').to_string();
            params.insert(k.trim().to_ascii_lowercase(), v);
        }
    }
    (media, params)
}

fn transfer_decode(body: &[u8], encoding: Option<&String>) -> Vec<u8> {
    match encoding.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("base64") => base64_decode(body),
        Some("quoted-printable") => quoted_printable(body),
        _ => {
            // 7bit and 8bit are the bytes themselves; drop the final CRLF.
            let mut b = body.to_vec();
            while b.ends_with(b"\r\n") || b.ends_with(b"\n") {
                if b.ends_with(b"\r\n") {
                    b.truncate(b.len() - 2);
                } else {
                    b.truncate(b.len() - 1);
                }
            }
            b
        }
    }
}

fn decode_charset(bytes: &[u8], charset: Option<&String>) -> String {
    if let Some(label) = charset {
        if let Some(enc) = encoding_rs::Encoding::for_label(label.as_bytes()) {
            let (cow, _, _) = enc.decode(bytes);
            return cow.into_owned();
        }
    }
    decode(bytes).into_owned()
}

fn base64_decode(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4 + 3);
    let mut acc = 0u32;
    let mut bits = 0u32;
    for &b in input {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => continue,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

fn quoted_printable(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0usize;
    while i < input.len() {
        match input[i] {
            b'=' => {
                if i + 1 < input.len() && input[i + 1] == b'\n' {
                    i += 2;
                } else if i + 2 < input.len() && input[i + 1] == b'\r' && input[i + 2] == b'\n' {
                    i += 3;
                } else if i + 2 < input.len() {
                    let hex = std::str::from_utf8(&input[i + 1..i + 3]).ok();
                    if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                        out.push(v);
                        i += 3;
                    } else {
                        out.push(b'=');
                        i += 1;
                    }
                } else {
                    out.push(b'=');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    out
}

fn decode_rfc2047(s: &str) -> String {
    if !s.contains("=?") {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if i + 2 <= bytes.len() && &bytes[i..i + 2] == b"=?" {
            if let Some(end) = find_from(bytes, i + 2, b"?=") {
                let inner = &s[i + 2..end];
                let mut fields = inner.splitn(3, '?');
                let charset = fields.next().unwrap_or("");
                let enc = fields.next().unwrap_or("");
                let text = fields.next().unwrap_or("");
                let data = if enc.eq_ignore_ascii_case("b") {
                    base64_decode(text.as_bytes())
                } else if enc.eq_ignore_ascii_case("q") {
                    let mut v = Vec::with_capacity(text.len());
                    let tb = text.as_bytes();
                    let mut k = 0usize;
                    while k < tb.len() {
                        match tb[k] {
                            b'_' => {
                                v.push(b' ');
                                k += 1;
                            }
                            b'=' if k + 2 < tb.len() => {
                                let hex = std::str::from_utf8(&tb[k + 1..k + 3]).ok();
                                if let Some(x) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                                    v.push(x);
                                    k += 3;
                                } else {
                                    v.push(b'=');
                                    k += 1;
                                }
                            }
                            b => {
                                v.push(b);
                                k += 1;
                            }
                        }
                    }
                    v
                } else {
                    text.as_bytes().to_vec()
                };
                if let Some(enc) = encoding_rs::Encoding::for_label(charset.as_bytes()) {
                    let (cow, _, _) = enc.decode(&data);
                    out.push_str(&cow);
                } else {
                    out.push_str(&String::from_utf8_lossy(&data));
                }
                i = end + 2;
                while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
                    i += 1;
                }
                continue;
            }
        }
        let ch = s[i..].chars().next().unwrap_or('?');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn find_from(b: &[u8], from: usize, pat: &[u8]) -> Option<usize> {
    memchr::memmem::find(&b[from..], pat).map(|x| from + x)
}

fn split_parts<'a>(body: &'a [u8], boundary: &str) -> Vec<&'a [u8]> {
    let mut delim = Vec::with_capacity(boundary.len() + 2);
    delim.extend_from_slice(b"--");
    delim.extend_from_slice(boundary.as_bytes());
    let mut parts = Vec::new();
    let mut start: Option<usize> = None;
    let mut at = 0usize;
    while at <= body.len() {
        let end = memchr::memchr(b'\n', &body[at..]).map_or(body.len(), |x| at + x);
        let mut line_end = end;
        if line_end > at && body[line_end - 1] == b'\r' {
            line_end -= 1;
        }
        let line = &body[at..line_end];
        if line.starts_with(&delim) {
            if let Some(s) = start {
                parts.push(&body[s..at]);
            }
            let rest = &line[delim.len()..];
            if rest.starts_with(b"--") {
                return parts;
            }
            start = Some((end + 1).min(body.len()));
        }
        if end >= body.len() {
            break;
        }
        at = end + 1;
    }
    if let Some(s) = start {
        parts.push(&body[s..]);
    }
    parts
}

// -------------------------------------------------------------------- ENEX

pub fn enex(input: &Input) -> Result<Text, Error> {
    let decoded = decode_xml(input.bytes);
    let mut reader = Reader::from_reader(decoded.as_bytes());
    reader.config_mut().trim_text(false);
    let mut buf = Vec::new();
    let mut out = Out::new();
    let mut skip: Option<(String, usize)> = None;
    let mut in_title = false;
    let mut content: Option<String> = None;
    let mut events = 0usize;
    loop {
        let event = match reader.read_event_into(&mut buf) {
            Ok(e) => e,
            Err(_) => break,
        };
        events += 1;
        if events % 4096 == 0 {
            input.progress.go_on()?;
        }
        match event {
            Event::Start(e) => {
                let name = e.name().into_inner().to_string();
                if let Some((skip_name, depth)) = skip.as_mut() {
                    if name == *skip_name {
                        *depth += 1;
                    }
                } else if name == "resource" {
                    skip = Some((name, 1));
                } else if name == "title" {
                    in_title = true;
                } else if name == "content" {
                    content = Some(String::new());
                } else if name == "note" {
                    out.pages = out.pages.saturating_add(1);
                    if out.pages > 1 {
                        out.end_para();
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
                } else if name == "title" {
                    in_title = false;
                    out.end_line();
                } else if name == "content" {
                    if let Some(text) = content.take() {
                        let decoded = decode_entities(&text);
                        super::html::extract(&decoded, &mut out, input.progress)?;
                        out.end_para();
                    }
                }
            }
            Event::Text(e) => {
                if skip.is_none() {
                    if let Some(s) = content.as_mut() {
                        s.push_str(e.as_ref());
                    } else if in_title {
                        let t = decode_entities(e.as_ref());
                        out.push(&t);
                    }
                }
            }
            Event::CData(e) => {
                if skip.is_none() {
                    if let Some(s) = content.as_mut() {
                        s.push_str(e.as_ref());
                    } else if in_title {
                        let t = decode_entities(e.as_ref());
                        out.push(&t);
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    out.finish_wrapped_with(input.progress)
}
