// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Makes the dictionary of the schema smart_pinyin out of the tables of the Wanxiang project.
//!
//!   dict-import <folder with the tables> <version> <dictionary to write>
//!
//! The tables have tones; whoever types Pinyin leaves them out. So readings that differ in nothing but the
//! tone become one entry, and their frequencies are added. How to get the tables: schemas/smart_pinyin/README.md.
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt::Write;
use std::path::Path;
use std::process::ExitCode;

/// What its authors call the core: characters, words, words with several readings, common mistakes,
/// places, people. A word that is in several tables has its frequency from the one where it is greatest.
const TABLES: &[&str] = &["zi", "jichu", "duoyin", "cuoyin", "diming", "mingren", "yiren"];

/// "nǚ ér" → "nv er". Nothing for codes that are not Pinyin.
fn without_tones(code: &str) -> Option<String> {
    let mut out = String::with_capacity(code.len());
    for c in code.chars() {
        out.push(match c {
            'a'..='z' | ' ' => c,
            'ā' | 'á' | 'ǎ' | 'à' => 'a',
            'ē' | 'é' | 'ě' | 'è' => 'e',
            'ī' | 'í' | 'ǐ' | 'ì' => 'i',
            'ō' | 'ó' | 'ǒ' | 'ò' => 'o',
            'ū' | 'ú' | 'ǔ' | 'ù' => 'u',
            'ü' | 'ǖ' | 'ǘ' | 'ǚ' | 'ǜ' => 'v',
            'ń' | 'ň' | 'ǹ' => 'n',
            'ḿ' => 'm',
            // tones that stand by themselves, as in m̀
            '\u{300}' | '\u{301}' | '\u{304}' | '\u{30c}' => continue,
            _ => return None,
        });
    }
    Some(out)
}

/// The code as it is typed. Nothing for codes that cannot be.
///
/// 嗯 is written en, as everybody types it. If n were a syllable by itself, the letter would no longer stand for
/// all the words that begin with it; the same goes for the readings m and hm, which only a few rare characters have.
fn typed(code: &str) -> Option<String> {
    let plain = without_tones(code)?;
    let syllables = plain.split(' ').map(|s| match s {
        "" | "m" | "hm" => None,
        "n" | "ng" => Some("en"),
        s => Some(s),
    });
    Some(syllables.collect::<Option<Vec<_>>>()?.join(" "))
}

#[derive(Default)]
struct Count {
    read: usize,
    /// Neither a word nor a comment, or with a code that nobody types.
    refused: usize,
    /// Entries that another one of the same table was merged with.
    merged: usize,
    new: usize,
}

/// Word and code → frequency.
type Words = HashMap<(String, String), u64>;

fn read(table: &str, all: &mut Words) -> Count {
    let mut n = Count::default();
    let mut words = Words::new();
    let body = table.split_once("\n...").map_or("", |t| t.1);
    for line in body.lines().skip(1).map(str::trim_end).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        n.read += 1;
        let mut columns = line.split('\t');
        let (word, code) = (columns.next().unwrap_or(""), columns.next().and_then(typed));
        let Some(code) = code.filter(|c| c.split(' ').count() == word.chars().count()) else {
            n.refused += 1;
            continue;
        };
        let frequency = columns.next().and_then(|f| f.parse().ok()).unwrap_or(0);
        match words.entry((word.into(), code)) {
            Entry::Vacant(e) => _ = e.insert(frequency),
            Entry::Occupied(mut e) => {
                *e.get_mut() += frequency;
                n.merged += 1;
            }
        }
    }
    for (word, frequency) in words {
        let known = all.entry(word).or_insert_with(|| {
            n.new += 1;
            0
        });
        *known = frequency.max(*known);
    }
    n
}

/// Wanxiang counts a character only where it stands by itself, so 壹 comes long before 意. That is right for finding
/// words in a sentence, but whoever types a single character often needs one for a name or a word that is in no
/// dictionary. So half of the frequency comes from how often the character occurs at all; what all characters with
/// the same reading have together stays the same.
fn balance(words: &mut Words) {
    let single = |word: &str| word.chars().nth(1).is_none();
    let mut anywhere: HashMap<(char, String), u64> = HashMap::new();
    for ((word, code), f) in words.iter() {
        for (c, s) in word.chars().zip(code.split(' ')) {
            *anywhere.entry((c, s.into())).or_default() += f;
        }
    }
    // for each reading: of characters by themselves, and of all of them
    let mut sums: HashMap<String, (f64, f64)> = HashMap::new();
    let all = |word: &str, code: &str| word.chars().next().and_then(|c| anywhere.get(&(c, code.to_string()))).map_or(0.0, |&n| n as f64);
    for ((word, code), f) in words.iter().filter(|w| single(&w.0.0)) {
        let sum = sums.entry(code.clone()).or_default();
        *sum = (sum.0 + *f as f64, sum.1 + all(word, code));
    }
    for ((word, code), f) in words.iter_mut().filter(|w| single(&w.0.0)) {
        let (alone, anywhere) = sums.get(code).copied().unwrap_or_default();
        let share = if anywhere > 0.0 { alone * all(word, code) / anywhere } else { 0.0 };
        *f = (((*f as f64 + share) / 2.0).round() as u64).max(1);
    }
}

fn write(words: &Words, version: &str) -> String {
    let mut lines: Vec<(&str, &str, u64)> = words.iter().map(|((word, code), &f)| (code.as_str(), word.as_str(), f)).collect();
    lines.sort_unstable_by(|a, b| a.0.cmp(b.0).then(b.2.cmp(&a.2)).then(a.1.cmp(b.1)));
    let mut out = format!(
        "# Rime dictionary\n# encoding: utf-8\n#\n\
         # Made by tools/dict-import from tables of the Wanxiang project ({}), {version},\n\
         # https://github.com/amzxyz/rime-wanxiang-data, by amzxyz, licensed under CC BY 4.0\n\
         # (https://creativecommons.org/licenses/by/4.0/).\n\
         # What was changed: tones removed; entries that then have the same characters and letters merged and\n\
         # their frequencies added; en instead of n and ng, nothing with the readings m and hm;\n\
         # the frequency of a character takes into account how often it occurs in words.\n\
         ---\nname: smart_pinyin\nversion: \"{version}\"\nsort: by_weight\n...\n",
        TABLES.join(", ")
    );
    for (code, word, frequency) in lines {
        let _ = writeln!(out, "{word}\t{code}\t{frequency}");
    }
    out
}

fn run(folder: &Path, version: &str, target: &Path) -> Result<(), String> {
    let mut words = Words::new();
    for t in TABLES {
        let path = folder.join(format!("{t}.dict.yaml"));
        let table = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let n = read(&table, &mut words);
        println!("{t}: {} entries, {} refused, {} differ in the tone only, {} new", n.read, n.refused, n.merged, n.new);
    }
    balance(&mut words);
    let text = write(&words, version);
    // somebody may be using the old one, or have linked to it
    let new = target.with_extension("new");
    std::fs::write(&new, &text).and_then(|_| std::fs::rename(&new, target)).map_err(|e| format!("{}: {e}", target.display()))?;
    println!("{}: {} entries, {} bytes", target.display(), words.len(), text.len());
    Ok(())
}

fn main() -> ExitCode {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [folder, version, target] = &a[..] else {
        eprintln!("dict-import <folder with the tables> <version> <dictionary to write>");
        return ExitCode::FAILURE;
    };
    match run(Path::new(folder), version, Path::new(target)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tones_disappear() {
        assert_eq!(without_tones("nǚ ér").as_deref(), Some("nv er"));
        assert_eq!(without_tones("lüè lǜ ḿ m\u{300}").as_deref(), Some("lve lv m m"));
        assert_eq!(without_tones("A'bān"), None);
        assert_eq!(typed("ńg hēng").as_deref(), Some("en heng"));
        assert_eq!((typed("ḿ"), typed("hǎo  de")), (None, None));
    }
    #[test]
    fn characters_in_words_count_half() {
        let mut all = Words::new();
        read("\n...\n壹\tyī\t60\n意\tyì\t40\n𠼞\tyī\t0\n得\tde\t7\n意思\tyì sī\t300\n", &mut all);
        balance(&mut all);
        let of = |w: &str, c: &str| all[&(w.to_string(), c.to_string())];
        // 100 for the reading: 60 and 40 by themselves, 15 and 85 anywhere
        assert_eq!((of("壹", "yi"), of("意", "yi")), (38, 63));
        assert_eq!((of("𠼞", "yi"), of("得", "de"), of("意思", "yi si")), (1, 7, 300));
    }
    #[test]
    fn readings_without_tones_are_merged() {
        let mut all = Words::new();
        let n = read("name: x\n...\n# 得\n得\tde\t30\n得\tdé\t12\n得\tděi\t5\n得\n\n地方\tdì fāng\t7\n地方\tdì\t7\n3D\t3D\n", &mut all);
        assert_eq!((n.read, n.refused, n.merged, n.new), (7, 3, 1, 3));
        let of = |all: &Words, w: &str, c: &str| all[&(w.to_string(), c.to_string())];
        assert_eq!((of(&all, "得", "de"), of(&all, "得", "dei")), (42, 5));
        // the same word in another table is not another use of it
        read("\n...\n地方\tdì fāng\t3\n地方\tdì fang\t2\n得\tde\t100\n", &mut all);
        assert_eq!((of(&all, "地方", "di fang"), of(&all, "得", "de")), (7, 100));
        let text = write(&all, "1");
        assert!(text.ends_with("\n...\n得\tde\t100\n得\tdei\t5\n地方\tdi fang\t7\n"), "{text}");
    }
}
