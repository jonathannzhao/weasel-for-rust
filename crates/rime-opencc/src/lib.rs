// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What librime uses OpenCC for, with every dictionary unpacked into tries at load time.
//!
//! Behaviour follows OpenCC at the revision librime 1.19.0 pins (025f371) and
//! `rime/gear/opencc.cc`.

mod bytes;
mod cache;
mod flat;
mod json;
mod lex;
mod matcher;

use bytes::{Reader, Writer};
use flat::{Flat, Scan, Stage};
use json::Value;
use lex::Lex;
use matcher::{MAX_NODES, Matcher, Trie};
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

/// A loaded conversion config. Immutable, so it can be shared between threads.
pub struct Opencc {
    /// Distinguishes loaded configs in the per-thread cache; even, the low bit is the operation.
    id: u64,
    /// Answers, without the dictionaries, whatever no phrase can touch.
    flat: Flat,
    /// Applied to the whole text before segmentation, by `convert_text` only.
    normalization: Vec<Matcher>,
    segmentation: Option<Segmentation>,
    chain: Vec<Matcher>,
}

enum Segmentation {
    Own(Matcher),
    /// The segmentation dictionaries are exactly the top tier of the first conversion, so its
    /// trie serves both; this halves load time and memory of the phrase configs.
    ChainTopTier,
}

enum Spec {
    Dict(Rc<Lex>),
    Group { union: bool, items: Vec<Spec> },
}

impl Spec {
    /// All dictionaries under a tree made of union groups only.
    fn union_leaves<'a>(&'a self, out: &mut Vec<&'a Lex>) -> bool {
        match self {
            Spec::Dict(l) => {
                out.push(l);
                true
            }
            Spec::Group { union, items } => (*union || items.len() == 1) && items.iter().all(|i| i.union_leaves(out)),
        }
    }

    /// The tree as a short-circuit list of unions, when it has that shape.
    fn tiers<'a>(&'a self, out: &mut Vec<Vec<&'a Lex>>) -> bool {
        let mut leaves = Vec::new();
        if self.union_leaves(&mut leaves) {
            out.push(leaves);
            return true;
        }
        match self {
            Spec::Group { union: false, items } => items.iter().all(|i| i.tiers(out)),
            _ => false,
        }
    }

    /// Whether `self` as a segmentation dictionary equals the top tier of `first`.
    fn is_top_tier_of(&self, first: &Spec) -> bool {
        let (mut own, mut other) = (Vec::new(), Vec::new());
        self.union_leaves(&mut own)
            && first.tiers(&mut other)
            && other.first().is_some_and(|top| top.len() == own.len() && top.iter().zip(&own).all(|(a, b)| std::ptr::eq(*a, *b)))
    }

    fn leaves<'a>(&'a self, out: &mut Vec<&'a Lex>) {
        match self {
            Spec::Dict(l) => out.push(l),
            Spec::Group { items, .. } => items.iter().for_each(|i| i.leaves(out)),
        }
    }

    fn stage<'a>(&'a self, matcher: &'a Matcher) -> Stage<'a> {
        let mut dicts = Vec::new();
        self.leaves(&mut dicts);
        Stage { matcher, dicts }
    }

    fn matcher(&self) -> Matcher {
        let mut tiers = Vec::new();
        if self.tiers(&mut tiers) && tiers.len() < usize::from(u8::MAX) {
            return Matcher::Trie(Trie::build(&tiers));
        }
        match self {
            Spec::Dict(l) => Matcher::Trie(Trie::build(&[vec![l]])),
            Spec::Group { union, items } => {
                let items = items.iter().map(Spec::matcher).collect();
                if *union { Matcher::Longest(items) } else { Matcher::First(items) }
            }
        }
    }
}

struct Loader {
    dir: PathBuf,
    cache: HashMap<String, Rc<Lex>>,
    /// Characters of all keys loaded so far.
    key_chars: usize,
}

impl Loader {
    /// `None` for a group with nothing in it, which OpenCC drops.
    fn dict(&mut self, doc: &Value, depth: u32) -> Result<Option<Spec>, String> {
        let kind = doc.get("type").and_then(Value::str).ok_or("dict without a type")?;
        match kind {
            "group" => {
                let union = match doc.get("match_policy") {
                    None => false,
                    Some(v) => match v.str() {
                        Some("short_circuit") => false,
                        Some("union") => true,
                        _ => return Err("unknown match_policy".into()),
                    },
                };
                let Some(Value::Array(docs)) = doc.get("dicts") else { return Err("group without dicts".into()) };
                if depth > 16 {
                    return Err("dictionary groups nested too deeply".into());
                }
                let mut items = Vec::new();
                for d in docs {
                    items.extend(self.dict(d, depth + 1)?);
                }
                Ok((!items.is_empty()).then_some(Spec::Group { union, items }))
            }
            "inline" => {
                let Some(Value::Object(entries)) = doc.get("entries") else { return Err("inline dict without entries".into()) };
                if entries.iter().map(|(k, _)| k.len()).sum::<usize>() >= MAX_NODES / 2 {
                    return Err("inline dictionary too large".into());
                }
                let mut lex = Lex::default();
                let mut seen = std::collections::HashSet::new();
                for (k, v) in entries {
                    let v = v.str().filter(|v| !v.is_empty()).ok_or("inline values must be non-empty strings")?;
                    if k.is_empty() || !seen.insert(k) {
                        return Err("empty or duplicated inline key".into());
                    }
                    lex.push(k, std::iter::once(v));
                }
                Ok(Some(Spec::Dict(Rc::new(lex))))
            }
            _ => {
                let file = doc.get("file").and_then(Value::str).ok_or("dict without a file")?;
                let id = format!("{kind}\n{file}");
                if let Some(l) = self.cache.get(&id) {
                    return Ok(Some(Spec::Dict(l.clone())));
                }
                let lex = Rc::new(Lex::load(kind, &self.dir.join(file))?);
                self.key_chars += lex.entries().map(|(k, _)| k.chars().count()).sum::<usize>();
                if self.key_chars >= MAX_NODES / 2 {
                    return Err("dictionaries too large".into());
                }
                self.cache.insert(id, lex.clone());
                Ok(Some(Spec::Dict(lex)))
            }
        }
    }

    fn chain(&mut self, doc: &Value) -> Result<Vec<Spec>, String> {
        let Value::Array(items) = doc else { return Err("conversion chain is not an array".into()) };
        let mut out = Vec::new();
        for c in items {
            let dict = c.get("dict").ok_or("conversion without a dict")?;
            out.extend(self.dict(dict, 0)?);
        }
        Ok(out)
    }
}

fn stages<'a>(specs: &'a [Spec], matchers: &'a [Matcher]) -> Vec<Stage<'a>> {
    specs.iter().zip(matchers).map(|(s, m)| s.stage(m)).collect()
}

const FLAT_HEADER: &[u8] = b"rime-opencc flat 2\n";

fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(2);
    NEXT.fetch_add(2, Ordering::Relaxed)
}

/// Byte length of an ideographic description sequence at the start of `s`, if it is complete.
fn ids_length(s: &str) -> Option<usize> {
    fn walk(s: &str, depth: u32, count: &mut u32) -> Option<usize> {
        if depth == 0 || *count >= 64 {
            return None;
        }
        let c = s.chars().next()?;
        *count += 1;
        let arity = match c {
            '\u{2FF2}' | '\u{2FF3}' => 3,
            '\u{2FFE}' | '\u{2FFF}' => 1,
            '\u{2FF0}'..='\u{2FFD}' => 2,
            _ => 0,
        };
        let mut used = c.len_utf8();
        for _ in 0..arity {
            used += walk(&s[used..], depth - 1, count)?;
        }
        Some(used)
    }
    walk(s, 16, &mut 0)
}

/// How far to step where no entry matches: an IDS stays together so its parts are not converted.
#[inline]
fn unmatched_length(s: &str) -> usize {
    let Some(c) = s.chars().next() else { return 0 };
    if ('\u{2FF0}'..='\u{2FFF}').contains(&c)
        && let Some(n) = ids_length(s)
    {
        return n;
    }
    c.len_utf8()
}

/// Output that stays borrowed until something really differs from the input.
struct Lazy<'a> {
    src: &'a str,
    out: Option<String>,
}

impl<'a> Lazy<'a> {
    fn new(src: &'a str) -> Self {
        Lazy { src, out: None }
    }

    /// Records that the source range `at..at + len` became `to`. Ranges arrive in order.
    #[inline]
    fn put(&mut self, at: usize, len: usize, to: &str) {
        if let Some(out) = &mut self.out {
            out.push_str(to);
        } else if to != &self.src[at..at + len] {
            let mut out = String::with_capacity(self.src.len() + self.src.len() / 5 + 8);
            out.push_str(&self.src[..at]);
            out.push_str(to);
            self.out = Some(out);
        }
    }

    /// The source range stays as it is.
    #[inline]
    fn keep(&mut self, at: usize, len: usize) {
        if let Some(out) = &mut self.out {
            out.push_str(&self.src[at..at + len]);
        }
    }

    fn finish(self) -> Cow<'a, str> {
        self.out.map_or(Cow::Borrowed(self.src), Cow::Owned)
    }
}

/// Maximum forward matching replacement with one dictionary. `ids` keeps description sequences
/// together as OpenCC does; the partial conversion inside `ConvertWord` does not.
fn convert<'a>(dict: &Matcher, s: &'a str, ids: bool) -> Cow<'a, str> {
    let mut out = Lazy::new(s);
    let mut pos = 0;
    while pos < s.len() {
        let rest = &s[pos..];
        match dict.longest(rest) {
            Some(m) => {
                out.put(pos, m.len, m.default(&rest[..m.len]));
                pos += m.len;
            }
            None => {
                let n = if ids { unmatched_length(rest) } else { rest.chars().next().map_or(1, char::len_utf8) };
                out.keep(pos, n);
                pos += n;
            }
        }
    }
    out.finish()
}

fn convert_chain<'a>(chain: &[Matcher], s: &'a str) -> Cow<'a, str> {
    let mut cur = Cow::Borrowed(s);
    for dict in chain {
        if let Cow::Owned(next) = convert(dict, &cur, true) {
            cur = Cow::Owned(next);
        }
    }
    cur
}

impl Opencc {
    /// Loads a config such as `s2t.json`; dictionary files are relative to its directory.
    pub fn load(config: &Path) -> Result<Opencc, String> {
        let text = std::fs::read_to_string(config).map_err(|e| format!("{}: {e}", config.display()))?;
        let doc = json::parse(&text).ok_or_else(|| format!("{}: invalid JSON", config.display()))?;
        let mut loader = Loader { dir: config.parent().unwrap_or(Path::new("")).to_owned(), cache: HashMap::new(), key_chars: 0 };
        let segmentation = match doc.get("segmentation") {
            None => None,
            Some(s) => {
                if s.get("type").and_then(Value::str) != Some("mmseg") {
                    return Err("unsupported segmentation type".into());
                }
                let dict = s.get("dict").ok_or("segmentation without a dict")?;
                loader.dict(dict, 0)?
            }
        };
        let chain = loader.chain(doc.get("conversion_chain").ok_or("no conversion_chain")?)?;
        let normalization = match doc.get("normalization") {
            None => Vec::new(),
            Some(n) => loader.chain(n)?,
        };
        let normalization_matchers: Vec<Matcher> = normalization.iter().map(Spec::matcher).collect();
        let chain_matchers: Vec<Matcher> = chain.iter().map(Spec::matcher).collect();
        let segmentation_matcher = segmentation.as_ref().map(|s| match chain.first() {
            Some(first) if s.is_top_tier_of(first) => Segmentation::ChainTopTier,
            _ => Segmentation::Own(s.matcher()),
        });
        let chain_stages = stages(&chain, &chain_matchers);
        // Only the keys of the segmentation matter to the table, never its matcher.
        let segmentation_stage = segmentation.as_ref().zip(chain_matchers.first()).map(|(s, m)| s.stage(m));
        let flat = Flat::build(&stages(&normalization, &normalization_matchers), segmentation_stage.as_ref(), &chain_stages);
        drop((chain_stages, segmentation_stage));
        Ok(Opencc {
            id: next_id(),
            flat,
            normalization: normalization_matchers,
            segmentation: segmentation_matcher,
            chain: chain_matchers,
        })
    }

    /// Writes the loaded form, which `load_flat` reads back several times faster than `load`
    /// builds it. It does not notice later changes to the source dictionaries.
    pub fn save_flat(&self, path: &Path) -> Result<(), String> {
        let mut w = Writer::default();
        w.0.extend_from_slice(FLAT_HEADER);
        self.flat.write(&mut w);
        for list in [&self.normalization, &self.chain] {
            w.u32(list.len() as u32);
            list.iter().for_each(|m| m.write(&mut w));
        }
        match &self.segmentation {
            None => w.u8(0),
            Some(Segmentation::ChainTopTier) => w.u8(1),
            Some(Segmentation::Own(m)) => {
                w.u8(2);
                m.write(&mut w);
            }
        }
        // Never rewritten in place: a concurrent `load_flat` may have the old file mapped.
        let temporary = path.with_extension(format!("tmp{}", std::process::id()));
        std::fs::write(&temporary, w.0)
            .and_then(|()| std::fs::rename(&temporary, path))
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn load_flat(path: &Path) -> Result<Opencc, String> {
        let at = |e: std::io::Error| format!("{}: {e}", path.display());
        let data = std::fs::read(path).map_err(at)?;
        data.strip_prefix(FLAT_HEADER)
            .and_then(|body| Opencc::read_flat(&mut Reader(body)))
            .ok_or_else(|| format!("{}: not a usable flattened config", path.display()))
    }

    fn read_flat(r: &mut Reader) -> Option<Opencc> {
        let flat = Flat::read(r)?;
        let mut lists = [Vec::new(), Vec::new()];
        for list in &mut lists {
            for _ in 0..r.u32()? {
                list.push(Matcher::read(r, 0)?);
            }
        }
        let [normalization, chain] = lists;
        let segmentation = match r.u8()? {
            0 => None,
            1 if !chain.is_empty() => Some(Segmentation::ChainTopTier),
            2 => Some(Segmentation::Own(Matcher::read(r, 0)?)),
            _ => return None,
        };
        r.0.is_empty().then_some(Opencc { id: next_id(), flat, normalization, segmentation, chain })
    }

    fn segment_and_convert<'a>(&self, seg: &Segmentation, s: &'a str) -> Cow<'a, str> {
        let mut out = Lazy::new(s);
        let flush = |out: &mut Lazy<'a>, from: usize, to: usize| {
            if from < to {
                out.put(from, to - from, &convert_chain(&self.chain, &s[from..to]));
            }
        };
        let (mut pos, mut pending) = (0, 0);
        while pos < s.len() {
            let rest = &s[pos..];
            let found = match seg {
                Segmentation::Own(dict) => dict.longest(rest),
                Segmentation::ChainTopTier => self.chain[0].longest_top(rest),
            };
            match found {
                Some(m) => {
                    flush(&mut out, pending, pos);
                    flush(&mut out, pos, pos + m.len);
                    pos += m.len;
                    pending = pos;
                }
                None => pos += unmatched_length(rest),
            }
        }
        flush(&mut out, pending, pos);
        out.finish()
    }

    /// Same as `rime::Opencc::ConvertText`: whole-sentence conversion.
    /// `None` when nothing changed.
    #[inline]
    pub fn convert_text(&self, text: &str) -> Option<String> {
        match self.flat.scan(text) {
            Scan::Inert | Scan::Simple { changed: false } => None,
            Scan::Simple { changed: true } => Some(self.flat.map(text)),
            Scan::Fallback => cache::get(self.id, text, || self.text_uncached(text)),
        }
    }

    /// The dictionary path alone, as the reference for tests of the table.
    #[doc(hidden)]
    pub fn text_uncached(&self, text: &str) -> Option<String> {
        let normalized = convert_chain(&self.normalization, text);
        let converted = match &self.segmentation {
            Some(seg) => self.segment_and_convert(seg, &normalized),
            None => convert_chain(&self.chain, &normalized),
        };
        match converted {
            Cow::Owned(s) => (s != text).then_some(s),
            Cow::Borrowed(_) => match normalized {
                Cow::Owned(s) => (s != text).then_some(s),
                Cow::Borrowed(_) => None,
            },
        }
    }

    /// Same as `rime::Opencc::ConvertWord`: all alternatives for one word through the whole
    /// chain. `None` when no dictionary has any of the intermediate words as an entry.
    #[inline]
    pub fn convert_word(&self, text: &str) -> Option<Vec<String>> {
        match self.flat.scan(text) {
            Scan::Inert => None,
            // No phrase can apply, so only a single character can be an entry of its own.
            Scan::Simple { .. } if text.chars().nth(1).is_some() => None,
            _ => cache::get(self.id | 1, text, || self.word_uncached(text)),
        }
    }

    /// `convert_word` without making strings: hands the forms to `f` one by one. False if there are none.
    #[inline]
    pub fn each_form(&self, text: &str, f: &mut dyn FnMut(&str)) -> bool {
        match self.flat.scan(text) {
            Scan::Inert => false,
            Scan::Simple { .. } if text.chars().nth(1).is_some() => false,
            _ => cache::each(self.id | 1, text, || self.word_uncached(text), f),
        }
    }

    /// `convert_word` or, if that finds nothing, `convert_text`: hands the results to `f` one by
    /// one. False if there are none.
    #[inline]
    pub fn each_result(&self, text: &str, f: &mut dyn FnMut(&str)) -> bool {
        let scan = self.flat.scan(text);
        let simple = match scan {
            Scan::Inert => return false,
            Scan::Simple { .. } => text.chars().nth(1).is_some(),
            Scan::Fallback => false,
        };
        if !simple && cache::each(self.id | 1, text, || self.word_uncached(text), f) {
            return true;
        }
        match scan {
            Scan::Simple { changed: true } => self.flat.map_with(text, f),
            Scan::Fallback => return self.convert_text(text).is_some_and(|s| {
                f(&s);
                true
            }),
            _ => return false,
        }
        true
    }

    #[doc(hidden)]
    pub fn word_uncached(&self, text: &str) -> Option<Vec<String>> {
        // While there is a single intermediate word nothing but the output is allocated.
        let mut single = Cow::Borrowed(text);
        let mut matched = false;
        let mut i = 0;
        while let Some(dict) = self.chain.get(i) {
            match dict.exact(&single) {
                Some(m) if m.count() == 1 => {
                    matched = true;
                    single = Cow::Borrowed(m.first());
                }
                Some(_) => break,
                // Without a hit so far, only an exact hit in the last dictionary could still count.
                None if !matched && i + 1 == self.chain.len() => return None,
                // Kept even when unchanged: later dictionaries may still convert it.
                None => {
                    if let Cow::Owned(next) = convert(dict, &single, false) {
                        single = Cow::Owned(next);
                    }
                }
            }
            i += 1;
        }
        if i == self.chain.len() {
            return matched.then(|| vec![single.into_owned()]);
        }

        fn add(words: &mut Vec<String>, w: &str) {
            if !words.iter().any(|x| x == w) {
                words.push(w.to_owned());
            }
        }
        let mut words = vec![single.into_owned()];
        for dict in &self.chain[i..] {
            let mut next = Vec::with_capacity(words.len());
            for word in &words {
                match dict.exact(word) {
                    Some(m) => m.values().for_each(|v| add(&mut next, v)),
                    None => add(&mut next, &convert(dict, word, false)),
                }
            }
            words = next;
        }
        (!words.is_empty()).then_some(words)
    }

    /// Same as `rime::Opencc::RandomConvertText`: `rng(n)` picks one of `n` alternatives.
    /// Normalization and segmentation are not involved. `None` when nothing changed.
    pub fn random_convert_text(&self, text: &str, rng: &mut dyn FnMut(usize) -> usize) -> Option<String> {
        let mut cur = Cow::Borrowed(text);
        for dict in &self.chain {
            let mut out = String::with_capacity(cur.len());
            let mut pos = 0;
            while pos < cur.len() {
                let rest = &cur[pos..];
                match dict.longest(rest) {
                    Some(m) => {
                        let n = m.count();
                        // A generator out of range is clamped rather than trusted.
                        let value = if n == 0 { None } else { m.values().nth(rng(n).min(n - 1)) };
                        out.push_str(value.unwrap_or(&rest[..m.len]));
                        pos += m.len;
                    }
                    None => {
                        let n = rest.chars().next().map_or(1, char::len_utf8);
                        out.push_str(&rest[..n]);
                        pos += n;
                    }
                }
            }
            cur = Cow::Owned(out);
        }
        (cur != text).then(|| cur.into_owned())
    }
}

/// Raw entries of one dictionary file, for tools that generate comparison inputs.
#[doc(hidden)]
pub fn dictionary_entries(kind: &str, path: &Path) -> Result<Vec<(String, Vec<String>)>, String> {
    let lex = Lex::load(kind, path)?;
    Ok(lex.entries().map(|(k, v)| (k.to_owned(), v.map(str::to_owned).collect())).collect())
}
