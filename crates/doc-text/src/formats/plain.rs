// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Plain text in every code page, subtitles, delimited tables, JSON.
use super::util::{decode, has_word, Kind, Out};
use crate::{Error, Input, Text, MAX_CHARS};

/// Every ending that goes here. A .md that is really GBK text is handled by
/// the markup reader, which decodes the same way; nothing to do here.
pub fn read(input: &Input) -> Result<Text, Error> {
    // The name may be wrong; a container is never plain text.
    if matches!(
        super::util::kind(input.bytes),
        Kind::Zip | Kind::Compound | Kind::Rtf | Kind::Palm | Kind::Html
    ) {
        if let Some(result) = super::content(input) {
            return result;
        }
    }
    match input.ending {
        "csv" | "tsv" => table(input),
        "json" => json(input),
        "ipynb" => ipynb(input),
        "srt" | "vtt" | "ass" | "ssa" | "lrc" => subtitle(input),
        _ => plain(input),
    }
}

pub fn plain(input: &Input) -> Result<Text, Error> {
    let s = decode(input.bytes);
    // An unknown binary that happened to have no zero byte is still not text.
    if input.ending.is_empty() && super::util::kind(input.bytes) == Kind::Binary {
        return Err(Error::Unknown);
    }
    finish(&s, input.progress)
}

fn finish(s: &str, progress: &crate::Progress) -> Result<Text, Error> {
    progress.go_on()?;
    // Anything past the character cap is never looked at, so the line list
    // of a huge file cannot grow without a bound.
    let (s, was_cut) = match s.char_indices().nth(MAX_CHARS) {
        Some((at, _)) => (&s[..at], true),
        None => (s, false),
    };
    // Only copy for a Carriage Return or a control byte; a file already in
    // Unix form goes straight to the line joining.
    let clean = if s.bytes().any(|b| b == b'\r' || b == 0 || (b < 0x20 && b != b'\n' && b != b'\t') || b == 0x7F) {
        std::borrow::Cow::Owned(normalize(s))
    } else {
        std::borrow::Cow::Borrowed(s)
    };
    let text = if clean.contains('\n') {
        super::util::join_wrapped_with(&clean, progress)?
    } else {
        clean.into_owned()
    };
    Ok(Text { text, cut: was_cut, ..Default::default() })
}

fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 1);
    let mut last_cr = false;
    for c in s.chars() {
        match c {
            '\r' => {
                out.push('\n');
                last_cr = true;
            }
            '\n' if last_cr => last_cr = false,
            '\n' => out.push('\n'),
            '\0' => {}
            c if c.is_control() && c != '\t' => {}
            c => {
                out.push(c);
                last_cr = false;
            }
        }
    }
    out
}

fn table(input: &Input) -> Result<Text, Error> {
    let s = decode(input.bytes);
    let sep = if input.ending == "tsv" { '\t' } else { ',' };
    let mut out = Out::with_capacity(s.len() / 2);
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = s.chars().peekable();
    let mut cells = 0usize;
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' if field.trim().is_empty() => {
                field.clear();
                quoted = true;
            }
            c if c == sep => {
                cell(&mut out, &field);
                field.clear();
                cells += 1;
            }
            '\r' => {}
            '\n' => {
                cell(&mut out, &field);
                field.clear();
                cells += 1;
                if cells > 0 {
                    out.end_line();
                }
                cells = 0;
            }
            c => field.push(c),
        }
    }
    cell(&mut out, &field);
    Ok(out.finish())
}

fn cell(out: &mut Out, field: &str) {
    let f = field.trim();
    if has_word(f) {
        out.push(f);
        out.end_line();
    }
}

fn json(input: &Input) -> Result<Text, Error> {
    let s = decode(input.bytes);
    let value: serde_json::Value =
        serde_json::from_str(&s).map_err(|e| Error::Damaged(format!("JSON: {e}")))?;
    let mut out = Out::new();
    walk_json(&value, &mut out, 0);
    Ok(out.finish())
}

fn walk_json(v: &serde_json::Value, out: &mut Out, depth: usize) {
    if depth > 256 {
        return;
    }
    match v {
        serde_json::Value::String(s) => {
            out.push(s);
            out.end_line();
        }
        serde_json::Value::Array(a) => {
            for v in a {
                walk_json(v, out, depth + 1);
            }
        }
        serde_json::Value::Object(o) => {
            // Only the values: keys are the program's names, not the writer's words.
            for (_, v) in o {
                walk_json(v, out, depth + 1);
            }
        }
        _ => {}
    }
}

fn ipynb(input: &Input) -> Result<Text, Error> {
    let s = decode(input.bytes);
    let value: serde_json::Value =
        serde_json::from_str(&s).map_err(|e| Error::Damaged(format!("ipynb: {e}")))?;
    let mut out = Out::new();
    let Some(cells) = value.get("cells").and_then(|c| c.as_array()) else {
        return Ok(out.finish());
    };
    out.pages = cells.len().min(u32::MAX as usize) as u32;
    for cell in cells {
        let kind = cell.get("cell_type").and_then(|c| c.as_str()).unwrap_or("");
        // Code is what the program must do, not what a person wrote.
        if kind != "markdown" && kind != "raw" {
            continue;
        }
        let Some(source) = cell.get("source") else { continue };
        match source {
            serde_json::Value::String(s) => {
                out.push(s);
                out.end_line();
            }
            serde_json::Value::Array(lines) => {
                for line in lines {
                    if let Some(s) = line.as_str() {
                        out.push(s);
                        out.end_line();
                    }
                }
            }
            _ => {}
        }
    }
    out.finish_wrapped_with(input.progress)
}

fn subtitle(input: &Input) -> Result<Text, Error> {
    let raw = decode(input.bytes);
    let s = normalize(&raw);
    let mut out = Out::with_capacity(s.len() / 2);
    match input.ending {
        "srt" => srt(&s, &mut out),
        "vtt" => vtt(&s, &mut out),
        "lrc" => lrc(&s, &mut out),
        _ => ass(&s, &mut out),
    }
    out.finish_wrapped_with(input.progress)
}

fn strip_markup_line(line: &str, out: &mut Out) {
    let mut clean = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(at) = rest.find('<') {
        clean.push_str(&rest[..at]);
        let tail = &rest[at..];
        if let Some(end) = tail.find('>') {
            rest = &tail[end + 1..];
        } else {
            clean.push_str(tail);
            rest = "";
            break;
        }
    }
    clean.push_str(rest);
    let clean = super::util::decode_entities(&clean);
    out.push(&clean);
}

fn srt(s: &str, out: &mut Out) {
    for block in s.split("\n\n") {
        let mut lines = block.lines().filter(|l| !l.trim().is_empty());
        let Some(first) = lines.next() else { continue };
        // A cue may or may not have a number before the timestamp.
        let body_start = if first.contains("-->") { Some(first) } else { lines.next() };
        let Some(stamp) = body_start else { continue };
        if !stamp.contains("-->") {
            continue;
        }
        for line in lines {
            strip_markup_line(line, out);
            out.end_line();
        }
    }
}

fn vtt(s: &str, out: &mut Out) {
    let mut in_cue = false;
    for line in s.lines() {
        let t = line.trim();
        if t.is_empty() {
            in_cue = false;
            continue;
        }
        if !in_cue {
            if t.starts_with("NOTE") || t.starts_with("STYLE") || t.starts_with("REGION") {
                continue;
            }
            if t.contains("-->") {
                in_cue = true;
            }
            // WEBVTT and the other headers have no words of the speaker.
            continue;
        }
        if t.starts_with("NOTE") || t.starts_with("STYLE") || t.starts_with("REGION") {
            in_cue = false;
            continue;
        }
        strip_markup_line(t, out);
        out.end_line();
    }
}

fn ass(s: &str, out: &mut Out) {
    let mut in_events = false;
    let mut fields = 10usize;
    let mut text_at = 9usize;
    for line in s.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_events = t.eq_ignore_ascii_case("[events]");
            continue;
        }
        if !in_events {
            continue;
        }
        if let Some(rest) = t.strip_prefix("Format:") {
            let names: Vec<&str> = rest.split(',').map(|x| x.trim()).collect();
            fields = names.len().max(1);
            text_at = names.iter().position(|n| n.eq_ignore_ascii_case("text")).unwrap_or(fields - 1);
            continue;
        }
        let Some(rest) = t.strip_prefix("Dialogue:") else { continue };
        let parts: Vec<&str> = rest.splitn(fields, ',').collect();
        let Some(text) = parts.get(text_at) else { continue };
        let mut clean = String::with_capacity(text.len());
        let mut depth = 0usize;
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '{' => depth += 1,
                '}' if depth > 0 => depth -= 1,
                _ if depth > 0 => {}
                '\\' => match chars.next() {
                    Some('N') | Some('n') => clean.push('\n'),
                    Some('h') => clean.push(' '),
                    Some(other) => clean.push(other),
                    None => {}
                },
                c => clean.push(c),
            }
        }
        for part in clean.split('\n') {
            out.push(part);
            out.end_line();
        }
    }
}

fn lrc(s: &str, out: &mut Out) {
    for line in s.lines() {
        let t = line.trim();
        let mut rest = t;
        let mut found = false;
        while rest.starts_with('[') {
            let Some(end) = rest.find(']') else { break };
            let tag = &rest[1..end];
            // [ti:], [ar:] and the like are metadata; [mm:ss.xx] is a time.
            let time = tag.chars().next().is_some_and(|c| c.is_ascii_digit())
                && tag.contains(':');
            if !time {
                rest = "";
                break;
            }
            found = true;
            rest = &rest[end + 1..];
        }
        if found && !rest.trim().is_empty() {
            out.push(rest);
            out.end_line();
        }
    }
}
