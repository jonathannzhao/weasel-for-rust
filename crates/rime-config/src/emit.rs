// SPDX-FileCopyrightText: 2008-2015 Jesse Beder
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause AND MIT
//! Writes YAML with the layout librime gets from `EmitYaml` and yaml-cpp's emitter (emitter.cpp, emitterstate.cpp,
//! emitterutils.cpp; MIT, Jesse Beder), so that generated files are identical to the last byte.

use crate::{Item, Node};

/// Collections this deep or deeper are written in `{flow: style}`.
const FLOW_DEPTH: usize = 3;
const INDENT: usize = 2;

pub(crate) fn to_yaml(root: &Item) -> String {
    let mut emitter = Emitter::default();
    emitter.node(root, 0);
    emitter.out
}

struct Group {
    is_seq: bool,
    flow: bool,
    /// Elements of a sequence, or keys and values of a map, begun so far.
    children: usize,
    /// The current key is written as "? key".
    long_key: bool,
}

/// What is about to be written.
#[derive(Clone, Copy, PartialEq)]
enum Next {
    Inline,
    BlockSeq,
    BlockMap,
}

#[derive(Default)]
struct Emitter {
    out: String,
    line_start: usize,
    groups: Vec<Group>,
    indent: usize,
}

impl Emitter {
    fn node(&mut self, item: &Item, depth: usize) {
        match item.node() {
            // A null list element leaves no trace in the file.
            None => {}
            Some(Node::Value(s)) => self.scalar(s),
            Some(Node::List(list)) => {
                self.begin(true, depth);
                for element in list {
                    self.node(element, depth + 1);
                }
                self.end();
            }
            Some(Node::Map(map)) => {
                self.begin(false, depth);
                for (key, value) in map {
                    if !value.is_null() {
                        self.scalar(key);
                        self.node(value, depth + 1);
                    }
                }
                self.end();
            }
        }
    }

    fn column(&self) -> usize {
        self.out.len() - self.line_start
    }

    fn newline(&mut self) {
        self.out.push('\n');
        self.line_start = self.out.len();
    }

    fn indent_to(&mut self, column: usize) {
        while self.column() < column {
            self.out.push(' ');
        }
    }

    fn space_or_indent_to(&mut self, require_space: bool, column: usize) {
        if require_space && self.column() > 0 {
            self.out.push(' ');
        }
        self.indent_to(column);
    }

    /// Indentation of the group that contains the current one's parent; what flow style aligns to.
    fn last_indent(&self) -> usize {
        if self.groups.len() <= 1 { 0 } else { self.indent - INDENT }
    }

    fn begin(&mut self, is_seq: bool, depth: usize) {
        let flow = depth >= FLOW_DEPTH || self.groups.last().is_some_and(|g| g.flow);
        self.prepare(
            match (flow, is_seq) {
                (true, _) => Next::Inline,
                (false, true) => Next::BlockSeq,
                (false, false) => Next::BlockMap,
            },
            false,
        );
        self.started_node();
        if !self.groups.is_empty() {
            self.indent += INDENT;
        }
        self.groups.push(Group { is_seq, flow, children: 0, long_key: false });
    }

    fn end(&mut self) {
        let Some(group) = self.groups.pop() else { return };
        let empty = group.children == 0;
        if group.flow || empty {
            if !(group.flow && group.is_seq) {
                self.indent_to(self.indent);
            }
            let (open, close) = if group.is_seq { ('[', ']') } else { ('{', '}') };
            // A flow collection writes its opening bracket along with its first element.
            if empty {
                self.out.push(open);
            }
            self.out.push(close);
        }
        if !self.groups.is_empty() {
            self.indent -= INDENT;
        }
    }

    fn started_node(&mut self) {
        if let Some(group) = self.groups.last_mut() {
            group.children += 1;
            if group.children.is_multiple_of(2) {
                group.long_key = false;
            }
        }
    }

    /// Writes the punctuation and white space between the previous node and the next one.
    fn prepare(&mut self, next: Next, long_key: bool) {
        let Some(group) = self.groups.last_mut() else { return };
        let first = group.children == 0;
        let is_key = !group.is_seq && group.children.is_multiple_of(2);
        if is_key && long_key {
            group.long_key = true;
        }
        let long_key = group.long_key;
        match (group.flow, group.is_seq) {
            (true, is_seq) => {
                let indent = self.last_indent();
                self.indent_to(indent);
                self.out.push_str(match (is_seq || is_key, first) {
                    (true, true) if is_seq => "[",
                    (true, true) => "{",
                    (true, false) => ",",
                    (false, _) => ":",
                });
                if is_key && long_key {
                    self.out.push_str(" ?");
                }
                self.space_or_indent_to(!first, indent);
            }
            (false, true) => {
                if !first {
                    self.newline();
                }
                self.indent_to(self.indent);
                self.out.push('-');
                match next {
                    Next::Inline => self.indent_to(self.indent + INDENT),
                    Next::BlockSeq => self.newline(),
                    Next::BlockMap => {}
                }
            }
            (false, false) if is_key => {
                if !first {
                    self.newline();
                }
                self.indent_to(self.indent);
                if long_key {
                    self.out.push('?');
                    self.space_or_indent_to(true, self.indent + 1);
                }
            }
            (false, false) if long_key => {
                self.newline();
                self.indent_to(self.indent);
                self.out.push(':');
                self.space_or_indent_to(true, self.indent + 1);
            }
            (false, false) => {
                self.out.push(':');
                if next == Next::Inline {
                    self.space_or_indent_to(true, self.indent + INDENT);
                } else {
                    self.newline();
                }
            }
        }
    }

    fn scalar(&mut self, s: &str) {
        let multi_line = s.contains(['\r', '\n']);
        let in_flow = self.groups.last().is_some_and(|g| g.flow);
        let literal = multi_line && !in_flow;
        let plain = s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.'))
            && !matches!(s, "" | "null" | "Null" | "NULL");
        self.prepare(Next::Inline, literal || s.len() > 1024);
        if plain {
            self.out.push_str(s);
        } else if literal {
            self.literal(s);
        } else {
            self.double_quoted(s);
        }
        self.started_node();
    }

    /// Always "|": a last line without a newline gains one when the file is read again.
    fn literal(&mut self, s: &str) {
        let indent = self.indent + INDENT;
        self.out.push('|');
        self.newline();
        for (i, line) in s.split('\n').enumerate() {
            if i > 0 {
                self.newline();
            }
            if !line.is_empty() {
                self.indent_to(indent);
                self.out.extend(line.chars().map(printable));
            }
        }
    }

    fn double_quoted(&mut self, s: &str) {
        self.out.push('"');
        // Runs of ordinary ASCII are copied in one piece.
        let mut rest = s;
        loop {
            let run = rest.bytes().take_while(|&c| matches!(c, 0x20..=0x7F) && c != b'"' && c != b'\\').count();
            let (ordinary, tail) = rest.split_at(run);
            self.out.push_str(ordinary);
            let mut chars = tail.chars();
            let Some(c) = chars.next() else { break };
            rest = chars.as_str();
            match c {
                '"' => self.out.push_str("\\\""),
                '\\' => self.out.push_str("\\\\"),
                '\n' => self.out.push_str("\\n"),
                '\t' => self.out.push_str("\\t"),
                '\r' => self.out.push_str("\\r"),
                '\x08' => self.out.push_str("\\b"),
                '\x0C' => self.out.push_str("\\f"),
                '\0'..='\x1F' | '\u{80}'..='\u{A0}' => self.out.push_str(&format!("\\x{:02x}", c as u32)),
                '\u{FEFF}' => self.out.push_str("\\ufeff"),
                c => self.out.push(printable(c)),
            }
        }
        self.out.push('"');
    }
}

/// yaml-cpp replaces the code points that Unicode reserves for internal use.
fn printable(c: char) -> char {
    let n = c as u32;
    if n & 0xFFFE == 0xFFFE || (0xFDD0..=0xFDEF).contains(&n) { char::REPLACEMENT_CHARACTER } else { c }
}

#[cfg(test)]
mod tests {
    use crate::Config;

    fn round(text: &str) -> String {
        Config::from_yaml(text).unwrap().to_yaml()
    }

    #[test]
    fn layout() {
        assert_eq!(
            round("{b: [1, 2], a: {x: {y: {z: [1, {q: w}]}}}}"),
            "a:\n  x:\n    y: {z: [1, {q: w}]}\nb:\n  - 1\n  - 2"
        );
        assert_eq!(
            round("a: []\nb: {}\nc: ''\nd: 'null'\ne: ~\nf: x y"),
            "a:\n  []\nb:\n  {}\nc: \"\"\nd: \"null\"\nf: \"x y\""
        );
        assert_eq!(round("- - 1\n  - 2\n- a: 1\n  b: 2\n- ~"), "-\n  - 1\n  - 2\n- a: 1\n  b: 2");
        assert_eq!(round("[]"), "[]");
        assert_eq!(round(""), "");
        assert_eq!(round("just text"), "\"just text\"");
    }

    #[test]
    fn multi_line_scalars() {
        assert_eq!(round("a: \"x\\ny\"\nb: 1"), "a: |\n  x\n  y\nb: 1");
        assert_eq!(round("\"k\\nl\": 1"), "? |\n  k\n  l\n: 1");
        assert_eq!(round("a: {b: {c: {d: \"x\\ny\"}}}"), "a:\n  b:\n    c: {d: \"x\\ny\"}");
    }

    #[test]
    fn escapes() {
        assert_eq!(
            round(r#""\0\a\b\t\e\x7f\u00a0\ufeff\uffff\"\\""#),
            "\"\\x00\\x07\\b\\t\\x1b\u{7f}\\xa0\\ufeff\u{fffd}\\\"\\\\\""
        );
    }
}
