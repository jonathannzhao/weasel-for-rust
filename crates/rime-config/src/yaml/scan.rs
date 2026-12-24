// SPDX-FileCopyrightText: 2008-2015 Jesse Beder
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause AND MIT
//! Splits YAML text into tokens. A port of yaml-cpp 0.9 (scanner.cpp, scantoken.cpp, scanscalar.cpp,
//! simplekey.cpp, scantag.cpp, exp.h; MIT, Jesse Beder), because its leniency and its refusals are both visible
//! to users: a config it rejects is not deployed. Scalars are slices of the input unless they need rewriting.

use std::borrow::Cow;

/// What yaml-cpp's stream returns past the end of input; its patterns test for this value.
const EOF: u8 = 4;

#[derive(Debug)]
pub(super) struct Error {
    pub pos: usize,
    pub message: Cow<'static, str>,
}

pub(super) type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Kind {
    Directive,
    DocStart,
    DocEnd,
    BlockSeqStart,
    BlockMapStart,
    BlockSeqEnd,
    BlockMapEnd,
    BlockEntry,
    FlowSeqStart,
    FlowMapStart,
    FlowSeqEnd,
    FlowMapEnd,
    FlowEntry,
    Key,
    Value,
    Anchor,
    Alias,
    Tag,
    PlainScalar,
    NonPlainScalar,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Status {
    Valid,
    Invalid,
    /// A key that is only a key if a ':' follows on the same line.
    Unverified,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum TagKind {
    Verbatim,
    PrimaryHandle,
    SecondaryHandle,
    NamedHandle,
    NonSpecific,
}

#[derive(Debug)]
pub(super) struct Token<'a> {
    pub kind: Kind,
    status: Status,
    pub pos: usize,
    /// Scalar text, anchor name, tag ("handle!suffix" if it is a named one), or a directive with its parameters.
    pub value: Cow<'a, str>,
    pub tag: TagKind,
}

#[derive(Clone, Copy, PartialEq)]
enum Flow {
    Seq,
    Map,
}

#[derive(Clone, Copy, PartialEq)]
enum IndentKind {
    None,
    Seq,
    Map,
}

struct Indent {
    column: i32,
    kind: IndentKind,
    status: Status,
    /// Number of its start token.
    start_token: usize,
}

struct SimpleKey {
    pos: usize,
    line: usize,
    flow_level: usize,
    /// Number of the indent it opened, if any.
    indent: Option<usize>,
    /// Number of its KEY token.
    key_token: usize,
}

fn is_break(c: u8) -> bool {
    matches!(c, b'\n' | b'\r')
}

fn is_blank(c: u8) -> bool {
    matches!(c, b' ' | b'\t')
}

fn is_blank_or_break(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r')
}

/// Blank, break or end of input.
fn ends_word(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r' | EOF)
}

fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'-'
}

/// Ends a run of ordinary characters in a plain scalar.
const ENDS_RUN: u8 = 1;
/// Cannot start a plain scalar, or only on certain conditions.
const SPECIAL_START: u8 = 2;

const CLASS: [u8; 256] = {
    let mut class = [0; 256];
    let mut i = 0;
    while i < 256 {
        class[i] = match i as u8 {
            b' ' | b'\t' | b'\n' | b'\r' | b':' | b',' | b'?' | b'[' | b']' | b'{' | b'}' | 0 | EOF => ENDS_RUN,
            b'#' | b'&' | b'*' | b'!' | b'|' | b'>' | b'\'' | b'"' | b'%' | b'@' | b'`' | b'-' => SPECIAL_START,
            _ => 0,
        };
        i += 1;
    }
    class
};

pub(super) struct Scanner<'a> {
    text: &'a str,
    src: &'a [u8],
    pos: usize,
    /// Columns are bytes since the last line ending of the kind that came first in the file.
    line_start: usize,
    line: usize,
    line_ending: Option<u8>,
    /// A queue; `tokens[head]` comes next.
    tokens: Vec<Token<'a>>,
    head: usize,
    /// Number of tokens already taken out of the queue, and thereby the number of the next one.
    taken: usize,
    started: bool,
    ended: bool,
    simple_key_allowed: bool,
    scalar_value_allowed: bool,
    can_be_json_flow: bool,
    simple_keys: Vec<SimpleKey>,
    /// Every indent ever opened; `indents` is the stack of those still open.
    all_indents: Vec<Indent>,
    indents: Vec<usize>,
    flows: Vec<Flow>,
}

impl<'a> Scanner<'a> {
    pub fn new(text: &'a str) -> Scanner<'a> {
        Scanner {
            text,
            src: text.as_bytes(),
            pos: 0,
            line_start: 0,
            line: 0,
            line_ending: None,
            tokens: Vec::with_capacity(16),
            head: 0,
            taken: 0,
            started: false,
            ended: false,
            simple_key_allowed: false,
            scalar_value_allowed: false,
            can_be_json_flow: false,
            simple_keys: Vec::new(),
            all_indents: Vec::new(),
            indents: Vec::new(),
            flows: Vec::new(),
        }
    }

    /// Position in the input, for error messages.
    pub fn pos(&self) -> usize {
        self.pos
    }

    /// The next token without taking it; `None` at the end of input.
    pub fn peek(&mut self) -> Result<Option<&Token<'a>>> {
        self.fill()?;
        Ok(self.tokens.get(self.head))
    }

    /// Kind of the next token.
    pub fn peek_kind(&mut self) -> Result<Option<Kind>> {
        self.fill()?;
        Ok(self.tokens.get(self.head).map(|t| t.kind))
    }

    pub fn next(&mut self) -> Result<Option<Token<'a>>> {
        self.fill()?;
        let Some(token) = self.tokens.get_mut(self.head) else { return Ok(None) };
        let token = Token { value: std::mem::take(&mut token.value), ..*token };
        self.drop_first();
        Ok(Some(token))
    }

    /// Takes the next token, which is known already.
    pub fn skip(&mut self) -> Result<()> {
        self.fill()?;
        self.drop_first();
        Ok(())
    }

    fn drop_first(&mut self) {
        if self.head < self.tokens.len() {
            self.head += 1;
            self.taken += 1;
        }
        if self.head == self.tokens.len() {
            self.tokens.clear();
            self.head = 0;
        }
    }

    /// Scans until the first token is known to be valid.
    fn fill(&mut self) -> Result<()> {
        loop {
            match self.tokens.get(self.head).map(|t| t.status) {
                Some(Status::Valid) => return Ok(()),
                Some(Status::Invalid) => {
                    self.drop_first();
                    continue;
                }
                Some(Status::Unverified) | None => {}
            }
            if self.ended {
                return Ok(());
            }
            self.scan_next_token()?;
        }
    }

    // ---- input ----

    fn at(&self, offset: usize) -> u8 {
        self.src.get(self.pos + offset).copied().unwrap_or(EOF)
    }

    fn eof(&self) -> bool {
        self.pos >= self.src.len()
    }

    fn column(&self) -> i32 {
        (self.pos - self.line_start) as i32
    }

    /// Length of the line break at the current position, 0 if there is none.
    fn break_len(&self) -> usize {
        match self.at(0) {
            b'\n' => 1,
            b'\r' if self.at(1) == b'\n' => 2,
            b'\r' => 1,
            _ => 0,
        }
    }

    fn eat_break(&mut self) {
        for _ in 0..self.break_len() {
            let c = self.at(0);
            self.pos += 1;
            // A lone '\r' in a file whose lines end in '\n' separates lines without resetting the column.
            let ending = match self.line_ending {
                Some(ending) => ending,
                None => {
                    let ending = if c == b'\r' && self.at(0) != b'\n' { b'\r' } else { b'\n' };
                    self.line_ending = Some(ending);
                    ending
                }
            };
            if c == ending {
                self.line_start = self.pos;
                self.line += 1;
            }
        }
    }

    /// "---" or "..." followed by a blank, a break or the end of input.
    fn at_doc_indicator(&self, indicator: &[u8; 3]) -> bool {
        self.src[self.pos.min(self.src.len())..].starts_with(indicator) && ends_word(self.at(3))
    }

    fn error<T>(&self, message: &'static str) -> Result<T> {
        Err(Error { pos: self.pos, message: Cow::Borrowed(message) })
    }

    // ---- bookkeeping ----

    fn in_flow(&self) -> bool {
        !self.flows.is_empty()
    }

    fn push(&mut self, kind: Kind, pos: usize) -> usize {
        self.push_value(kind, pos, Cow::Borrowed(""))
    }

    /// Returns the number of the new token.
    fn push_value(&mut self, kind: Kind, pos: usize, value: Cow<'a, str>) -> usize {
        self.tokens.push(Token { kind, status: Status::Valid, pos, value, tag: TagKind::NonSpecific });
        self.taken + self.tokens.len() - self.head - 1
    }

    fn set_token_status(&mut self, number: usize, status: Status) {
        if let Some(token) = number.checked_sub(self.taken).and_then(|i| self.tokens.get_mut(self.head + i)) {
            token.status = status;
        }
    }

    fn top_indent(&self) -> Option<&Indent> {
        self.indents.last().and_then(|&i| self.all_indents.get(i))
    }

    fn top_indent_column(&self) -> i32 {
        self.top_indent().map_or(0, |i| i.column)
    }

    /// Opens a block collection at `column` if that is an indentation; returns the number of the indent.
    fn push_indent_to(&mut self, column: i32, kind: IndentKind) -> Option<usize> {
        if self.in_flow() {
            return None;
        }
        if let Some(last) = self.top_indent() {
            if column < last.column {
                return None;
            }
            // A sequence may start at the column of the map that contains it.
            if column == last.column && !(kind == IndentKind::Seq && last.kind == IndentKind::Map) {
                return None;
            }
        }
        let start = if kind == IndentKind::Seq { Kind::BlockSeqStart } else { Kind::BlockMapStart };
        let start_token = self.push(start, self.pos);
        self.all_indents.push(Indent { column, kind, status: Status::Valid, start_token });
        self.indents.push(self.all_indents.len() - 1);
        Some(self.all_indents.len() - 1)
    }

    fn pop_indent_to_here(&mut self) {
        if self.in_flow() {
            return;
        }
        let column = self.column();
        let at_entry = self.at(0) == b'-' && ends_word(self.at(1));
        while let Some(indent) = self.top_indent() {
            if indent.column < column || indent.column == column && !(indent.kind == IndentKind::Seq && !at_entry) {
                break;
            }
            self.pop_indent();
        }
        while self.top_indent().is_some_and(|i| i.status == Status::Invalid) {
            self.pop_indent();
        }
    }

    fn pop_all_indents(&mut self) {
        if self.in_flow() {
            return;
        }
        while self.top_indent().is_some_and(|i| i.kind != IndentKind::None) {
            self.pop_indent();
        }
    }

    fn pop_indent(&mut self) {
        let Some(indent) = self.indents.pop().and_then(|i| self.all_indents.get(i)) else { return };
        if indent.status != Status::Valid {
            self.invalidate_simple_key();
        } else if indent.kind == IndentKind::Seq {
            self.push(Kind::BlockSeqEnd, self.pos);
        } else if indent.kind == IndentKind::Map {
            self.push(Kind::BlockMapEnd, self.pos);
        }
    }

    // ---- keys without '?' ----

    /// Whatever starts here may turn out to be a key; emits unverified tokens for that case.
    fn insert_potential_simple_key(&mut self) {
        let flow_level = self.flows.len();
        if !self.simple_key_allowed || self.simple_keys.last().is_some_and(|k| k.flow_level == flow_level) {
            return;
        }
        let mut indent = None;
        if !self.in_flow() {
            indent = self.push_indent_to(self.column(), IndentKind::Map);
            if let Some(i) = indent {
                self.set_indent_status(i, Status::Unverified);
            }
        }
        let key_token = self.push(Kind::Key, self.pos);
        self.set_token_status(key_token, Status::Unverified);
        self.simple_keys.push(SimpleKey { pos: self.pos, line: self.line, flow_level, indent, key_token });
    }

    /// Marks an indent and its start token.
    fn set_indent_status(&mut self, number: usize, status: Status) {
        if let Some(indent) = self.all_indents.get_mut(number) {
            indent.status = status;
            let start_token = indent.start_token;
            self.set_token_status(start_token, status);
        }
    }

    fn settle(&mut self, key: &SimpleKey, status: Status) {
        if let Some(indent) = key.indent {
            self.set_indent_status(indent, status);
        }
        self.set_token_status(key.key_token, status);
    }

    fn pop_simple_key(&mut self) -> Option<SimpleKey> {
        let flow_level = self.flows.len();
        self.simple_keys.pop_if(|k| k.flow_level == flow_level)
    }

    fn invalidate_simple_key(&mut self) {
        if let Some(key) = self.pop_simple_key() {
            self.settle(&key, Status::Invalid);
        }
    }

    /// The candidate becomes a key if it is on this line and at most 1024 bytes back.
    fn verify_simple_key(&mut self) -> bool {
        let Some(key) = self.pop_simple_key() else { return false };
        let valid = self.line == key.line && self.pos - key.pos <= 1024;
        self.settle(&key, if valid { Status::Valid } else { Status::Invalid });
        valid
    }

    // ---- tokens ----

    fn scan_next_token(&mut self) -> Result<()> {
        if !self.started {
            self.started = true;
            self.simple_key_allowed = true;
            self.scalar_value_allowed = true;
            self.all_indents.push(Indent {
                column: -1,
                kind: IndentKind::None,
                status: Status::Valid,
                start_token: usize::MAX,
            });
            self.indents.push(0);
            return Ok(());
        }
        self.scan_to_next_token();
        self.pop_indent_to_here();
        if self.eof() {
            self.pop_all_indents();
            self.simple_keys.clear();
            self.simple_key_allowed = false;
            self.scalar_value_allowed = false;
            self.ended = true;
            return Ok(());
        }
        let c = self.at(0);
        if self.column() == 0 {
            match c {
                b'%' => return self.scan_directive(),
                b'-' if self.at_doc_indicator(b"---") => return self.scan_doc_indicator(Kind::DocStart),
                b'.' if self.at_doc_indicator(b"...") => return self.scan_doc_indicator(Kind::DocEnd),
                _ => {}
            }
        }
        let next = self.at(1);
        match c {
            b'[' | b'{' => return self.scan_flow_start(c),
            b']' | b'}' => return self.scan_flow_end(c),
            b',' => {
                if self.column() == 0 {
                    return self.error("plain value cannot start with flow indicator character");
                }
                if !self.scalar_value_allowed {
                    return self.error("unexpected scalar");
                }
                return self.scan_flow_entry();
            }
            b'-' if ends_word(next) => return self.scan_block_entry(),
            b'?' if is_blank_or_break(next) => return self.scan_key(),
            b':' if self.is_value_indicator(next) => return self.scan_value(),
            b'*' | b'&' => return self.scan_anchor_or_alias(c),
            b'!' => return self.scan_tag(),
            b'|' | b'>' if !self.in_flow() => return self.scan_block_scalar(c),
            _ => {}
        }
        if !self.scalar_value_allowed {
            return self.error("unexpected scalar");
        }
        match c {
            b'\'' | b'"' => self.scan_quoted_scalar(c),
            b']' | b'}' | b'#' | b'|' | b'>' | b'%' | b'@' | b'`' => self.error("unknown token"),
            b'-' | b':' if ends_word(next) => self.error("unknown token"),
            b'?' if self.in_flow() || ends_word(next) => self.error("unknown token"),
            _ => self.scan_plain_scalar(),
        }
    }

    fn is_value_indicator(&self, next: u8) -> bool {
        if !self.in_flow() {
            ends_word(next)
        } else {
            // {"a":1} is a key and a value, {a:1} is one plain scalar.
            self.can_be_json_flow || is_blank_or_break(next) || matches!(next, b',' | b']' | b'}')
        }
    }

    fn scan_to_next_token(&mut self) {
        loop {
            loop {
                match self.at(0) {
                    b' ' => self.pos += 1,
                    b'\t' => {
                        // Tabs do not indent, so nothing after one can start a block collection.
                        if !self.in_flow() {
                            self.simple_key_allowed = false;
                        }
                        self.pos += 1;
                    }
                    _ => break,
                }
            }
            if self.at(0) == b'#' {
                self.skip_to_break();
            }
            if self.break_len() == 0 {
                return;
            }
            self.eat_break();
            self.invalidate_simple_key();
            self.scalar_value_allowed = true;
            if !self.in_flow() {
                self.simple_key_allowed = true;
            }
        }
    }

    fn skip_to_break(&mut self) {
        let rest = &self.src[self.pos..];
        self.pos += rest.iter().position(|&c| is_break(c)).unwrap_or(rest.len());
    }

    fn scan_directive(&mut self) -> Result<()> {
        self.pop_all_indents();
        self.simple_keys.clear();
        self.simple_key_allowed = false;
        self.can_be_json_flow = false;
        let start = self.pos;
        self.pos += 1;
        // Words, up to the end of the line or a comment.
        loop {
            while !self.eof() && !is_blank_or_break(self.at(0)) {
                self.pos += 1;
            }
            while is_blank(self.at(0)) {
                self.pos += 1;
            }
            if self.eof() || is_break(self.at(0)) || self.at(0) == b'#' {
                break;
            }
        }
        self.push_value(Kind::Directive, start, Cow::Borrowed(self.slice(start + 1, self.pos)));
        Ok(())
    }

    /// Both ends are always next to an ASCII character or an end of the text.
    fn slice(&self, from: usize, to: usize) -> &'a str {
        self.text.get(from..to).unwrap_or_default()
    }

    fn scan_doc_indicator(&mut self, kind: Kind) -> Result<()> {
        self.pop_all_indents();
        self.simple_keys.clear();
        self.simple_key_allowed = false;
        self.can_be_json_flow = false;
        self.push(kind, self.pos);
        self.pos += 3;
        Ok(())
    }

    fn scan_flow_start(&mut self, c: u8) -> Result<()> {
        self.insert_potential_simple_key();
        self.simple_key_allowed = true;
        self.can_be_json_flow = false;
        let (flow, kind) = if c == b'[' { (Flow::Seq, Kind::FlowSeqStart) } else { (Flow::Map, Kind::FlowMapStart) };
        self.flows.push(flow);
        self.push(kind, self.pos);
        self.pos += 1;
        Ok(())
    }

    /// A key without a value ("{a, b}") ends here.
    fn end_solo_entry(&mut self) {
        match self.flows.last() {
            Some(Flow::Map) => {
                if self.verify_simple_key() {
                    self.push(Kind::Value, self.pos);
                }
            }
            Some(Flow::Seq) => self.invalidate_simple_key(),
            None => {}
        }
    }

    fn scan_flow_end(&mut self, c: u8) -> Result<()> {
        if !self.in_flow() {
            return self.error("illegal flow end");
        }
        self.end_solo_entry();
        self.simple_key_allowed = false;
        self.can_be_json_flow = true;
        let (flow, kind) = if c == b']' { (Flow::Seq, Kind::FlowSeqEnd) } else { (Flow::Map, Kind::FlowMapEnd) };
        if self.flows.pop() != Some(flow) {
            return self.error("illegal flow end");
        }
        self.push(kind, self.pos);
        self.pos += 1;
        Ok(())
    }

    fn scan_flow_entry(&mut self) -> Result<()> {
        self.end_solo_entry();
        self.simple_key_allowed = true;
        self.can_be_json_flow = false;
        self.push(Kind::FlowEntry, self.pos);
        self.pos += 1;
        Ok(())
    }

    fn scan_block_entry(&mut self) -> Result<()> {
        if self.in_flow() || !self.simple_key_allowed {
            return self.error("illegal block entry");
        }
        self.push_indent_to(self.column(), IndentKind::Seq);
        self.simple_key_allowed = true;
        self.can_be_json_flow = false;
        self.push(Kind::BlockEntry, self.pos);
        self.pos += 1;
        Ok(())
    }

    fn scan_key(&mut self) -> Result<()> {
        if !self.in_flow() {
            if !self.simple_key_allowed {
                return self.error("illegal map key");
            }
            self.push_indent_to(self.column(), IndentKind::Map);
        }
        self.simple_key_allowed = !self.in_flow();
        self.push(Kind::Key, self.pos);
        self.pos += 1;
        Ok(())
    }

    fn scan_value(&mut self) -> Result<()> {
        let is_simple_key = self.verify_simple_key();
        self.can_be_json_flow = false;
        if is_simple_key {
            self.simple_key_allowed = false;
        } else {
            if !self.in_flow() {
                if !self.simple_key_allowed {
                    return self.error("illegal map value");
                }
                self.push_indent_to(self.column(), IndentKind::Map);
            }
            self.simple_key_allowed = !self.in_flow();
        }
        self.scalar_value_allowed = true;
        self.push(Kind::Value, self.pos);
        self.pos += 1;
        Ok(())
    }

    fn scan_anchor_or_alias(&mut self, c: u8) -> Result<()> {
        self.insert_potential_simple_key();
        self.simple_key_allowed = false;
        self.can_be_json_flow = false;
        let start = self.pos;
        self.pos += 1;
        while !self.eof() && !is_blank_or_break(self.at(0)) && !matches!(self.at(0), b'[' | b']' | b'{' | b'}' | b',')
        {
            self.pos += 1;
        }
        let alias = c == b'*';
        let name = self.slice(start + 1, self.pos);
        if name.is_empty() {
            return self.error(if alias { "alias not found after *" } else { "anchor not found after &" });
        }
        if !self.eof() && matches!(self.at(0), b'[' | b'{') {
            return self.error(if alias {
                "illegal character found while scanning alias"
            } else {
                "illegal character found while scanning anchor"
            });
        }
        self.push_value(if alias { Kind::Alias } else { Kind::Anchor }, start, Cow::Borrowed(name));
        Ok(())
    }

    /// Length of the tag character here, 0 if there is none; URIs allow a few more.
    fn tag_char_len(&self, uri: bool) -> usize {
        match self.at(0) {
            b'%' if self.at(1).is_ascii_hexdigit() && self.at(2).is_ascii_hexdigit() => 3,
            b',' | b'!' | b'[' | b']' if uri => 1,
            b'#' | b';' | b'/' | b'?' | b':' | b'@' | b'&' | b'=' | b'+' | b'$' | b'_' | b'.' | b'~' | b'*'
            | b'\'' | b'(' | b')' => 1,
            c if is_word(c) => 1,
            _ => 0,
        }
    }

    fn scan_tag(&mut self) -> Result<()> {
        self.insert_potential_simple_key();
        self.simple_key_allowed = false;
        self.can_be_json_flow = false;
        let start = self.pos;
        self.pos += 1;
        let from = self.pos;
        let (value, tag);
        if self.at(0) == b'<' {
            self.pos += 1;
            while self.at(0) != b'>' {
                match self.tag_char_len(true) {
                    0 => return self.error("end of verbatim tag not found"),
                    n => self.pos += n,
                }
            }
            value = self.slice(from + 1, self.pos);
            tag = TagKind::Verbatim;
            self.pos += 1;
        } else {
            let mut can_be_handle = true;
            let mut first_non_word = self.pos;
            while !self.eof() {
                if self.at(0) == b'!' {
                    if !can_be_handle {
                        self.pos = first_non_word;
                        return self.error("illegal character found while scanning tag handle");
                    }
                    break;
                }
                if can_be_handle && !is_word(self.at(0)) {
                    can_be_handle = false;
                    first_non_word = self.pos;
                }
                match if can_be_handle { 1 } else { self.tag_char_len(false) } {
                    0 => break,
                    n => self.pos += n,
                }
            }
            if can_be_handle && self.at(0) == b'!' {
                self.pos += 1;
                let suffix = self.pos;
                while let n @ 1.. = self.tag_char_len(false) {
                    self.pos += n;
                }
                if self.pos == suffix {
                    return self.error("tag handle with no suffix");
                }
                tag = TagKind::NamedHandle;
            } else if self.pos > from {
                tag = TagKind::PrimaryHandle;
            } else if can_be_handle {
                tag = TagKind::SecondaryHandle;
            } else {
                tag = TagKind::NonSpecific;
            }
            value = self.slice(from, self.pos);
        }
        self.push_value(Kind::Tag, start, Cow::Borrowed(value));
        if let Some(token) = self.tokens.last_mut() {
            token.tag = tag;
        }
        Ok(())
    }

    // ---- shortcuts ----
    //
    // The bulk of a large config is flow collections of one-line scalars. These take them directly instead of
    // through tokens. They decline, leaving everything as it was, as soon as there is anything unusual.

    fn byte(&self, i: usize) -> u8 {
        self.src.get(i).copied().unwrap_or(EOF)
    }

    /// A scalar on the current line, and whether it is plain. The separator after it is the new position.
    fn quick_scalar(&mut self) -> Option<(&'a str, bool)> {
        let mut i = self.pos;
        while is_blank(self.byte(i)) {
            i += 1;
        }
        let c = self.byte(i);
        if i == self.line_start || !self.tokens.is_empty() || !self.scalar_value_allowed {
            return None;
        }
        if matches!(c, b'"' | b'\'') {
            let from = i + 1;
            let rest = self.src.get(from..)?;
            let n = rest.iter().position(|&x| x == c || is_break(x) || x == b'\\' && c == b'"')?;
            if rest[n] != c || c == b'\'' && rest.get(n + 1) == Some(&c) {
                return None;
            }
            i = from + n + 1;
            while is_blank(self.byte(i)) {
                i += 1;
            }
            self.pos = i;
            return Some((self.slice(from, from + n), false));
        }
        if CLASS[usize::from(c)] != 0 {
            return None;
        }
        let from = i;
        loop {
            while CLASS[usize::from(self.byte(i))] & ENDS_RUN == 0 {
                i += 1;
            }
            let end = i;
            while is_blank(self.byte(i)) {
                i += 1;
            }
            match self.byte(i) {
                b',' | b']' | b'}' => {}
                b':' if i == end && is_blank(self.byte(i + 1)) => {}
                b':' | b'#' | b'?' | b'[' | b'{' | b'\n' | b'\r' | 0 | EOF => return None,
                _ => continue,
            }
            self.pos = i;
            return Some((self.slice(from, end), true));
        }
    }

    /// An element of a flow sequence, whether it is plain, and whether there was a "," after it, which is taken too.
    pub fn quick_element(&mut self) -> Option<(&'a str, bool, bool)> {
        if self.flows.last() != Some(&Flow::Seq) || !self.simple_key_allowed {
            return None;
        }
        self.quick_value()
    }

    /// The same for the value after `quick_key`.
    pub fn quick_value(&mut self) -> Option<(&'a str, bool, bool)> {
        let start = self.pos;
        let (value, plain) = self.quick_scalar()?;
        match self.at(0) {
            b',' => {
                self.pos += 1;
                self.simple_key_allowed = true;
                self.can_be_json_flow = false;
                Some((value, plain, true))
            }
            b']' | b'}' => Some((value, plain, false)),
            _ => {
                self.pos = start;
                None
            }
        }
    }

    /// A key of a flow map including the ": " after it.
    pub fn quick_key(&mut self) -> Option<(&'a str, bool)> {
        if self.flows.last() != Some(&Flow::Map) || !self.simple_key_allowed {
            return None;
        }
        let start = self.pos;
        let key = self.quick_scalar()?;
        if self.at(0) != b':' || !is_blank(self.at(1)) || self.pos - start > 1024 {
            self.pos = start;
            return None;
        }
        self.pos += 1;
        self.simple_key_allowed = false;
        self.can_be_json_flow = false;
        Some(key)
    }

    // ---- scalars ----

    /// Whether a plain scalar ends before the current character for a reason other than a line break.
    fn plain_scalar_ends(&self, in_flow: bool) -> bool {
        match self.at(0) {
            b':' => {
                let next = self.at(1);
                ends_word(next) || in_flow && matches!(next, b',' | b']' | b'}')
            }
            b',' | b'?' | b'[' | b']' | b'{' | b'}' => in_flow,
            b'\r' if self.at(1) == b'\n' => self.at(2) == b'#',
            b' ' | b'\t' | b'\n' | b'\r' => self.at(1) == b'#',
            _ => false,
        }
    }

    fn scan_plain_scalar(&mut self) -> Result<()> {
        let in_flow = self.in_flow();
        let indent = if in_flow { 0 } else { self.top_indent_column() + 1 };
        self.insert_potential_simple_key();
        let start = self.pos;
        // Lines fold into one: a break is a space, further breaks are newlines. `pending` holds that back until
        // more text follows, because it is dropped at the end of the scalar.
        let mut first: &'a str = "";
        let mut folded: Option<String> = None;
        let mut pending_space = false;
        let mut pending_newlines = 0;
        let mut empty_line = false;
        let mut dedented = false;
        while !self.eof() {
            let mut line = self.pos;
            let mut line_end = line;
            let mut ends = false;
            if self.column() != 0 || !(self.at_doc_indicator(b"---") || self.at_doc_indicator(b"...")) {
                loop {
                    let run = self.pos;
                    while CLASS[usize::from(self.at(0))] & ENDS_RUN == 0 {
                        self.pos += 1;
                    }
                    if self.pos > run {
                        line_end = self.pos;
                    }
                    let c = self.at(0);
                    if self.eof() || self.plain_scalar_ends(in_flow) {
                        ends = true;
                        break;
                    }
                    if is_break(c) {
                        break;
                    }
                    self.pos += 1;
                    if c == 0 {
                        // yaml-cpp says "no escape character" with a NUL, which makes the NUL one. This is also
                        // what makes it refuse the files full of zeros that a power failure leaves behind.
                        let folded = folded.get_or_insert_with(|| first.to_string());
                        fold(folded, &mut pending_space, &mut pending_newlines);
                        folded.push_str(self.slice(line, self.pos - 1));
                        self.unescape(folded)?;
                        line = self.pos;
                        line_end = line;
                    } else if !is_blank(c) {
                        line_end = self.pos;
                    }
                }
            } else {
                ends = true;
            }
            if line_end > line {
                let text = self.slice(line, line_end);
                if line == start {
                    first = text;
                } else {
                    let folded = folded.get_or_insert_with(|| first.to_string());
                    fold(folded, &mut pending_space, &mut pending_newlines);
                    folded.push_str(text);
                }
            }
            if ends {
                break;
            }
            self.eat_break();
            while self.at(0) == b' ' && self.column() < indent && !self.plain_scalar_ends(in_flow) {
                self.pos += 1;
            }
            while is_blank(self.at(0)) {
                if self.at(0) == b'\t' && self.column() < indent {
                    return self.error("illegal tab when looking for indentation");
                }
                if self.plain_scalar_ends(in_flow) {
                    break;
                }
                self.pos += 1;
            }
            let next_empty = is_break(self.at(0));
            if next_empty {
                pending_newlines += 1;
            } else if !empty_line {
                pending_space = true;
            }
            empty_line = next_empty;
            if !empty_line && self.column() < indent {
                dedented = true;
                break;
            }
        }
        self.simple_key_allowed = dedented;
        self.can_be_json_flow = false;
        self.push_value(Kind::PlainScalar, start, folded.map_or(Cow::Borrowed(first), Cow::Owned));
        Ok(())
    }

    fn scan_quoted_scalar(&mut self, quote: u8) -> Result<()> {
        self.insert_potential_simple_key();
        let start = self.pos;
        self.pos += 1;
        let single = quote == b'\'';
        let from = self.pos;
        let rest = &self.src[from..];
        let special = rest.iter().position(|&c| c == quote || is_break(c) || c == b'\\' && !single);
        let value = match special {
            // The common case: one line, nothing to unescape.
            Some(n) if rest[n] == quote && !(single && rest.get(n + 1) == Some(&quote)) => {
                self.pos = from + n + 1;
                Cow::Borrowed(self.slice(from, from + n))
            }
            _ => Cow::Owned(self.unquote(quote)?),
        };
        self.simple_key_allowed = false;
        self.scalar_value_allowed = self.in_flow();
        self.can_be_json_flow = true;
        self.push_value(Kind::NonPlainScalar, start, value);
        Ok(())
    }

    fn unquote(&mut self, quote: u8) -> Result<String> {
        let single = quote == b'\'';
        let mut out = String::new();
        let mut last_escaped = None;
        let mut empty_line = false;
        // Running into the end of input is only an error in the middle of a line: yaml-cpp accepts a missing
        // closing quote when the file ends with a line break.
        while !self.eof() {
            let mut last_non_blank = out.len();
            let mut escaped_break = false;
            let mut closed = false;
            if self.column() == 0 && (self.at_doc_indicator(b"---") || self.at_doc_indicator(b"...")) {
                return self.error("illegal document indicator in scalar");
            }
            loop {
                let run = self.pos;
                while !self.eof() && !matches!(self.at(0), b'"' | b'\'' | b'\\' | b'\n' | b'\r') {
                    self.pos += 1;
                }
                let text = self.slice(run, self.pos);
                out.push_str(text);
                let trimmed = text.trim_end_matches([' ', '\t']);
                if !trimmed.is_empty() {
                    last_non_blank = out.len() - (text.len() - trimmed.len());
                }
                if self.eof() {
                    return self.error("illegal EOF in scalar");
                }
                let c = self.at(0);
                if is_break(c) {
                    break;
                }
                if c == quote && !(single && self.at(1) == b'\'') {
                    closed = true;
                    self.pos += 1;
                    break;
                }
                if c == quote {
                    self.pos += 2;
                    out.push('\'');
                } else if c == b'\\' && !single {
                    self.pos += 1;
                    if is_break(self.at(0)) {
                        last_non_blank = out.len();
                        last_escaped = Some(out.len());
                        escaped_break = true;
                        break;
                    }
                    self.unescape(&mut out)?;
                } else {
                    // The other kind of quote, or a backslash in single quotes.
                    self.pos += 1;
                    out.push(c as char);
                    last_non_blank = out.len();
                    continue;
                }
                last_non_blank = out.len();
                last_escaped = Some(out.len());
            }
            if closed {
                break;
            }
            out.truncate(last_non_blank);
            self.eat_break();
            while is_blank(self.at(0)) {
                self.pos += 1;
            }
            let next_empty = is_break(self.at(0));
            if next_empty {
                out.push('\n');
            } else if !empty_line && !escaped_break {
                out.push(' ');
            }
            empty_line = next_empty;
        }
        chomp(&mut out, Chomp::Clip, last_escaped);
        Ok(out)
    }

    /// After the backslash.
    fn unescape(&mut self, out: &mut String) -> Result<()> {
        let c = self.at(0);
        self.pos += 1;
        let digits = match c {
            b'x' => 2,
            b'u' => 4,
            b'U' => 8,
            _ => 0,
        };
        if digits > 0 {
            let mut value = 0u32;
            for _ in 0..digits {
                let Some(digit) = (self.at(0) as char).to_digit(16) else {
                    return self.error("bad character found while scanning hex number");
                };
                value = value << 4 | digit;
                self.pos += 1;
            }
            let Some(c) = char::from_u32(value) else {
                return Err(Error { pos: self.pos, message: format!("invalid unicode: {value}").into() });
            };
            out.push(c);
            return Ok(());
        }
        out.push(match c {
            b'0' => '\0',
            b'a' => '\x07',
            b'b' => '\x08',
            b't' | b'\t' => '\t',
            b'n' => '\n',
            b'v' => '\x0B',
            b'f' => '\x0C',
            b'r' => '\r',
            b'e' => '\x1B',
            b' ' => ' ',
            b'"' => '"',
            b'\'' => '\'',
            b'\\' => '\\',
            b'/' => '/',
            // yaml-cpp means U+0085 and U+00A0 but adds the bare bytes, and writes such bytes like this.
            b'N' | b'_' => '\u{FFFD}',
            b'L' => '\u{2028}',
            b'P' => '\u{2029}',
            _ => {
                self.pos -= 1;
                let c = self.text.get(self.pos..).and_then(|s| s.chars().next()).unwrap_or(' ');
                return Err(Error { pos: self.pos, message: format!("unknown escape character: {c}").into() });
            }
        });
        Ok(())
    }

    fn scan_block_scalar(&mut self, indicator: u8) -> Result<()> {
        let start = self.pos;
        self.pos += 1;
        let mut chomping = Chomp::Clip;
        let mut indent = 1;
        let mut detect_indent = true;
        // One chomping indicator and one digit, in either order.
        let (mut has_chomp, mut has_digit) = (false, false);
        loop {
            match self.at(0) {
                c @ (b'+' | b'-') if !has_chomp => {
                    has_chomp = true;
                    chomping = if c == b'+' { Chomp::Keep } else { Chomp::Strip };
                }
                c @ b'0'..=b'9' if !has_digit => {
                    has_digit = true;
                    if c == b'0' {
                        return self.error("cannot set zero indentation for a block scalar");
                    }
                    indent = i32::from(c - b'0');
                    detect_indent = false;
                }
                _ => break,
            }
            self.pos += 1;
        }
        while is_blank(self.at(0)) {
            self.pos += 1;
        }
        if self.at(0) == b'#' {
            self.skip_to_break();
        }
        if !self.eof() && !is_break(self.at(0)) {
            return self.error("unexpected character in block scalar");
        }
        indent += self.top_indent_column().max(0);

        let fold = indicator == b'>';
        let mut out = String::new();
        let mut found_text = false;
        let mut past_opening_break = false;
        let mut last_escaped = None;
        let (mut empty_line, mut more_indented) = (false, false);
        let mut folded_breaks = 0usize;
        let mut folded_breaks_started_more_indented = false;
        while !self.eof() {
            // yaml-cpp stops at a character 04 as well, taking it for its end-of-input marker.
            loop {
                let run = self.pos;
                while !matches!(self.at(0), b'\n' | b'\r' | 0 | EOF) {
                    self.pos += 1;
                }
                out.push_str(self.slice(run, self.pos));
                if self.at(0) == 0 {
                    // See scan_plain_scalar.
                    self.pos += 1;
                    self.unescape(&mut out)?;
                    last_escaped = Some(out.len());
                }
                if self.pos == run {
                    break;
                }
                found_text = true;
                past_opening_break = true;
            }
            if self.at(0) == EOF {
                break;
            }
            self.eat_break();
            while self.at(0) == b' ' && (self.column() < indent || detect_indent && !found_text) {
                self.pos += 1;
            }
            if detect_indent && !found_text {
                indent = indent.max(self.column());
            }
            if self.at(0) == b'\t' && self.column() < indent {
                return self.error("illegal tab when looking for indentation");
            }
            let next_empty = is_break(self.at(0));
            let next_more_indented = is_blank(self.at(0));
            if fold && folded_breaks == 0 && next_empty {
                folded_breaks_started_more_indented = more_indented;
            }
            if past_opening_break && !fold {
                out.push('\n');
            } else if past_opening_break {
                if !empty_line && !next_empty && !more_indented && !next_more_indented && self.column() >= indent {
                    out.push(' ');
                } else if next_empty {
                    folded_breaks += 1;
                } else {
                    out.push('\n');
                }
                if !next_empty && folded_breaks > 0 {
                    out.extend(std::iter::repeat_n('\n', folded_breaks - 1));
                    if folded_breaks_started_more_indented || next_more_indented || !found_text {
                        out.push('\n');
                    }
                    folded_breaks = 0;
                }
            }
            empty_line = next_empty;
            more_indented = next_more_indented;
            past_opening_break = true;
            if !empty_line && self.column() < indent {
                break;
            }
        }
        chomp(&mut out, chomping, last_escaped);
        self.simple_key_allowed = true;
        self.can_be_json_flow = false;
        self.push_value(Kind::NonPlainScalar, start, Cow::Owned(out));
        Ok(())
    }
}

/// Writes the line breaks between two pieces of a plain scalar.
fn fold(out: &mut String, space: &mut bool, newlines: &mut usize) {
    if std::mem::take(space) {
        out.push(' ');
    }
    out.extend(std::iter::repeat_n('\n', std::mem::take(newlines)));
}

#[derive(Clone, Copy, PartialEq)]
enum Chomp {
    Strip,
    Clip,
    Keep,
}

/// Removes all, or all but one, of the newlines at the end, sparing those that were written as escapes.
fn chomp(out: &mut String, mode: Chomp, last_escaped: Option<usize>) {
    if mode == Chomp::Keep {
        return;
    }
    let last = out.bytes().rposition(|c| c != b'\n');
    let Some(last) = last.max(last_escaped) else {
        out.clear();
        return;
    };
    let keep = last + if mode == Chomp::Clip { 2 } else { 1 };
    if keep < out.len() {
        out.truncate(keep);
    }
}
