// SPDX-FileCopyrightText: 2008-2015 Jesse Beder
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause AND MIT
//! Reads YAML exactly as librime does through yaml-cpp 0.9 (singledocparser.cpp, parser.cpp, nodebuilder.cpp,
//! stream.cpp; MIT, Jesse Beder): same leniency, same refusals, first document only.

mod scan;

use std::borrow::Cow;
use std::collections::HashMap;

use crate::intern::Interner;
use crate::{ConfigError, Item, Map};
use scan::{Error, Kind, Result, Scanner, TagKind};

/// yaml-cpp refuses to nest deeper than this.
const MAX_DEPTH: usize = 500;
/// Aliases of aliases multiply; librime would run out of memory.
const MAX_ALIASED_NODES: usize = 1 << 18;

/// Nodes in document order. A collection is followed by its children, a map by alternating keys and values.
#[derive(Debug)]
pub(crate) enum Event<'a> {
    Null,
    Scalar(Cow<'a, str>),
    /// Repeats the node that starts at this index.
    Alias(usize),
    /// Number of elements.
    Seq(usize),
    /// Number of key-value pairs.
    Map(usize),
}

#[derive(Debug)]
pub(crate) struct Document<'a> {
    pub events: Vec<Event<'a>>,
    alias_targets: Vec<usize>,
}

pub(crate) fn parse(text: &str) -> std::result::Result<Item, ConfigError> {
    Ok(parse_document(text)?.to_item())
}

pub(crate) fn parse_document(text: &str) -> std::result::Result<Document<'_>, ConfigError> {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    Parser::new(text).document().map_err(|e| {
        let before = &text.as_bytes()[..e.pos.min(text.len())];
        let line_start = before.iter().rposition(|&c| c == b'\n').map_or(0, |i| i + 1);
        ConfigError::Yaml {
            line: 1 + before.iter().filter(|&&c| c == b'\n').count(),
            column: 1 + String::from_utf8_lossy(&before[line_start..]).chars().count(),
            message: e.message.into_owned(),
        }
    })
}

/// Parses the YAML header of a dict.yaml: everything up to and including the line "...".
/// Returns the header and the byte offset of the first line of the table.
pub fn parse_header(text: &str) -> std::result::Result<(Item, usize), ConfigError> {
    let mut header = String::new();
    let mut end = 0;
    for line in text.split_inclusive('\n') {
        end += line.len();
        // DictSettings::LoadDictHeader trims every line before the YAML parser sees it.
        let line = line.trim_end_matches([' ', '\t', '\n', '\x0B', '\x0C', '\r']);
        header.push_str(line);
        header.push('\n');
        if line == "..." {
            break;
        }
    }
    Ok((parse(&header)?, end))
}

/// What a text-mode `std::ifstream` hands to yaml-cpp, decoded to UTF-8. yaml-cpp guesses UTF-16 and UTF-32
/// from a byte order mark or from the zero bytes of an ASCII character at the start. (Text mode cuts such files off
/// at a byte 1A, which is half of "：" among others. That is not reproduced.)
pub(crate) fn decode_file(mut bytes: Vec<u8>) -> String {
    // The character 04 is yaml-cpp's end-of-input marker, so it is not let in here. In UTF-8 it is.
    let replace = |c: Option<char>| c.filter(|&c| c != '\u{4}').unwrap_or('\u{FFFD}');
    let utf32 = |b: &[u8], read: fn([u8; 4]) -> u32| -> String {
        b.as_chunks().0.iter().map(|c| replace(char::from_u32(read(*c)))).collect()
    };
    let utf16 = |b: &[u8], read: fn([u8; 2]) -> u16| -> String {
        let units = b.as_chunks().0.iter().map(|c| read(*c));
        char::decode_utf16(units).map(|c| replace(c.ok())).collect()
    };
    let is_ordinary = |c: u8| !matches!(c, 0 | 0xBB | 0xBF | 0xEF | 0xFE | 0xFF);
    match *bytes.as_slice() {
        // The mark itself stays in the text; the parser skips one.
        [0xFF, 0xFE, 0, 0, ..] => return utf32(&bytes, u32::from_le_bytes),
        [0, 0, 0xFE, 0xFF, ..] => return utf32(&bytes, u32::from_be_bytes),
        [0, 0, 0, ..] => return utf32(&bytes, u32::from_be_bytes),
        [c, 0, 0, 0, ..] if is_ordinary(c) => return utf32(&bytes, u32::from_le_bytes),
        [0xFF, 0xFE, ..] => return utf16(&bytes, u16::from_le_bytes),
        [0xFE, 0xFF, ..] => return utf16(&bytes, u16::from_be_bytes),
        [0, c, ..] if is_ordinary(c) => return utf16(&bytes, u16::from_be_bytes),
        [c, 0, ..] if is_ordinary(c) => return utf16(&bytes, u16::from_le_bytes),
        _ => {}
    }
    if cfg!(windows) {
        // Text mode stops at Ctrl-Z and turns CR LF into LF. The parser takes CR LF for one line break anyway, so
        // that only makes a difference when there are single CRs as well.
        if bytes.contains(&0x1A) {
            let end = bytes.iter().position(|&c| c == 0x1A).unwrap_or(bytes.len());
            bytes.truncate(end);
        }
        if bytes.windows(2).any(|w| w[0] == b'\r' && w[1] != b'\n') {
            let mut kept = Vec::with_capacity(bytes.len());
            for (i, &c) in bytes.iter().enumerate() {
                if !(c == b'\r' && bytes.get(i + 1) == Some(&b'\n')) {
                    kept.push(c);
                }
            }
            bytes = kept;
        }
    }
    String::from_utf8(bytes).unwrap_or_else(|e| decode_malformed(e.as_bytes()))
}

/// Text in some other encoding. yaml-cpp passes the bytes through and replaces them when it writes the result, not
/// quite like `String::from_utf8_lossy`: a complete sequence is one character, even if it is none that is allowed.
fn decode_malformed(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    let mut rest = bytes;
    while let Some((&lead, tail)) = rest.split_first() {
        let expected = match lead >> 4 {
            0..=7 => 0,
            12 | 13 => 1,
            14 => 2,
            15 => 3,
            _ => {
                out.push('\u{FFFD}');
                rest = tail;
                continue;
            }
        };
        let trailing = tail.iter().take(expected).take_while(|&&c| c & 0xC0 == 0x80).count();
        let (used, next) = tail.split_at(trailing);
        rest = next;
        let first = if expected == 0 { u32::from(lead) } else { u32::from(lead) & ((1 << (6 - expected)) - 1) };
        let code = used.iter().fold(first, |code, &c| code << 6 | u32::from(c & 0x3F));
        // An ASCII character in disguise must not become syntax.
        let is_allowed = trailing == expected && (expected == 0 || code >= 0x80);
        out.push(char::from_u32(code).filter(|_| is_allowed).unwrap_or('\u{FFFD}'));
    }
    out
}

impl Document<'_> {
    fn to_item(&self) -> Item {
        self.item(&mut 0, &mut Interner::new(), &mut HashMap::new())
    }

    /// Text of a map key; yaml-cpp reads a null key as "null".
    pub fn key(&self, i: usize) -> &str {
        match self.events.get(i) {
            Some(Event::Scalar(s)) => s,
            Some(&Event::Alias(target)) if target < i => self.key(target),
            _ => "null",
        }
    }

    fn item(&self, i: &mut usize, interner: &mut Interner, shared: &mut HashMap<usize, Item>) -> Item {
        let at = *i;
        *i += 1;
        let item = match self.events.get(at) {
            None | Some(Event::Null) => return Item::NULL,
            Some(Event::Alias(target)) => {
                return match (shared.get(target), self.events.get(*target)) {
                    (Some(item), _) => item.clone(),
                    // A map key with an anchor.
                    (None, Some(Event::Scalar(s))) => Item::from(&**s),
                    _ => Item::NULL,
                };
            }
            Some(Event::Scalar(s)) => Item::from(&**s),
            Some(&Event::Seq(n)) => (0..n).map(|_| self.item(i, interner, shared)).collect::<Vec<_>>().into(),
            Some(&Event::Map(n)) => {
                let mut pairs = Vec::with_capacity(n);
                for _ in 0..n {
                    let key = interner.key(self.key(*i));
                    *i += 1;
                    pairs.push((key, self.item(i, interner, shared)));
                }
                Map::from_pairs(pairs).into()
            }
        };
        if !self.alias_targets.is_empty() && self.alias_targets.contains(&at) {
            shared.insert(at, item.clone());
        }
        item
    }
}

/// Size of a node with aliases expanded.
#[derive(Clone, Copy)]
struct Extent {
    nodes: usize,
    levels: usize,
}

struct Parser<'a> {
    scanner: Scanner<'a>,
    doc: Document<'a>,
    tag_handles: HashMap<&'a str, &'a str>,
    /// Name of an anchor -> index of its node.
    anchors: HashMap<Cow<'a, str>, usize>,
    /// Index of a finished node with an anchor -> what it amounts to.
    extents: HashMap<usize, Extent>,
    /// Nodes that the aliases so far stand for.
    aliased_nodes: usize,
    /// Deepest level reached since the start of the innermost node with an anchor, aliases expanded.
    deepest: usize,
    /// Collections that are not finished yet: index, and whether it is a flow sequence.
    open: Vec<(usize, bool)>,
    /// A map key that is itself a collection; librime cannot convert it.
    bad_key: Option<usize>,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Parser<'a> {
        Parser {
            scanner: Scanner::new(text),
            doc: Document { events: Vec::with_capacity(text.len() / 8), alias_targets: Vec::new() },
            tag_handles: HashMap::new(),
            anchors: HashMap::new(),
            extents: HashMap::new(),
            aliased_nodes: 0,
            deepest: 0,
            open: Vec::new(),
            bad_key: None,
        }
    }

    fn document(mut self) -> Result<Document<'a>> {
        self.directives()?;
        if self.scanner.peek_kind()?.is_none() {
            self.doc.events.push(Event::Null);
            return Ok(self.doc);
        }
        if self.scanner.peek_kind()? == Some(Kind::DocStart) {
            self.scanner.skip()?;
        }
        self.node(0)?;
        // Looks one token past the document, so rubbish there is still an error.
        while self.scanner.peek_kind()? == Some(Kind::DocEnd) {
            self.scanner.skip()?;
        }
        match self.bad_key {
            Some(pos) => error(pos, "bad conversion"),
            None => Ok(self.doc),
        }
    }

    fn directives(&mut self) -> Result<()> {
        let mut has_version = false;
        while self.scanner.peek_kind()? == Some(Kind::Directive) {
            let Some(token) = self.scanner.next()? else { break };
            let Cow::Borrowed(line) = token.value else { break };
            let mut words = line.split([' ', '\t']);
            let name = words.next().unwrap_or_default();
            let params: Vec<&str> = words.filter(|w| !w.is_empty()).collect();
            match (name, params.as_slice()) {
                ("YAML", &[version]) => {
                    if has_version {
                        return error(token.pos, "repeated YAML directive");
                    }
                    has_version = true;
                    match major_version(version) {
                        None => return error(token.pos, format!("bad YAML version: {version}")),
                        Some(2..) => return error(token.pos, "YAML major version too large"),
                        Some(_) => {}
                    }
                }
                ("YAML", _) => return error(token.pos, "YAML directives must have exactly one argument"),
                ("TAG", &[handle, prefix]) => {
                    if self.tag_handles.insert(handle, prefix).is_some() {
                        return error(token.pos, "repeated TAG directive");
                    }
                }
                ("TAG", _) => return error(token.pos, "TAG directives must have exactly two arguments"),
                _ => {}
            }
        }
        Ok(())
    }

    /// Adds a node and names it if it has an anchor.
    fn push(&mut self, event: Event<'a>, anchor: Option<Cow<'a, str>>) -> usize {
        let index = self.doc.events.len();
        if let Some(name) = anchor {
            self.anchors.insert(name, index);
        }
        self.doc.events.push(event);
        index
    }

    fn null(&mut self) {
        self.doc.events.push(Event::Null);
    }

    fn node(&mut self, depth: usize) -> Result<()> {
        let depth = depth + 1;
        if depth >= MAX_DEPTH {
            return error(self.scanner.pos(), "bad file");
        }
        // Counts the children of a collection as well, because not all of them come through here.
        self.deepest = self.deepest.max(depth + 1);
        let Some(token) = self.scanner.peek()? else {
            self.null();
            return Ok(());
        };
        let pos = token.pos;
        match token.kind {
            // ": value" without a key
            Kind::Value => {
                let index = self.push(Event::Map(1), None);
                self.open.push((index, false));
                self.null();
                self.scanner.skip()?;
                self.node(depth)?;
                self.open.pop();
                return Ok(());
            }
            Kind::Alias => {
                let Some(&target) = self.anchors.get(&token.value) else {
                    let message = format!("the referenced anchor is not defined: {}", token.value);
                    return error(pos, message);
                };
                // librime would follow such a loop until its stack is exhausted.
                if self.open.iter().any(|&(index, _)| index == target) {
                    return error(pos, "alias inside the node it refers to");
                }
                let extent = self.extents.get(&target).copied().unwrap_or(Extent { nodes: 1, levels: 1 });
                self.aliased_nodes += extent.nodes;
                if self.aliased_nodes > MAX_ALIASED_NODES {
                    return error(pos, "aliases stand for too many nodes");
                }
                // The tree can get deeper than the text.
                self.deepest = self.deepest.max(depth + extent.levels);
                if self.deepest > MAX_DEPTH {
                    return error(pos, "aliases are nested too deeply");
                }
                self.scanner.skip()?;
                self.push(Event::Alias(target), None);
                self.doc.alias_targets.push(target);
                return Ok(());
            }
            _ => {}
        }

        let mut tag = String::new();
        let mut anchor = None;
        let kind = loop {
            match self.scanner.peek_kind()? {
                Some(Kind::Tag) => {
                    let Some(token) = self.scanner.next()? else { break None };
                    if !tag.is_empty() {
                        return error(token.pos, "cannot assign multiple tags to the same node");
                    }
                    tag = self.translate_tag(&token);
                }
                Some(Kind::Anchor) => {
                    let Some(token) = self.scanner.next()? else { break None };
                    if anchor.is_some() {
                        return error(token.pos, "cannot assign multiple anchors to the same node");
                    }
                    anchor = Some(token.value);
                }
                other => break other,
            }
        };
        let untagged = tag.is_empty() || tag == "?";
        let index = self.doc.events.len();
        let before = anchor
            .is_some()
            .then(|| (index + self.aliased_nodes, std::mem::replace(&mut self.deepest, depth + 1)));
        match kind {
            Some(Kind::PlainScalar | Kind::NonPlainScalar) => {
                let Some(token) = self.scanner.next()? else { return Ok(()) };
                let is_null = token.kind == Kind::PlainScalar && untagged && is_null_string(&token.value);
                self.push(if is_null { Event::Null } else { Event::Scalar(token.value) }, anchor);
            }
            Some(kind @ (Kind::BlockSeqStart | Kind::FlowSeqStart)) => {
                let index = self.push(Event::Seq(0), anchor);
                self.open.push((index, kind == Kind::FlowSeqStart));
                self.scanner.skip()?;
                let n = if kind == Kind::FlowSeqStart { self.flow_seq(depth)? } else { self.block_seq(depth)? };
                self.doc.events[index] = Event::Seq(n);
                self.open.pop();
            }
            Some(kind @ (Kind::BlockMapStart | Kind::FlowMapStart)) => {
                let index = self.push(Event::Map(0), anchor);
                self.open.push((index, false));
                self.scanner.skip()?;
                let n = if kind == Kind::FlowMapStart { self.flow_map(depth)? } else { self.block_map(depth)? };
                self.doc.events[index] = Event::Map(n);
                self.open.pop();
            }
            // "[key: value]" is a list with a map in it.
            Some(Kind::Key) if self.open.last().is_some_and(|&(_, flow_seq)| flow_seq) => {
                let index = self.push(Event::Map(1), anchor);
                self.open.push((index, false));
                self.scanner.skip()?;
                self.key(depth)?;
                self.optional_value(depth)?;
                self.open.pop();
            }
            _ => {
                self.push(if kind.is_none() || untagged { Event::Null } else { Event::Scalar("".into()) }, anchor);
            }
        }
        if let Some((nodes, deepest)) = before {
            let nodes = self.doc.events.len() + self.aliased_nodes - nodes;
            self.extents.insert(index, Extent { nodes, levels: self.deepest - depth });
            self.deepest = self.deepest.max(deepest);
        }
        Ok(())
    }

    fn translate_tag(&self, token: &scan::Token<'a>) -> String {
        let prefix = |handle: &str| match self.tag_handles.get(handle) {
            Some(prefix) => (*prefix).to_string(),
            None if handle == "!!" => "tag:yaml.org,2002:".to_string(),
            None => handle.to_string(),
        };
        match token.tag {
            TagKind::Verbatim => token.value.to_string(),
            TagKind::PrimaryHandle => prefix("!") + &token.value,
            TagKind::SecondaryHandle => prefix("!!") + &token.value,
            TagKind::NamedHandle => {
                let (handle, suffix) = token.value.split_once('!').unwrap_or_default();
                prefix(&format!("!{handle}!")) + suffix
            }
            TagKind::NonSpecific => "!".to_string(),
        }
    }

    fn block_seq(&mut self, depth: usize) -> Result<usize> {
        let mut n = 0;
        loop {
            let pos = self.scanner.pos();
            match self.scanner.next()? {
                Some(token) if token.kind == Kind::BlockSeqEnd => return Ok(n),
                Some(token) if token.kind == Kind::BlockEntry => {}
                other => return error(other.map_or(pos, |t| t.pos), "end of sequence not found"),
            }
            n += 1;
            if matches!(self.scanner.peek_kind()?, Some(Kind::BlockEntry | Kind::BlockSeqEnd)) {
                self.null();
            } else {
                self.node(depth)?;
            }
        }
    }

    /// Adds a scalar that `Scanner::quick_*` found.
    fn quick(&mut self, text: &'a str, plain: bool) {
        let is_null = plain && is_null_string(text);
        self.doc.events.push(if is_null { Event::Null } else { Event::Scalar(Cow::Borrowed(text)) });
    }

    fn flow_seq(&mut self, depth: usize) -> Result<usize> {
        const MESSAGE: &str = "end of sequence flow not found";
        let mut n = 0;
        loop {
            if depth + 1 < MAX_DEPTH
                && let Some((text, plain, comma)) = self.scanner.quick_element()
            {
                n += 1;
                self.quick(text, plain);
                if comma {
                    continue;
                }
            } else {
                match self.scanner.peek_kind()? {
                    None => return error(self.scanner.pos(), MESSAGE),
                    Some(Kind::FlowSeqEnd) => break,
                    Some(_) => {}
                }
                n += 1;
                self.node(depth)?;
            }
            if !self.separator(Kind::FlowSeqEnd, MESSAGE)? {
                break;
            }
        }
        self.scanner.skip()?;
        Ok(n)
    }

    /// Eats a ',' and says whether there was one; otherwise `end` must follow.
    fn separator(&mut self, end: Kind, message: &'static str) -> Result<bool> {
        let pos = self.scanner.pos();
        match self.scanner.peek()? {
            Some(token) if token.kind == Kind::FlowEntry => {}
            Some(token) if token.kind == end => return Ok(false),
            other => return error(other.map_or(pos, |t| t.pos), message),
        }
        self.scanner.skip()?;
        Ok(true)
    }

    fn block_map(&mut self, depth: usize) -> Result<usize> {
        let mut n = 0;
        loop {
            let pos = self.scanner.pos();
            let (kind, pos) = match self.scanner.peek()? {
                Some(token) => (token.kind, token.pos),
                None => return error(pos, "end of map not found"),
            };
            match kind {
                Kind::BlockMapEnd => {
                    self.scanner.skip()?;
                    return Ok(n);
                }
                Kind::Key => {
                    self.scanner.skip()?;
                    self.key(depth)?;
                }
                Kind::Value => self.null(),
                _ => return error(pos, "end of map not found"),
            }
            n += 1;
            self.optional_value(depth)?;
        }
    }

    fn flow_map(&mut self, depth: usize) -> Result<usize> {
        const MESSAGE: &str = "end of map flow not found";
        let mut n = 0;
        loop {
            if depth + 1 < MAX_DEPTH
                && let Some((text, plain)) = self.scanner.quick_key()
            {
                n += 1;
                self.quick(text, plain);
                if let Some((text, plain, comma)) = self.scanner.quick_value() {
                    self.quick(text, plain);
                    if comma {
                        continue;
                    }
                } else {
                    self.node(depth)?;
                }
            } else {
                match self.scanner.peek_kind()? {
                    None => return error(self.scanner.pos(), MESSAGE),
                    Some(Kind::FlowMapEnd) => break,
                    Some(Kind::Key) => {
                        self.scanner.skip()?;
                        self.key(depth)?;
                    }
                    Some(_) => self.null(),
                }
                n += 1;
                self.optional_value(depth)?;
            }
            if !self.separator(Kind::FlowMapEnd, MESSAGE)? {
                break;
            }
        }
        self.scanner.skip()?;
        Ok(n)
    }

    fn key(&mut self, depth: usize) -> Result<()> {
        let (index, pos) = (self.doc.events.len(), self.scanner.pos());
        self.node(depth)?;
        let node = match self.doc.events.get(index) {
            Some(&Event::Alias(target)) => self.doc.events.get(target),
            node => node,
        };
        if matches!(node, Some(Event::Seq(_) | Event::Map(_))) {
            self.bad_key.get_or_insert(pos);
        }
        Ok(())
    }

    fn optional_value(&mut self, depth: usize) -> Result<()> {
        if self.scanner.peek_kind()? == Some(Kind::Value) {
            self.scanner.skip()?;
            self.node(depth)
        } else {
            self.null();
            Ok(())
        }
    }
}

/// What a plain scalar without a tag has to say to mean null.
fn is_null_string(text: &str) -> bool {
    matches!(text, "" | "~" | "null" | "Null" | "NULL")
}

fn error<T>(pos: usize, message: impl Into<Cow<'static, str>>) -> Result<T> {
    Err(Error { pos, message: message.into() })
}

/// "<major>.<minor>" as `istream >> int` reads it, with any single character for the dot.
fn major_version(text: &str) -> Option<i32> {
    fn int(text: &str) -> Option<(i32, &str)> {
        let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
        let rest = digits.trim_start_matches(|c: char| c.is_ascii_digit());
        Some((text[..text.len() - rest.len()].parse().ok()?, rest))
    }
    let (major, rest) = int(text)?;
    let mut rest = rest.chars();
    rest.next();
    let (_, rest) = int(rest.as_str())?;
    rest.is_empty().then_some(major)
}
