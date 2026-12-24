// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Lets a dictionary of simplified characters go on with what the user has taught another one, such as
//! `luna_pinyin`.
//!
//! There are user dictionaries with word lists that were imported with word and code in each other's place: the code
//! is "你好" and the word is "nihao". Nobody can ever type them. Here they are put right and become a dictionary of
//! their own, a pack for the new one.
use crate::switcher::selected_schemas;
use crate::user_dicts::{Opened, Records, get, set};
use crate::{Deployer, UserDictManager};
use rayon::prelude::*;
use rime_config::{Config, RIME_VERSION};
use rime_dict::table::Table;
use rime_userdb_io::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;

pub struct Adoption<'a> {
    /// Names of user dictionaries.
    pub from: &'a str,
    pub to: &'a str,
    /// The compiled dictionary that `to` goes with.
    pub table: &'a Table,
    /// Turns a word into simplified characters; `None` if it stays the same.
    pub convert: &'a (dyn Fn(&str) -> Option<String> + Sync),
    /// Name of the dictionary for words that were imported the wrong way round.
    pub pack: &'a str,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Adopted {
    /// Words that `to` has got.
    pub words: usize,
    /// Those of them that were written in other characters before.
    pub converted: usize,
    /// Words that `to` cannot have, because its dictionary does not know their syllables.
    pub foreign: usize,
    /// Words that were the wrong way round and are in the pack now.
    pub repaired: usize,
    /// ... that the dictionary has already.
    pub known: usize,
    /// ... whose letters are not a reading of the word.
    pub unreadable: usize,
}

pub(crate) fn is_han(c: char) -> bool {
    matches!(c, '\u{3007}' | '\u{3400}'..='\u{9fff}' | '\u{20000}'..='\u{3ffff}')
}

/// Finds the syllables of a word in letters without spaces.
struct Splitter<'t> {
    readings: HashMap<char, Vec<&'t str>>,
    syllables: HashSet<&'t str>,
}
impl<'t> Splitter<'t> {
    fn new(table: &'t Table) -> Splitter<'t> {
        let mut readings: HashMap<char, Vec<&str>> = HashMap::new();
        for node in table.trie.children(0) {
            let syllable = table.syllable(table.trie.label(node));
            for e in table.trie.entries(node) {
                let mut chars = table.text(e).chars();
                if let (Some(c), None) = (chars.next(), chars.next()) {
                    readings.entry(c).or_default().push(syllable);
                }
            }
        }
        Splitter { readings, syllables: table.syllables().collect() }
    }
    /// Length of `syllable` at the beginning of `letters`, which may spell it in another way.
    fn begins(letters: &str, syllable: &str) -> Option<usize> {
        let other = match syllable {
            "lve" => "lue",
            "nve" => "nue",
            "lv" => "lyu",
            "nv" => "nyu",
            _ => syllable,
        };
        [syllable, other].into_iter().find(|s| letters.starts_with(s)).map(str::len)
    }
    fn split(&self, word: &[char], letters: &str, strange: usize, out: &mut Vec<&'t str>) -> bool {
        let Some((c, rest)) = word.split_first() else { return letters.is_empty() };
        if letters.len() < word.len() {
            return false;
        }
        for &s in self.readings.get(c).map_or(&[][..], |r| r) {
            if let Some(n) = Self::begins(letters, s) {
                out.push(s);
                if self.split(rest, &letters[n..], strange, out) {
                    return true;
                }
                out.pop();
            }
        }
        // a reading that the dictionary does not have for the character
        if strange > 0 {
            for n in (1..=letters.len().min(6)).rev() {
                if let Some(s) = letters.get(..n).and_then(|s| self.syllables.get(s)) {
                    out.push(s);
                    if self.split(rest, &letters[n..], strange - 1, out) {
                        return true;
                    }
                    out.pop();
                }
            }
        }
        false
    }
    fn code(&self, word: &str, letters: &str) -> Option<Vec<&'t str>> {
        let word: Vec<char> = word.chars().collect();
        let letters: String = letters.chars().filter(|c| c.is_ascii_lowercase()).collect();
        let mut out = Vec::with_capacity(word.len());
        (0..=(word.len() / 3).min(1)).any(|strange| self.split(&word, &letters, strange, &mut out)).then_some(out)
    }
}

impl Deployer {
    /// A schema can say that its user dictionary begins with the words of another one:
    ///
    /// ```yaml
    /// adopt:
    ///   user_dict: luna_pinyin
    ///   opencc_config: t2s.json   # how to write them
    ///   pack: my_words            # also in translator/packs; for words that were imported the wrong way round
    /// ```
    ///
    /// That is done when the schema is deployed and nobody has used it yet.
    pub fn adopt_words(&self) -> bool {
        let default = rime_config::load_deployed(&self.dirs, "default").unwrap_or_default();
        selected_schemas(&default).iter().all(|id| {
            let schema = rime_config::load_deployed(&self.dirs, &format!("{id}.schema")).unwrap_or_default();
            self.adopt_for(id, &schema).is_none_or(|done| {
                if let Err(e) = &done {
                    self.log(format!("schema '{id}' does not get the words of the old user dictionary: {e}"));
                }
                done.is_ok()
            })
        })
    }
    /// `None` if there is nothing to do.
    fn adopt_for(&self, id: &str, schema: &Config) -> Option<Result<(), String>> {
        let from = schema.get_string("adopt/user_dict")?;
        let dict = schema.get_string("translator/dictionary")?;
        let to = schema.get_string("translator/user_dict").unwrap_or_else(|| dict.clone());
        let there = |name: &str| self.dirs.user.join(format!("{name}.userdb")).exists();
        if from == to || there(&to) || !there(&from) {
            return None;
        }
        Some(self.adopt_now(id, schema, &from, &dict, &to))
    }
    fn adopt_now(&self, id: &str, schema: &Config, from: &str, dict: &str, to: &str) -> Result<(), String> {
        let name = format!("{dict}.table.bin");
        let table = [&self.dirs.staging, &self.dirs.prebuilt].into_iter().find_map(|d| Table::open(&d.join(&name)));
        let table = table.ok_or_else(|| format!("{name} is missing"))?;
        let converter = match schema.get_string("adopt/opencc_config") {
            Some(file) => {
                let path = [&self.dirs.user, &self.dirs.shared].into_iter().map(|d| d.join("opencc").join(&file)).find(|p| p.exists());
                let path = path.ok_or_else(|| format!("{file} is missing"))?;
                Some(rime_opencc::Opencc::load(&path).map_err(|e| format!("{}: {e}", path.display()))?)
            }
            None => None,
        };
        let convert = |word: &str| converter.as_ref().and_then(|c| c.convert_text(word)).filter(|w| w != word);
        let pack = schema.get_string("adopt/pack").unwrap_or_else(|| format!("{to}_adopted"));
        let done = UserDictManager::new(self)
            .adopt(&Adoption { from, to, table: &table, convert: &convert, pack: &pack })
            .ok_or("the dictionaries cannot be used")?;
        drop(table);
        self.log(format!("schema '{id}' begins with the words of '{from}': {done:?}"));
        let source = self.source_file(&format!("{id}.schema.yaml")).filter(|_| done.repaired > 0);
        if source.is_some_and(|s| !self.schema_update(&s)) {
            return Err("cannot compile the pack".into());
        }
        Ok(())
    }
}

impl UserDictManager {
    /// Adds the words of one user dictionary to another one. Words that are there already stay as they are, so doing
    /// it again does no harm. The pack is written to the user's folder and has to be deployed.
    pub fn adopt(&self, a: &Adoption) -> Option<Adopted> {
        let mut done = Adopted::default();
        let Opened { db: old, .. } = self.open(a.from, false)?;
        let splitter = Splitter::new(a.table);
        let mut new: BTreeMap<Vec<u8>, Value> = BTreeMap::new();
        let mut reversed: Vec<(String, String)> = Vec::new();
        old.scan("", None, |code, text, value| {
            let code = code.trim_end();
            if code.chars().next().is_some_and(is_han) && text.bytes().all(|b| b.is_ascii_lowercase() || b == b' ' || b == b'\'') {
                reversed.push((code.to_string(), text.to_string()));
            } else if value.commits < 0 {
                // deleted
            } else if code.split(' ').any(|s| !splitter.syllables.contains(s)) {
                done.foreign += 1;
            } else {
                let simple = (a.convert)(text);
                done.converted += simple.is_some() as usize;
                let key = format!("{code} \t{}", simple.as_deref().unwrap_or(text)).into_bytes();
                // several old words may have become one
                new.entry(key)
                    .and_modify(|v| {
                        v.commits = v.commits.saturating_add(value.commits);
                        v.dee += value.dee;
                        v.tick = v.tick.max(value.tick);
                    })
                    .or_insert(value);
            }
            true
        });
        let tick = old.tick();
        drop(old);

        let Opened { db, existed } = self.open(a.to, true)?;
        let ours = Records::from_db(&db);
        new.retain(|k, _| ours.get(k).is_none());
        done.words = new.len();
        let mut meta = db.meta();
        for (key, value) in [("/rime_version", RIME_VERSION), ("/user_id", &self.user_id)] {
            if get(&meta, key).is_none() {
                set(&mut meta, key, value);
            }
        }
        let tick = if existed { tick.max(db.tick()) } else { tick };
        set(&mut meta, "/tick", &tick.to_string());
        if !self.store(&db, &ours.overlay(&new), &meta, tick) {
            return None;
        }

        // the other way round
        enum Fate {
            Known,
            Unreadable,
            Line(String),
        }
        let lines: Vec<Fate> = reversed
            .par_iter()
            .map(|(word, letters)| {
                let simple = (a.convert)(word);
                let word = simple.as_deref().unwrap_or(word);
                let Some(code) = splitter.code(word, letters) else { return Fate::Unreadable };
                let ids: Vec<u32> = code.iter().filter_map(|s| a.table.syllable_id(s)).collect();
                let node = a.table.trie.walk(&ids);
                if node != rime_dict::trie::NONE && a.table.trie.entries(node).any(|e| a.table.text(e) == word) {
                    return Fate::Known;
                }
                Fate::Line(format!("{word}\t{}\t1\n", code.join(" ")))
            })
            .collect();
        let mut text = String::new();
        let _ = write!(
            text,
            "# Rime dictionary\n# encoding: utf-8\n#\n\
             # Words that were imported into '{}' with word and code in each other's place, put right.\n\
             ---\nname: {}\nversion: \"1\"\nsort: original\n...\n",
            a.from, a.pack
        );
        let mut seen = HashSet::new();
        for l in &lines {
            match l {
                Fate::Known => done.known += 1,
                Fate::Unreadable => done.unreadable += 1,
                Fate::Line(l) => {
                    if seen.insert(l.as_str()) {
                        done.repaired += 1;
                        text.push_str(l);
                    } else {
                        done.known += 1;
                    }
                }
            }
        }
        if done.repaired > 0 {
            let file = self.user_dir.join(format!("{}.dict.yaml", a.pack));
            if let Err(e) = std::fs::write(&file, text) {
                self.log(format!("{}: {e}", file.display()));
                return None;
            }
        }
        Some(done)
    }
}
