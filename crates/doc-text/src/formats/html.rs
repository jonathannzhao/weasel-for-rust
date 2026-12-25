// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! HTML and XHTML by a tolerant scanner: no DOM, no CSS, no scripts.
use super::util::{decode_entities, decode_html, Out};
use crate::{Error, Input, Progress, Text};

const SKIP: &[&str] = &[
    "script", "style", "nav", "head", "template", "svg", "math", "iframe", "object", "canvas",
    "noscript", "audio", "video", "map", "form", "button", "select", "textarea",
];

const BLOCK: &[&str] = &[
    "p", "div", "br", "li", "ul", "ol", "dl", "dt", "dd", "h1", "h2", "h3", "h4", "h5", "h6",
    "section", "article", "header", "footer", "main", "aside", "blockquote", "pre", "table",
    "thead", "tbody", "tfoot", "tr", "td", "th", "caption", "figure", "figcaption", "hr", "address",
    "fieldset", "legend", "details", "summary", "body", "html",
];

const VOID: &[&str] = &[
    "br", "hr", "img", "meta", "link", "input", "source", "wbr", "area", "base", "col", "embed",
    "param", "track",
];

pub fn read(input: &Input) -> Result<Text, Error> {
    if matches!(
        super::util::kind(input.bytes),
        super::util::Kind::Zip
            | super::util::Kind::Compound
            | super::util::Kind::Rtf
            | super::util::Kind::Palm
    ) {
        if let Some(result) = super::content(input) {
            return result;
        }
    }
    let s = decode_html(input.bytes);
    let mut out = Out::with_capacity(s.len() / 3);
    extract(&s, &mut out, input.progress)?;
    out.finish_wrapped_with(input.progress)
}

/// The same scanner for HTML that sits inside another container (epub, mail,
/// chm, enex), where the bytes have already been decoded.
pub fn extract(s: &str, out: &mut Out, progress: &Progress) -> Result<(), Error> {
    let b = s.as_bytes();
    let mut i = 0usize;
    let mut text_from = 0usize;
    let mut skip: Option<(String, usize)> = None;
    let mut chunks = 0usize;
    while i < b.len() {
        let Some(lt) = memchr::memchr(b'<', &b[i..]).map(|x| i + x) else { break };
        if skip.is_none() && lt > text_from {
            push_text(&s[text_from..lt], out);
        }
        if lt + 4 <= b.len() && &b[lt..lt + 4] == b"<!--" {
            match find(b, lt + 4, b"-->") {
                Some(end) => i = end + 3,
                None => break,
            }
            text_from = i;
            continue;
        }
        if lt + 9 <= b.len() && &b[lt..lt + 9] == b"<![CDATA[" {
            if let Some(end) = find(b, lt + 9, b"]]>") {
                if skip.is_none() {
                    out.push(&s[lt + 9..end]);
                }
                i = end + 3;
            } else {
                break;
            }
            text_from = i;
            continue;
        }
        if lt + 2 <= b.len() && (b[lt + 1] == b'!' || b[lt + 1] == b'?') {
            match find(b, lt + 2, b">") {
                Some(end) => i = end + 1,
                None => break,
            }
            text_from = i;
            continue;
        }
        let Some(gt) = tag_end(b, lt + 1) else {
            // No '>' anywhere after this point: the rest is text.
            break;
        };
        let inner = &s[lt + 1..gt];
        let (closing, name, attrs) = parse_tag(inner);
        i = gt + 1;
        text_from = i;
        chunks += 1;
        if chunks % 4096 == 0 {
            progress.go_on()?;
            progress.set(i, b.len());
        }
        if name.is_empty() {
            continue;
        }
        if let Some((skip_name, depth)) = skip.as_mut() {
            if name == *skip_name {
                if closing {
                    *depth -= 1;
                    if *depth == 0 {
                        skip = None;
                    }
                } else if !is_void(&name) {
                    *depth += 1;
                }
            }
            continue;
        }
        if SKIP.contains(&name.as_str()) {
            if closing {
                continue;
            }
            if name == "script" || name == "style" || name == "head" || name == "template" {
                // Raw or whole-subtree text: jump to the matching close.
                if let Some(end) = find_close(b, i, &name) {
                    i = end;
                    text_from = i;
                    continue;
                }
                break;
            }
            skip = Some((name, 1));
            continue;
        }
        let block = BLOCK.contains(&name.as_str());
        if closing {
            if block {
                out.end_line();
            }
            continue;
        }
        if block {
            out.end_line();
        }
        if name == "img" {
            if let Some(alt) = attr(&attrs, "alt") {
                let alt = decode_entities(&alt);
                if !alt.trim().is_empty() {
                    out.push(&alt);
                    out.end_line();
                }
            }
        }
    }
    if skip.is_none() && text_from < b.len() {
        push_text(&s[text_from..], out);
    }
    out.end_line();
    Ok(())
}

fn push_text(t: &str, out: &mut Out) {
    if t.is_empty() {
        return;
    }
    let decoded = decode_entities(t);
    out.push(&decoded);
}

fn find(b: &[u8], from: usize, pat: &[u8]) -> Option<usize> {
    if from > b.len() || pat.is_empty() {
        return None;
    }
    memchr::memmem::find(&b[from..], pat).map(|x| from + x)
}

fn tag_end(b: &[u8], from: usize) -> Option<usize> {
    // A '>' inside an attribute value is rare, and the linear scan is worth
    // it: a page of unterminated '<' must not cost time quadratic in its size.
    memchr::memchr(b'>', &b[from..]).map(|at| from + at)
}

/// name in lower case, and the attribute text.
fn parse_tag(inner: &str) -> (bool, String, &str) {
    let bytes = inner.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let closing = bytes.get(i) == Some(&b'/');
    if closing {
        i += 1;
    }
    let start = i;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b':') {
        i += 1;
    }
    let name = inner[start..i].to_ascii_lowercase();
    (closing, name, &inner[i..])
}

fn is_void(name: &str) -> bool {
    VOID.contains(&name)
}

fn find_close(b: &[u8], from: usize, name: &str) -> Option<usize> {
    let mut pat = Vec::with_capacity(name.len() + 3);
    pat.extend_from_slice(b"</");
    pat.extend_from_slice(name.as_bytes());
    let mut at = from;
    while let Some(found) = find(b, at, &pat) {
        let after = found + pat.len();
        if after >= b.len() || b[after] == b'>' || b[after].is_ascii_whitespace() {
            let end = find(b, after, b">")?;
            return Some(end + 1);
        }
        at = after;
    }
    None
}

fn attr<'a>(attrs: &'a str, wanted: &str) -> Option<String> {
    let bytes = attrs.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' && bytes[i] != b'>' {
            i += 1;
        }
        let name = &attrs[start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if bytes.get(i) != Some(&b'=') {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let value;
        if let Some(&q) = bytes.get(i) {
            if q == b'"' || q == b'\'' {
                i += 1;
                let vs = i;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                value = &attrs[vs..i.min(attrs.len())];
                i += 1;
            } else {
                let vs = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
                value = &attrs[vs..i];
            }
        } else {
            break;
        }
        if name.eq_ignore_ascii_case(wanted) {
            return Some(value.to_string());
        }
    }
    None
}
