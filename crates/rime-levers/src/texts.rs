// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Learns from texts that the user has written, such as the thesis he is working on.
//!
//! A schema names a folder for them in the user's directory, and the pack that their words go to:
//!
//! ```yaml
//! texts:
//!   folder: texts     # plain texts in there
//!   pack: my_texts    # also in translator/packs
//! ```
//!
//! Two kinds of words are worth knowing: those that the dictionary has but takes for rare, and terms that it does not have.
//! A term is a chain of words that comes again and again and does not begin or end with a word like 的. Nothing is written
//! to the user's dictionary: the pack is made anew from the texts whenever they change, and a text that is taken away is
//! forgotten. What usually follows what in the texts is counted by the engine itself, see `word_choice::Lessons`; it gets
//! them as one file beside the compiled dictionaries, `my_texts.txt`.
use crate::Deployer;
use crate::adopt::is_han;
use crate::switcher::selected_schemas;
use rime_config::Config;
use rime_dict::hash::{FxHashMap, FxHashSet, fingerprint};
use rime_dict::table::Table;
use std::fmt::Write;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// A word of the texts.
#[derive(Clone, Debug, PartialEq)]
pub struct Term {
    pub text: String,
    /// Numbers of its syllables.
    pub code: Vec<u32>,
    /// How often it is there.
    pub count: u32,
    /// How often it would be in what the dictionary was made from, if the user had written a part of that.
    pub weight: f64,
    /// The dictionary does not have it.
    pub new: bool,
}

/// That part.
const SHARE: f64 = 0.2;
/// Words of the dictionary are not longer.
const LONGEST: usize = 8;
/// A term has no more words, and no more characters.
const WORDS: usize = 6;
const CHARACTERS: usize = 12;
/// In a text with fewer words than that two times are enough for a term.
const SHORT: usize = 20_000;
/// The most that are kept.
const MOST: usize = 30_000;
/// What is part of something longer nearly every time is not a term itself.
const ALWAYS: f64 = 0.8;
/// Terms do not begin or end with one of these; \u{88ab} is the sign of the passive.
const LITTLE: &str = "的了是在和与及或而但也都就又还要会能可将把对从到向以于之其此该这那哪个们着过吗呢吧啊呀地得所\u{88ab}让给比等很更最不没有我你他她它您咱谁上下中里内外前后时并且若则因为由使令如一二三两几每各某另只才再已正仅便却虽即";
/// A word of the dictionary that is so common there is one of them as well, unless the texts have it much more often.
const COMMON: f64 = 1e-3;
const TYPICAL: f64 = 4.0;
/// Characters that are read at most, the latest texts first. A book has fewer.
const ENOUGH: usize = 1_000_000;
/// What the names of such files end with.
pub const PLAIN_TEXTS: [&str; 3] = ["txt", "md", "tex"];

struct Known {
    /// Logarithm of the weight.
    weight: f32,
    node: u32,
}

/// Finds the words of some texts, the most frequent ones first.
pub fn words_of(table: &Table, texts: &[String]) -> Vec<Term> {
    let runs: Vec<&str> = texts.iter().flat_map(|t| t.split(|c| !is_han(c))).filter(|r| !r.is_empty()).collect();
    // of the dictionary only what can be in the texts
    let mut single: FxHashSet<char> = FxHashSet::default();
    let mut pairs: FxHashSet<u64> = FxHashSet::default();
    let pair = |a: char, b: char| (a as u64) << 32 | b as u64;
    for run in &runs {
        single.extend(run.chars());
        pairs.extend(run.chars().zip(run.chars().skip(1)).map(|(a, b)| pair(a, b)));
    }
    let may_be = |word: &str| {
        let mut chars = word.chars();
        let Some(mut last) = chars.next().filter(|c| single.contains(c)) else { return false };
        chars.all(|c| pairs.contains(&pair(std::mem::replace(&mut last, c), c)))
    };
    let mut known: FxHashMap<&str, Known> = FxHashMap::default();
    let mut total = 0.0f64;
    let mut parents: FxHashMap<u32, u32> = FxHashMap::default();
    let mut stack = vec![0u32];
    while let Some(node) = stack.pop() {
        for e in table.trie.entries(node) {
            let weight = table.weight(e);
            total += (weight as f64).exp();
            let text = table.text(e);
            if may_be(text) {
                let k = known.entry(text).or_insert(Known { weight, node });
                if k.weight < weight {
                    *k = Known { weight, node };
                }
            }
        }
        for child in table.trie.children(node) {
            parents.insert(child, node);
            stack.push(child);
        }
    }
    let all = total.max(1.0).ln() as f32;

    // the words of each run; what the dictionary does not have divides it
    let mut words: Vec<&str> = Vec::new();
    let mut numbers: FxHashMap<&str, u32> = FxHashMap::default();
    let mut chains: Vec<Vec<u32>> = Vec::new();
    for run in &runs {
        let at: Vec<usize> = run.char_indices().map(|c| c.0).chain([run.len()]).collect();
        let n = at.len() - 1;
        let mut best = vec![(0.0f32, 0usize); n + 1];
        for end in 1..=n {
            let cost = |k: usize| {
                let word = known.get(&run[at[end - k]..at[end]]);
                word.map(|w| all - w.weight).or((k == 1).then_some(all + 10.0)).map(|c| (best[end - k].0 + c, k))
            };
            best[end] = (1..=end.min(LONGEST)).filter_map(cost).min_by(|a, b| a.0.total_cmp(&b.0)).unwrap_or((f32::MAX, 1));
        }
        let mut cuts = vec![n];
        while let Some(&end) = cuts.last().filter(|e| **e > 0) {
            cuts.push(end - best[end].1);
        }
        cuts.reverse();
        let mut chain = Vec::new();
        for w in cuts.windows(2).map(|c| &run[at[c[0]]..at[c[1]]]) {
            if known.contains_key(w) {
                chain.push(*numbers.entry(w).or_insert_with(|| {
                    words.push(w);
                    words.len() as u32 - 1
                }));
            } else {
                chains.push(std::mem::take(&mut chain));
            }
        }
        chains.push(chain);
    }
    chains.retain(|c| !c.is_empty());

    let n: usize = chains.iter().map(Vec::len).sum();
    let mut counts = vec![0u32; words.len()];
    chains.iter().flatten().for_each(|&w| counts[w as usize] += 1);
    let part = |count: u32| count as f64 / n.max(1) as f64;
    let weight = |w: u32| known.get(words[w as usize]).map_or(0.0, |k| (k.weight as f64).exp());
    let little: Vec<bool> = (0..words.len() as u32)
        .map(|w| {
            let mut chars = words[w as usize].chars();
            let single = chars.next().filter(|_| chars.next().is_none());
            let usual = weight(w) / total.max(1.0);
            single.is_some_and(|c| LITTLE.contains(c)) || (single.is_none() && usual > COMMON && part(counts[w as usize]) < TYPICAL * usual)
        })
        .collect();
    let code = |w: u32| {
        let mut node = known.get(words[w as usize]).map_or(0, |k| k.node);
        let mut code = Vec::new();
        while node != 0 {
            code.push(table.trie.label(node));
            node = parents.get(&node).copied().unwrap_or(0);
        }
        code.reverse();
        code
    };

    let mut found: Vec<Term> = Vec::new();
    for w in 0..words.len() as u32 {
        let (count, usual) = (counts[w as usize], weight(w));
        let here = SHARE * part(count) * total;
        if words[w as usize].chars().count() > 1 && here > usual && (count > 1 || n < SHORT) {
            found.push(Term { text: words[w as usize].into(), code: code(w), count, weight: here + usual, new: false });
        }
    }

    // Chains of 2, 3 ... words. One can be frequent only if both parts of it are that are shorter by a word.
    let least = if n < SHORT { 2 } else { 3 };
    let mut levels: Vec<FxHashMap<&[u32], u32>> = Vec::new();
    for size in 2..=WORDS + 1 {
        let mut now: FxHashMap<&[u32], u32> = FxHashMap::default();
        for c in chains.iter().flat_map(|c| c.windows(size)) {
            let frequent = |part: &[u32]| match levels.last() {
                Some(shorter) => shorter.contains_key(part),
                None => counts[part[0] as usize] >= least,
            };
            if frequent(&c[1..]) && frequent(&c[..size - 1]) {
                *now.entry(c).or_default() += 1;
            }
        }
        now.retain(|_, count| *count >= least);
        let last = now.is_empty();
        levels.push(now);
        if last {
            break;
        }
    }
    let good = |c: &[u32]| !little[c[0] as usize] && !little[c[c.len() - 1] as usize];
    for (i, level) in levels.iter().enumerate() {
        // how often each of them is in something longer that is a term as well
        let mut inside: FxHashMap<&[u32], u32> = FxHashMap::default();
        for (c, &count) in levels.get(i + 1).into_iter().flatten().filter(|(c, _)| good(c)) {
            for part in [&c[1..], &c[..c.len() - 1]] {
                let most = inside.entry(part).or_default();
                *most = count.max(*most);
            }
        }
        for (&c, &count) in level {
            let always = inside.get(c).is_some_and(|&i| i as f64 >= ALWAYS * count as f64);
            if c.len() > WORDS || always || !good(c) {
                continue;
            }
            let text: String = c.iter().map(|&w| words[w as usize]).collect();
            // the words may stand for one that the dictionary has
            if text.chars().count() <= CHARACTERS && !known.contains_key(text.as_str()) {
                found.push(Term { text, code: c.iter().flat_map(|&w| code(w)).collect(), count, weight: SHARE * part(count) * total, new: true });
            }
        }
    }
    found.sort_by(|a, b| b.count.cmp(&a.count).then(a.text.cmp(&b.text)));
    // different chains can make the same text
    let mut seen: FxHashSet<String> = FxHashSet::default();
    found.retain(|t| seen.insert(t.text.clone()));
    found.truncate(MOST);
    found
}

/// The contents of a text file, whatever program has written it. `None` if it is none.
pub fn read_text(bytes: &[u8]) -> Option<String> {
    let wide = |of: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes[2..].chunks_exact(2).map(|c| of([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units)
    };
    let text = match bytes {
        [0xff, 0xfe, ..] => wide(u16::from_le_bytes),
        [0xfe, 0xff, ..] => wide(u16::from_be_bytes),
        _ => match std::str::from_utf8(bytes) {
            Ok(text) => text.trim_start_matches('\u{feff}').to_string(),
            Err(_) => crate::system::from_gb18030(bytes)?,
        },
    };
    // documents of other programs are full of such characters
    (!text.contains('\0')).then_some(text)
}
/// Leaves out what is an order to TeX.
fn without_orders(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek().is_some_and(char::is_ascii_alphabetic) {
            while chars.next_if(char::is_ascii_alphabetic).is_some() {}
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out
}

/// What has been learned from texts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Learned {
    pub texts: usize,
    /// Chinese characters that have been read, and those that were too many.
    pub characters: usize,
    pub left_out: usize,
    /// Words that the dictionary has and that are more likely now, and terms that it does not have.
    pub words: usize,
    pub terms: usize,
    /// The most frequent terms.
    pub examples: Vec<String>,
}

/// The first line of a file that is made here.
const MARK: &str = "# 从文章里学来的词，部署的时候自动生成，改了也会重写。想要它忘掉哪篇，就把那篇从文件夹里拿走。";
const EXAMPLES: usize = 6;

/// What a schema says about texts.
struct Place {
    schema: String,
    folder: PathBuf,
    pack: String,
    dict: String,
}

impl Deployer {
    fn places(&self) -> Vec<Place> {
        let default = rime_config::load_deployed(&self.dirs, "default").unwrap_or_default();
        let of = |id: String| {
            let c: Config = rime_config::load_deployed(&self.dirs, &format!("{id}.schema")).unwrap_or_default();
            Some(Place {
                folder: self.dirs.user.join(c.get_string("texts/folder").filter(|f| !f.is_empty())?),
                pack: c.get_string("texts/pack").filter(|p| !p.is_empty())?,
                dict: c.get_string("translator/dictionary")?,
                schema: id,
            })
        };
        selected_schemas(&default).into_iter().filter_map(of).collect()
    }
    /// The folder for texts to learn from, if one of the selected schemas has any.
    pub fn texts_folder(&self) -> Option<PathBuf> {
        self.places().into_iter().next().map(|p| p.folder)
    }
    /// Brings everything up to date that is made of texts. False if something went wrong.
    pub fn learn_texts(&self) -> bool {
        self.places().iter().all(|p| {
            let done = self.learn(p);
            if let Err(e) = &done {
                self.log(format!("schema '{}' learns nothing from texts: {e}", p.schema));
            }
            done.is_ok()
        })
    }
    /// The same for the first schema that learns from texts, and what it has learned.
    pub fn learn_texts_now(&self) -> Option<Learned> {
        let done = self.places().first().map(|p| self.learn(p))?;
        done.map_err(|e| self.log(format!("nothing is learned from texts: {e}"))).ok()
    }
    fn learn(&self, p: &Place) -> Result<Learned, String> {
        let source = self.dirs.user.join(format!("{}.dict.yaml", p.pack));
        let (compiled, plain) = (self.dirs.staging.join(format!("{}.table.bin", p.pack)), self.dirs.staging.join(format!("{}.txt", p.pack)));
        let old = std::fs::read_to_string(&source).unwrap_or_default();
        if !old.is_empty() && !old.starts_with(MARK) {
            return Err(format!("{} belongs to somebody else", source.display()));
        }
        let mut done = Learned::default();
        let texts = self.texts_in(&p.folder, &mut done);
        if texts.is_empty() {
            for f in [&source, &compiled, &plain] {
                remove(f)?;
            }
            if !old.is_empty() {
                self.log(format!("schema '{}': no more texts to learn from", p.schema));
            }
            return Ok(done);
        }
        let file = format!("{}.table.bin", p.dict);
        let table = self.deployed_file(&file).and_then(|f| Table::open(&f)).ok_or_else(|| format!("{file} is missing"))?;
        let words = words_of(&table, &texts);
        done.terms = words.iter().filter(|w| w.new).count();
        done.words = words.len() - done.terms;
        done.examples = words.iter().filter(|w| w.new && w.code.len() > 2).map(|w| w.text.clone()).take(EXAMPLES).collect();
        let mut out = format!("{MARK}\n---\nname: {}\nversion: \"1\"\nsort: by_weight\n...\n\n", p.pack);
        for w in &words {
            let code: Vec<&str> = w.code.iter().map(|&s| table.syllable(s)).collect();
            let _ = writeln!(out, "{}\t{}\t{:.0}", w.text, code.join(" "), w.weight.max(1.0));
        }
        drop(table);
        if out != old {
            write(&source, &out)?;
        }
        let all = texts.join("\n");
        if std::fs::read(&plain).map(|b| fingerprint(0, &b)).ok() != Some(fingerprint(0, all.as_bytes())) {
            write(&plain, &all)?;
        }
        self.log(format!("schema '{}': {} words and {} terms from {} texts with {} characters", p.schema, done.words, done.terms, done.texts, done.characters));
        match self.source_file(&format!("{}.schema.yaml", p.schema)) {
            Some(s) if !self.schema_update(&s) => Err("cannot compile the pack".into()),
            _ => Ok(done),
        }
    }
    /// The texts in a folder, the latest first, as far as they are not too much. Always in the same order.
    fn texts_in(&self, folder: &Path, done: &mut Learned) -> Vec<String> {
        let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
        let mut files: Vec<(SystemTime, PathBuf)> = files
            .filter(|f| is_plain_text(&f.path()))
            .map(|f| (f.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH), f.path()))
            .collect();
        files.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        let mut out = Vec::new();
        for (_, file) in files {
            let text = std::fs::read(&file).ok().and_then(|b| read_text(&b));
            let Some(text) = text else {
                self.log(format!("{} is not a plain text", file.display()));
                continue;
            };
            let mut text = if has_ending(&file, "tex") { without_orders(&text) } else { text };
            let room = ENOUGH - done.characters;
            let n = text.chars().filter(|c| is_han(*c)).count();
            if n > room {
                let end = text.char_indices().filter(|c| is_han(c.1)).nth(room).map_or(text.len(), |c| c.0);
                text.truncate(end);
                done.left_out += n - room;
            }
            done.characters += n.min(room);
            if n > 0 && room > 0 {
                done.texts += 1;
                out.push(text);
            }
        }
        out
    }
}
fn has_ending(file: &Path, ending: &str) -> bool {
    file.extension().is_some_and(|e| e.eq_ignore_ascii_case(ending))
}
/// Going by its name.
pub fn is_plain_text(file: &Path) -> bool {
    PLAIN_TEXTS.iter().any(|e| has_ending(file, e))
}
fn write(file: &Path, text: &str) -> Result<(), String> {
    let part = file.with_extension("new");
    std::fs::write(&part, text).and_then(|_| std::fs::rename(&part, file)).map_err(|e| format!("{}: {e}", file.display()))
}
fn remove(file: &Path) -> Result<(), String> {
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(format!("{}: {e}", file.display())),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_of_all_programs_can_be_read() {
        let text = "蓝莓压路机 a\r\n";
        let units: Vec<u16> = text.encode_utf16().collect();
        let little: Vec<u8> = [0xff, 0xfe].into_iter().chain(units.iter().flat_map(|u| u.to_le_bytes())).collect();
        let big: Vec<u8> = [0xfe, 0xff].into_iter().chain(units.iter().flat_map(|u| u.to_be_bytes())).collect();
        let with_mark = ["\u{feff}", text].concat().into_bytes();
        for bytes in [text.as_bytes(), &with_mark, &little, &big] {
            assert_eq!(read_text(bytes).as_deref(), Some(text));
        }
        // neither a program nor a document of Word
        assert_eq!(read_text(b"PK\x03\x04\x00\x00"), None);
        #[cfg(windows)]
        assert_eq!(read_text(b"\xc0\xb6\xdd\xae a").as_deref(), Some("蓝莓 a"));
    }
    #[test]
    fn orders_to_tex_are_no_words() {
        assert_eq!(without_orders("\\section{引言}见\\cite{a}，100\\%"), " {引言}见 {a}，100\\%");
    }
}
