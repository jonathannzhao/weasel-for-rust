// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Loading of dictionary files into a plain list of (key, values).

use rsmarisa::grimoire::io::Reader;
use rsmarisa::{Agent, Trie};
use std::path::Path;

const OCD2_HEADER: &[u8] = b"OPENCC_MARISA_0.2.5";

type Span = (u32, u32);

/// One dictionary. All strings live in `arena` so that loading does not allocate per entry.
#[derive(Default)]
pub struct Lex {
    arena: String,
    /// (key, first value, value count)
    entries: Vec<(Span, u32, u32)>,
    values: Vec<Span>,
}

impl Lex {
    fn slice(&self, s: Span) -> &str {
        &self.arena[s.0 as usize..s.1 as usize]
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn entries(&self) -> impl Iterator<Item = (&str, impl ExactSizeIterator<Item = &str>)> {
        self.entries.iter().map(|&(key, first, n)| {
            let values = &self.values[first as usize..(first + n) as usize];
            (self.slice(key), values.iter().map(|&v| self.slice(v)))
        })
    }

    fn push_str(&mut self, s: &str) -> Span {
        let start = self.arena.len() as u32;
        self.arena.push_str(s);
        (start, self.arena.len() as u32)
    }

    pub fn push<'a>(&mut self, key: &str, values: impl Iterator<Item = &'a str>) {
        let key = self.push_str(key);
        let first = self.values.len() as u32;
        for v in values {
            let v = self.push_str(v);
            self.values.push(v);
        }
        self.entries.push((key, first, self.values.len() as u32 - first));
    }

    /// Tab separated key, space separated alternatives; `#` starts a comment line.
    pub fn from_text(data: &str) -> Result<Lex, String> {
        let mut lex = Lex::default();
        let mut seen = std::collections::HashSet::new();
        let data = data.strip_prefix('\u{feff}').unwrap_or(data);
        for (i, line) in data.split('\n').enumerate() {
            let line = line.strip_suffix('\r').unwrap_or(line);
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (key, rest) = line.split_once('\t').ok_or_else(|| format!("no tab at line {}", i + 1))?;
            // OpenCC refuses the whole dictionary on a repeated key.
            if key.is_empty() || !seen.insert(key) {
                return Err(format!("empty or duplicated key at line {}", i + 1));
            }
            lex.push(key, rest.split(' '));
        }
        Ok(lex)
    }

    /// `.ocd2`: header, marisa trie, then the values of each entry in key id order.
    pub fn from_ocd2(data: &[u8]) -> Result<Lex, String> {
        let body = data.strip_prefix(OCD2_HEADER).ok_or("not an OpenCC marisa dictionary")?;
        // rsmarisa may panic on damaged input, and that must not take down the host.
        std::panic::catch_unwind(|| Self::from_ocd2_body(body))
            .unwrap_or_else(|_| Err("damaged OpenCC dictionary".into()))
    }

    fn from_ocd2_body(body: &[u8]) -> Result<Lex, String> {
        const BAD: &str = "truncated or damaged OpenCC dictionary";
        let mut trie = Trie::new();
        trie.read(&mut Reader::from_bytes(body)).map_err(|e| e.to_string())?;
        let mut rest = body.get(trie.io_size()..).ok_or(BAD)?;
        let mut take = |n: usize| -> Result<&[u8], String> {
            let (head, tail) = rest.split_at_checked(n).ok_or(BAD)?;
            rest = tail;
            Ok(head)
        };
        let u32_of = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize;
        let u16_of = |b: &[u8]| usize::from(u16::from_le_bytes([b[0], b[1]]));

        let count = u32_of(take(4)?);
        let total = u32_of(take(4)?);
        let buffer = std::str::from_utf8(take(total)?).map_err(|_| BAD)?;
        if count != trie.num_keys() {
            return Err(BAD.into());
        }
        let mut lex = Lex { arena: buffer.to_owned(), ..Lex::default() };
        lex.arena.reserve(total);
        lex.entries.reserve(count);
        lex.values.reserve(count);
        let mut offset = 0;
        for _ in 0..count {
            let n = u16_of(take(2)?);
            let first = lex.values.len() as u32;
            for _ in 0..n {
                let len = u16_of(take(2)?);
                let end = offset + len;
                if len == 0 || buffer.as_bytes().get(end - 1) != Some(&0) || !buffer.is_char_boundary(offset) {
                    return Err(BAD.into());
                }
                lex.values.push((offset as u32, end as u32 - 1));
                offset = end;
            }
            lex.entries.push(((0, 0), first, n as u32));
        }

        let mut agent = Agent::new();
        agent.set_query_str("");
        while trie.predictive_search(&mut agent) {
            let id = agent.key().id();
            let key = std::str::from_utf8(agent.key().as_bytes()).map_err(|_| BAD)?;
            let span = lex.push_str(key);
            lex.entries.get_mut(id).ok_or(BAD)?.0 = span;
        }
        Ok(lex)
    }

    pub fn load(kind: &str, path: &Path) -> Result<Lex, String> {
        let at = |e: String| format!("{}: {e}", path.display());
        let data = std::fs::read(path).map_err(|e| at(e.to_string()))?;
        match kind {
            "ocd2" => Lex::from_ocd2(&data).map_err(at),
            "text" => Lex::from_text(std::str::from_utf8(&data).map_err(|e| at(e.to_string()))?).map_err(at),
            _ => Err(at(format!("unsupported dictionary type {kind}"))),
        }
    }
}
