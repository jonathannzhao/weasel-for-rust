// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of algo/encoder: rules that make the code of a phrase from the codes of its characters.
use crate::regex::Regex;
use smallvec::SmallVec;
use std::cell::Cell;

pub const DFS_LIMIT: i32 = 32;
pub const MAX_PHRASE_LENGTH: usize = 32;

/// `encoder:` in a dictionary header.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EncoderSettings {
    pub rules: Vec<RuleSource>,
    pub exclude_patterns: Vec<String>,
    pub tail_anchor: String,
}
#[derive(Clone, Debug, PartialEq)]
pub struct RuleSource {
    pub formula: String,
    /// `None`: the key is absent, `Some(None)`: present but not a number.
    pub length_equal: Option<Option<i32>>,
    pub length_in_range: Option<Option<(i32, i32)>>,
}

impl EncoderSettings {
    pub fn to_bytes(&self) -> Vec<u8> {
        // one line per item; none of the fields may contain a line break
        let mut s = format!("{}\n", self.tail_anchor);
        for p in &self.exclude_patterns {
            s.push_str(&format!("x{p}\n"));
        }
        for r in &self.rules {
            let (lo, hi) = match (r.length_equal, r.length_in_range) {
                (Some(Some(n)), _) => (n, n),
                (None, Some(Some(r))) => r,
                (None, None) => (0, 0),
                _ => continue,
            };
            s.push_str(&format!("r{} {lo} {hi} {}\n", r.length_equal.is_some() as u8, r.formula));
        }
        s.into_bytes()
    }
    pub fn from_bytes(b: &[u8]) -> Option<EncoderSettings> {
        let s = std::str::from_utf8(b).ok()?;
        let mut lines = s.split('\n');
        let mut out = EncoderSettings { tail_anchor: lines.next()?.to_string(), ..Default::default() };
        for l in lines {
            if let Some(p) = l.strip_prefix('x') {
                out.exclude_patterns.push(p.to_string());
            } else if let Some(r) = l.strip_prefix('r') {
                let mut f = r.splitn(4, ' ');
                let (equal, lo, hi) = (f.next()? == "1", f.next()?.parse().ok()?, f.next()?.parse().ok()?);
                out.rules.push(RuleSource {
                    formula: f.next()?.to_string(),
                    length_equal: equal.then_some(Some(lo)),
                    length_in_range: (!equal && (lo, hi) != (0, 0)).then_some(Some((lo, hi))),
                });
            }
        }
        Some(out)
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Coords {
    char_index: i32,
    code_index: i32,
}
struct Rule {
    min: i32,
    max: i32,
    coords: Vec<Coords>,
}
pub struct TableEncoder {
    rules: Vec<Rule>,
    exclude: Vec<Regex>,
    tail_anchor: Vec<u8>,
    max_phrase_length: usize,
}

fn parse_formula(f: &str) -> Option<Vec<Coords>> {
    if f.len() % 2 != 0 {
        return None;
    }
    f.as_bytes()
        .chunks(2)
        .map(|p| {
            let (a, b) = (p[0], p[1]);
            if !a.is_ascii_uppercase() || !b.is_ascii_lowercase() {
                return None;
            }
            // the last letters of the alphabet count from the end
            Some(Coords {
                char_index: if a >= b'U' { a as i32 - b'Z' as i32 - 1 } else { (a - b'A') as i32 },
                code_index: if b >= b'u' { b as i32 - b'z' as i32 - 1 } else { (b - b'a') as i32 },
            })
        })
        .collect()
}

impl TableEncoder {
    pub fn new(s: &EncoderSettings) -> Option<TableEncoder> {
        let mut rules = Vec::new();
        let mut longest = 0;
        for r in &s.rules {
            let Some(coords) = parse_formula(&r.formula) else { continue };
            let (min, max) = match (r.length_equal, r.length_in_range) {
                (Some(Some(n)), _) => (n, n),
                (Some(None), _) => continue,
                (None, Some(Some((lo, hi)))) if lo <= hi => (lo, hi),
                (None, Some(_)) => continue,
                (None, None) => (0, 0),
            };
            longest = longest.max(max);
            rules.push(Rule { min, max, coords });
        }
        let exclude = s.exclude_patterns.iter().filter_map(|p| Regex::new_full(p).ok()).collect();
        (!rules.is_empty()).then(|| TableEncoder {
            rules,
            exclude,
            tail_anchor: s.tail_anchor.clone().into_bytes(),
            max_phrase_length: (longest.max(0) as usize).min(MAX_PHRASE_LENGTH),
        })
    }
    pub fn is_code_excluded(&self, code: &str) -> bool {
        self.exclude.iter().any(|r| r.is_match(code))
    }
    pub fn encode(&self, code: &[&str]) -> Option<String> {
        let mut out = Vec::new();
        self.encode_into(code, &mut out).map(str::to_string)
    }
    fn encode_into<'o>(&self, code: &[&str], out: &'o mut Vec<u8>) -> Option<&'o str> {
        out.clear();
        let n = code.len() as i32;
        for rule in self.rules.iter().filter(|r| n >= r.min && n <= r.max) {
            out.clear();
            let (mut previous, mut encoded) = (Coords::default(), Coords::default());
            for &current in &rule.coords {
                let mut c = current;
                if c.char_index < 0 {
                    c.char_index += n;
                }
                if c.char_index >= n || c.char_index < 0 || (current.char_index < 0 && c.char_index < encoded.char_index) {
                    continue;
                }
                let start = if c.char_index == encoded.char_index { encoded.code_index + 1 } else { 0 };
                let part = code[c.char_index as usize].as_bytes();
                c.code_index = self.code_index(part, c.code_index, start);
                if c.code_index >= part.len() as i32 || c.code_index < 0 {
                    continue;
                }
                if (current.char_index < 0 || current.code_index < 0)
                    && c.char_index == encoded.char_index
                    && c.code_index <= encoded.code_index
                    && current != previous
                {
                    continue;
                }
                out.push(part[c.code_index as usize]);
                previous = current;
                encoded = c;
            }
            if !out.is_empty() {
                break;
            }
        }
        std::str::from_utf8(out).ok().filter(|s| !s.is_empty())
    }
    /// See the comment on TableEncoder::CalculateCodeIndex; tail anchors do not count.
    fn code_index(&self, code: &[u8], index: i32, start: i32) -> i32 {
        let n = code.len() as i32;
        let is_anchor = |k: i32| self.tail_anchor.contains(&code[k as usize]);
        if index < 0 {
            let tail = (start + 1..n).find(|&k| k >= 0 && is_anchor(k));
            let mut k = tail.unwrap_or(n) - 1;
            for _ in 0..(-1 - index) {
                k -= 1;
                while k >= 0 && is_anchor(k) {
                    k -= 1;
                }
            }
            k
        } else {
            let mut k = 0;
            for _ in 0..index {
                k += 1;
                while k < n && is_anchor(k) {
                    k += 1;
                }
            }
            k
        }
    }
    /// [`Self::encode_phrase`] for many phrases: `codes_of` gives the codes of a character that may be used, that
    /// is, without those for which [`Self::is_code_excluded`] is true.
    pub fn encode_each<'c>(
        &self,
        phrase: &str,
        codes_of: &dyn Fn(char) -> &'c [&'c str],
        emit: &mut dyn FnMut(&str),
    ) {
        if phrase.len() > self.max_phrase_length && phrase.chars().count() > self.max_phrase_length {
            return;
        }
        let mut out = Vec::new();
        let mut code: SmallVec<[&str; MAX_PHRASE_LENGTH]> = SmallVec::new();
        self.each(phrase, codes_of, &mut code, &mut DFS_LIMIT.clone(), &mut |code| {
            if let Some(e) = self.encode_into(code, &mut out) {
                emit(e);
            }
        });
    }
    fn each<'c>(
        &self,
        rest: &str,
        codes_of: &dyn Fn(char) -> &'c [&'c str],
        code: &mut SmallVec<[&'c str; MAX_PHRASE_LENGTH]>,
        limit: &mut i32,
        emit: &mut dyn FnMut(&[&str]),
    ) {
        let mut chars = rest.chars();
        let Some(c) = chars.next() else {
            *limit -= 1;
            emit(code);
            return;
        };
        for x in codes_of(c) {
            code.push(x);
            self.each(chars.as_str(), codes_of, code, limit, emit);
            code.pop();
            if *limit <= 0 {
                return;
            }
        }
    }
    /// Calls `emit` with every code for `phrase`; `translate` gives the codes of one character.
    /// Returns whether there was any.
    pub fn encode_phrase<'c>(
        &self,
        phrase: &str,
        translate: &dyn Fn(&str) -> Vec<&'c str>,
        emit: &mut dyn FnMut(String),
    ) -> bool {
        if phrase.chars().count() > self.max_phrase_length {
            return false;
        }
        let limit = Cell::new(DFS_LIMIT);
        self.dfs(phrase, translate, &mut Vec::new(), &limit, emit)
    }
    fn dfs<'c>(
        &self,
        rest: &str,
        translate: &dyn Fn(&str) -> Vec<&'c str>,
        code: &mut Vec<&'c str>,
        limit: &Cell<i32>,
        emit: &mut dyn FnMut(String),
    ) -> bool {
        let Some(c) = rest.chars().next() else {
            limit.set(limit.get() - 1);
            return match self.encode(code) {
                Some(e) => {
                    emit(e);
                    true
                }
                None => false,
            };
        };
        let (word, tail) = rest.split_at(c.len_utf8());
        let mut any = false;
        for x in translate(word) {
            if self.is_code_excluded(x) {
                continue;
            }
            code.push(x);
            any |= self.dfs(tail, translate, code, limit, emit);
            code.pop();
            if limit.get() <= 0 {
                return any;
            }
        }
        any
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn encoder(rules: &[(&str, Option<i32>, Option<(i32, i32)>)], anchor: &str) -> TableEncoder {
        let rules = rules
            .iter()
            .map(|r| RuleSource { formula: r.0.into(), length_equal: r.1.map(Some), length_in_range: r.2.map(Some) })
            .collect();
        let s = EncoderSettings { rules, exclude_patterns: vec!["^z.*$".into()], tail_anchor: anchor.into() };
        assert_eq!(EncoderSettings::from_bytes(&s.to_bytes()).unwrap(), s);
        TableEncoder::new(&s).unwrap()
    }
    // cases from librime/test/table_encoder_test.cc
    #[test]
    fn wubi_and_cangjie_rules() {
        let w = encoder(&[("AaAbBaBb", Some(2), None), ("AaBaCaCb", Some(3), None), ("AaBaCaZa", None, Some((4, 10)))], "");
        assert_eq!(w.encode(&["abc", "def"]).as_deref(), Some("abde"));
        assert_eq!(w.encode(&["abc", "def", "ghi"]).as_deref(), Some("adgh"));
        assert_eq!(w.encode(&["abc", "def", "ghi", "jkl", "mno"]).as_deref(), Some("adgm"));
        let c = encoder(&[("AaAzBaBbBz", Some(2), None), ("AaAzBaBzCz", Some(3), None), ("AaBzCaYzZz", None, Some((4, 10)))], "'");
        assert_eq!(c.encode(&["a", "d"]).as_deref(), Some("ad"));
        assert_eq!(c.encode(&["ab'c", "de'f"]).as_deref(), Some("abdef"));
        assert!(c.is_code_excluded("zabc"));
    }
}
