// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of dict/dictionary for lookups by the code of a single syllable, as table-based
//! schemas (Wubi, Cangjie, strokes...) use them.
use crate::algebra::SpellingType;
use crate::entry::DictEntry;
use crate::hash::FxHashSet;
use crate::prism::Prism;
use crate::table::Table;
use compact_str::{CompactString, format_compact};
use std::rc::Rc;

/// log(1e8): weights are shown relative to this.
pub const WEIGHT_BASE: f64 = 18.420680743952367;

pub struct Dictionary {
    pub name: String,
    /// The primary table first, then packs.
    pub tables: Vec<Rc<Table>>,
    pub prism: Rc<Prism>,
    /// The pack whose words can be completed after `EAGER` syllables already. Those of the others need more.
    pub eager: Option<usize>,
}
/// Fewer syllables than that begin too many words.
pub const EAGER: u8 = 2;

#[derive(Clone)]
struct Chunk {
    table: u32,
    syllable: u32,
    cursor: u32,
    end: u32,
    remaining: CompactString,
}

/// DictEntryIterator: merges several lists that are sorted by weight.
#[derive(Clone, Default)]
pub struct WordIter {
    dict: Option<Rc<Dictionary>>,
    /// In the order they were added, which decides ties.
    chunks: Vec<Chunk>,
    /// The chunk with the current entry. A new iterator starts with the first one and compares
    /// the lists only when it moves on, like the C++ iterator before Sort().
    head: usize,
    count: usize,
    exclude: Option<Rc<FxHashSet<String>>>,
    #[allow(clippy::type_complexity)]
    filter: Option<Rc<dyn Fn(&DictEntry) -> bool>>,
}

impl WordIter {
    pub fn exhausted(&self) -> bool {
        self.chunks.is_empty()
    }
    /// Number of entries found, before any filter.
    pub fn entry_count(&self) -> usize {
        self.count
    }
    fn table(&self, c: &Chunk) -> &Table {
        &self.dict.as_ref().expect("an iterator with chunks has a dictionary").tables[c.table as usize]
    }
    fn sort(&mut self) {
        self.head = (0..self.chunks.len()).reduce(|a, b| if self.goes_first(b, a) { b } else { a }).unwrap_or(0);
    }
    /// Does chunk `b`, inserted after `a`, have the better head?
    fn goes_first(&self, b: usize, a: usize) -> bool {
        let (x, y) = (&self.chunks[a], &self.chunks[b]);
        match y.remaining.len().cmp(&x.remaining.len()) {
            std::cmp::Ordering::Less => true,
            std::cmp::Ordering::Greater => false,
            _ => self.table(y).weight(y.cursor) > self.table(x).weight(x.cursor),
        }
    }
    pub fn peek(&self) -> Option<DictEntry> {
        let c = self.chunks.get(self.head)?;
        let t = self.table(c);
        let mut e = DictEntry {
            text: t.text(c.cursor).into(),
            weight: t.weight(c.cursor) as f64 - WEIGHT_BASE,
            ..Default::default()
        };
        e.code.push(c.syllable as i32);
        if !c.remaining.is_empty() {
            e.comment = format_compact!("~{}", c.remaining);
            e.remaining_code_length = c.remaining.len() as u32;
        }
        Some(e)
    }
    pub fn next(&mut self) -> bool {
        loop {
            let Some(c) = self.chunks.get_mut(self.head) else { return false };
            c.cursor += 1;
            if c.cursor >= c.end {
                self.chunks.remove(self.head);
            }
            if self.chunks.is_empty() {
                return false;
            }
            self.sort();
            if self.accepted() {
                return true;
            }
        }
    }
    fn accepted(&self) -> bool {
        if self.exclude.is_none() && self.filter.is_none() {
            return true;
        }
        let Some(e) = self.peek() else { return true };
        !self.exclude.as_ref().is_some_and(|x| x.contains(e.text.as_str())) && self.filter.as_ref().is_none_or(|f| f(&e))
    }
    fn settle(&mut self) {
        if !self.exhausted() && !self.accepted() {
            self.next();
        }
    }
    /// Entries for which `f` is false are left out from now on.
    pub fn add_filter(&mut self, f: impl Fn(&DictEntry) -> bool + 'static) {
        self.filter = Some(match self.filter.take() {
            Some(old) => Rc::new(move |e| old(e) && f(e)),
            None => Rc::new(f),
        });
        self.settle();
    }
    /// Drops the first `n` entries in the order of the lists, not in the order of weights.
    pub fn skip(&mut self, mut n: usize) -> bool {
        self.head = 0;
        while n > 0 {
            let Some(c) = self.chunks.first_mut() else { return false };
            let left = (c.end - c.cursor) as usize;
            if n < left {
                c.cursor += n as u32;
                return true;
            }
            n -= left;
            self.chunks.remove(0);
        }
        true
    }
}

impl Dictionary {
    pub fn primary(&self) -> &Table {
        &self.tables[0]
    }
    /// Dictionary::LookupWords. Returns the entries and the number of matching codes.
    pub fn lookup_words(
        self: &Rc<Self>,
        code: &str,
        predictive: bool,
        limit: usize,
        exclude: Option<&Rc<FxHashSet<String>>>,
    ) -> (WordIter, usize) {
        let mut it = WordIter { dict: Some(self.clone()), ..Default::default() };
        let keys = if predictive {
            self.prism.expand(code, limit)
        } else {
            self.prism.find(code).map(|spelling| crate::prism::Match { spelling, len: 0 }).into_iter().collect()
        };
        for m in &keys {
            for (i, &s) in self.prism.syllables(m.spelling).iter().enumerate() {
                if self.prism.props(m.spelling, i).ty > SpellingType::Normal {
                    continue;
                }
                let remaining = match m.len > code.len() {
                    true => self.primary().syllable(s).get(code.len()..).unwrap_or(""),
                    false => "",
                };
                for (k, t) in self.tables.iter().enumerate() {
                    let node = t.trie.find(0, s);
                    if node == crate::trie::NONE {
                        continue;
                    }
                    let r = t.trie.entries(node);
                    if !r.is_empty() {
                        it.count += r.len();
                        it.chunks.push(Chunk {
                            table: k as u32,
                            syllable: s,
                            cursor: r.start,
                            end: r.end,
                            remaining: remaining.into(),
                        });
                    }
                }
            }
        }
        if !predictive {
            it.sort();
        }
        if let Some(x) = exclude.filter(|x| !x.is_empty()) {
            it.exclude = Some(x.clone());
            it.settle();
        }
        (it, keys.len())
    }
    /// The syllables of a code; `None` when one of them is unknown.
    pub fn decode(&self, code: &[i32]) -> Option<Vec<&str>> {
        code.iter()
            .map(|&c| Some(self.primary().syllable(u32::try_from(c).ok()?)).filter(|s| !s.is_empty()))
            .collect()
    }
}
