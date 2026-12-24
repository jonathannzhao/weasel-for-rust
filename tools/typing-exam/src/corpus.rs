// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Makes questions out of plain text: finds the words and how each character is read.
//!
//! The two are separate. Readings come from the longest likely words of a dictionary with readings, because long words
//! settle characters that are read in more than one way. The words that somebody would type one at a time come from a
//! word list that no input method uses as its dictionary, so that no contestant has seen the cuts before.
use crate::bank::{Random, Text, Word};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// A run is typed by syllables, so nobody writes longer words at once.
const LONGEST_WORD: usize = 4;
const LONGEST_PHRASE: usize = 12;

pub fn is_han(c: char) -> bool {
    matches!(c, '\u{4e00}'..='\u{9fff}' | '\u{3400}'..='\u{4dbf}' | '\u{3007}' | '\u{20000}'..='\u{323af}')
}

/// How a character that stands by itself is read. The dictionary gives both readings the same weight, or has the
/// frequency of the character for each: it was made for choosing characters, not for reading them.
const ALONE: &[(char, &str)] = &[
    ('地', "de"), ('得', "de"), ('长', "chang"), ('行', "xing"), ('谁', "shei"), ('这', "zhe"), ('调', "tiao"),
    ('弹', "tan"), ('系', "xi"), ('降', "jiang"), ('血', "xue"), ('熟', "shu"), ('薄', "bao"), ('哟', "yo"), ('嗯', "en"),
];
/// Which of two readings of the same word is the usual one: the dictionary has them with the same weight.
const IN_WORDS: &[(char, &str)] = &[
    ('血', "xue"), ('熟', "shu"), ('露', "lu"), ('落', "luo"), ('调', "tiao"), ('薄', "bo"), ('圈', "quan"), ('伯', "bo"), ('谁', "shei"),
];
const USUAL: &[(&str, &str)] = &[("还给", "huan gei"), ("不得了", "bu de liao"), ("怎么着", "zen me zhe")];

fn usual_syllables(word: &str, reading: &str) -> usize {
    let whole = USUAL.iter().filter(|u| **u == (word, reading)).count();
    whole + word.chars().zip(reading.split(' ')).filter(|w| IN_WORDS.contains(w)).count()
}

#[derive(Default)]
struct Lexicon {
    /// Word → reading, -ln(probability).
    words: HashMap<String, (String, f64)>,
    longest: usize,
    /// For a character that is in no word.
    unknown: f64,
}
impl Lexicon {
    /// `entries`: word, reading, weight. Of several readings the one with the greatest weight counts, then the usual one.
    fn new(entries: impl Iterator<Item = (String, String, f64)>) -> Lexicon {
        let mut all: HashMap<String, (String, f64)> = HashMap::new();
        let mut total = 0.0;
        for (word, reading, weight) in entries {
            let weight = weight.max(0.1);
            total += weight;
            match all.get_mut(&word) {
                Some(old) if (old.1, usual_syllables(&word, &old.0)) >= (weight, usual_syllables(&word, &reading)) => {}
                Some(old) => *old = (reading, weight),
                None => _ = all.insert(word, (reading, weight)),
            }
        }
        for w in all.values_mut() {
            w.1 = -(w.1 / total).ln();
        }
        Lexicon { longest: all.keys().map(|k| k.chars().count()).max().unwrap_or(1), words: all, unknown: total.max(1.0).ln() + 3.0 }
    }
    /// The most probable way to cut `run` into words of at most `longest` characters.
    fn cut<'a>(&self, run: &'a str, longest: usize) -> Vec<&'a str> {
        let at: Vec<usize> = run.char_indices().map(|c| c.0).chain([run.len()]).collect();
        let n = at.len() - 1;
        let mut best = vec![(0.0, 0usize); n + 1];
        for end in 1..=n {
            best[end] = (1..=end.min(self.longest).min(longest))
                .filter_map(|k| {
                    let word = &run[at[end - k]..at[end]];
                    let cost = self.words.get(word).map(|w| w.1).or((k == 1).then_some(self.unknown))?;
                    Some((best[end - k].0 + cost, k))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .unwrap_or((f64::MAX, 1));
        }
        let mut words = Vec::new();
        let mut end = n;
        while end > 0 {
            let k = best[end].1;
            words.push(&run[at[end - k]..at[end]]);
            end -= k;
        }
        words.reverse();
        words
    }
}

pub struct Annotator {
    readings: Lexicon,
    cuts: Lexicon,
    /// Characters of simplified writing.
    standard: HashSet<char>,
}

fn dict_lines(path: &Path) -> Result<Vec<String>, String> {
    let all = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let body = all.split_once("\n...").map_or(all.as_str(), |x| x.1);
    Ok(body.lines().filter(|l| !l.is_empty() && !l.starts_with('#')).map(str::to_string).collect())
}

impl Annotator {
    /// `dicts` has rime-ice (words with readings) and jieba (words) in folders of these names.
    pub fn new(dicts: &Path) -> Result<Annotator, String> {
        let mut entries = Vec::new();
        let mut standard = HashSet::new();
        for file in ["8105", "base", "ext"] {
            for l in dict_lines(&dicts.join(format!("rime-ice/cn_dicts/{file}.dict.yaml")))? {
                let mut f = l.split('\t');
                let (Some(word), Some(code)) = (f.next(), f.next()) else { continue };
                let weight: f64 = f.next().and_then(|w| w.trim().parse().ok()).unwrap_or(1.0);
                let n = word.chars().count();
                if code.split(' ').count() != n || !code.bytes().all(|b| b.is_ascii_lowercase() || b == b' ') {
                    continue;
                }
                if file == "8105" {
                    standard.extend(word.chars());
                }
                let mut chars = word.chars();
                if let (Some(c), None) = (chars.next(), chars.next())
                    && ALONE.iter().any(|a| a.0 == c && a.1 != code)
                {
                    continue;
                }
                entries.push((word.to_string(), code.to_string(), weight));
            }
        }
        let readings = Lexicon::new(entries.into_iter());
        let path = dicts.join("jieba/dict.txt");
        let list = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let cuts = Lexicon::new(list.lines().filter_map(|l| {
            let mut f = l.split(' ');
            let (word, weight) = (f.next()?, f.next()?.parse().ok()?);
            word.chars().all(is_han).then(|| (word.to_string(), String::new(), weight))
        }));
        Ok(Annotator { readings, cuts, standard })
    }
    pub fn is_simplified(&self, text: &str) -> bool {
        text.chars().filter(|c| is_han(*c)).all(|c| self.standard.contains(&c))
    }
    /// One syllable for each character, `None` for characters that are not in the dictionary.
    fn read(&self, run: &str) -> Vec<Option<String>> {
        let mut out: Vec<Option<String>> = Vec::new();
        let words = self.readings.cut(run, usize::MAX);
        for (i, w) in words.iter().enumerate() {
            let Some((code, _)) = self.readings.words.get(*w) else {
                out.push(None);
                continue;
            };
            let before = if i > 0 { words[i - 1].chars().next_back() } else { None };
            let alone = match (*w, before) {
                // "I have to", not "ran so fast that"
                ("得", Some(b)) if "我你您他她它们咱就还又总也都可谁".contains(b) => "dei",
                // lines, trades
                ("行", Some(b)) if "一二两三四五六七八九十百千几每各这那哪第半多".contains(b) => "hang",
                _ => code,
            };
            out.extend(alone.split(' ').map(|s| Some(s.to_string())));
        }
        out
    }
    /// The runs of Chinese characters in a text, as questions.
    pub fn annotate(&self, text: &str) -> Vec<Vec<Word>> {
        let mut runs = Vec::new();
        for run in text.split(|c| !is_han(c)).filter(|r| !r.is_empty()) {
            let syllables = self.read(run);
            let mut words: Vec<Word> = Vec::new();
            // both are parts of the same string
            let mut at = run.as_ptr() as usize - text.as_ptr() as usize;
            let mut done = 0;
            for w in self.cuts.cut(run, LONGEST_WORD) {
                let n = w.chars().count();
                let s: Option<Vec<String>> = syllables[done..done + n].iter().cloned().collect();
                done += n;
                at += w.len();
                match s {
                    Some(syllables) => words.push(Word { at: at - w.len(), text: w.into(), syllables }),
                    // nobody knows how to type it: as if it was a punctuation mark
                    None => runs.push(std::mem::take(&mut words)),
                }
            }
            runs.push(words);
        }
        runs.retain(|r| !r.is_empty());
        runs
    }
}

/// People leave a space between Chinese and other words, or do not; it is not what they type.
pub fn without_spaces(text: &str) -> String {
    let all: Vec<char> = text.chars().collect();
    let letter = |i: Option<usize>| i.and_then(|i| all.get(i)).copied();
    let kept = (0..all.len()).filter(|&i| {
        let (a, b) = (letter(i.checked_sub(1)), letter(Some(i + 1)));
        let between = |x: Option<char>, y: Option<char>| x.is_some_and(is_han) && y.is_some_and(|c| c.is_ascii_alphanumeric());
        !(all[i] == ' ' && (between(a, b) || between(b, a)))
    });
    kept.map(|i| all[i]).collect()
}
impl Annotator {
    /// The same with words of Latin letters in the runs: each letter is typed as it is. Only runs that have both.
    pub fn annotate_mixed(&self, text: &str) -> Vec<Vec<Word>> {
        let is_part = |c: char| is_han(c) || c.is_ascii_alphabetic();
        let mut runs = Vec::new();
        for run in text.split(|c| !is_part(c)).filter(|r| r.chars().any(is_han) && r.chars().any(|c| c.is_ascii_alphabetic())) {
            let mut at = run.as_ptr() as usize - text.as_ptr() as usize;
            let before = text[..at].chars().next_back();
            let after = text[at + run.len()..].chars().next();
            // "3D打印", "a.exe", "10ms": not what this is about
            let glued = |c: Option<char>, fine: &str| c.is_some_and(|c| c.is_ascii_graphic() && !fine.contains(c));
            let mut words: Vec<Word> = Vec::new();
            let mut known = !glued(before, ",!?:;()\"'") && !glued(after, ",.!?:;()\"'");
            for part in run.chars().collect::<Vec<char>>().chunk_by(|a, b| is_han(*a) == is_han(*b)) {
                let part: String = part.iter().collect();
                if part.chars().all(is_han) {
                    let read = self.annotate(&part);
                    known &= read.len() == 1 && read[0].iter().map(|w| w.text.len()).sum::<usize>() == part.len();
                    words.extend(read.into_iter().flatten().map(|w| Word { at: at + w.at, ..w }));
                } else {
                    known &= part.len() > 1;
                    words.push(Word { at, syllables: part.to_ascii_lowercase().chars().map(String::from).collect(), text: part.clone() });
                }
                at += part.len();
            }
            if known {
                runs.push(words);
            }
        }
        runs
    }
}

/// Texts with words of other languages in them, like `make`.
pub fn make_mixed(a: &Annotator, source: &str, lines: &str, take: Option<usize>, seed: u64) -> Vec<Text> {
    let mut all: Vec<&str> = lines.lines().collect();
    if take.is_some() {
        let mut seen = HashSet::new();
        all.retain(|l| {
            let text = l.rsplit('\t').next().unwrap_or(l);
            let count = |f: &dyn Fn(char) -> bool| text.chars().filter(|c| f(*c)).count();
            let (han, latin) = (count(&is_han), count(&|c| c.is_ascii_alphabetic()));
            (6..=60).contains(&han) && (2..=30).contains(&latin) && a.is_simplified(text) && seen.insert(text)
        });
        Random::new(seed).shuffle(&mut all);
    }
    let texts = all.iter().map(|l| {
        let text = without_spaces(&l.rsplit('\t').next().unwrap_or(l).replace("\\n", "\n"));
        Text { time: l.split_once('\t').map_or("-", |x| x.0).into(), source: source.into(), runs: a.annotate_mixed(&text), text }
    });
    texts.filter(|t| !t.runs.is_empty()).take(take.unwrap_or(usize::MAX)).collect()
}

/// A line is a text, or a time and a text, with whatever else between them. With `take`, that many of them are drawn; they have to be simplified, of a
/// usual length, and different from each other.
pub fn make(a: &Annotator, source: &str, lines: &str, take: Option<usize>, seed: u64) -> Vec<Text> {
    let mut all: Vec<&str> = lines.lines().collect();
    if take.is_some() {
        let mut seen = HashSet::new();
        all.retain(|l| {
            let han = l.chars().filter(|c| is_han(*c)).count();
            let other = l.chars().filter(|c| c.is_ascii_alphanumeric()).count();
            (4..=40).contains(&han) && other == 0 && a.is_simplified(l) && seen.insert(*l)
        });
        Random::new(seed).shuffle(&mut all);
        all.truncate(take.unwrap_or(0));
    }
    let texts = all.iter().map(|l| {
        let time = l.split_once('\t').map_or("-", |x| x.0);
        let text = l.rsplit('\t').next().unwrap_or(l).replace("\\n", "\n");
        Text { time: time.into(), source: source.into(), runs: a.annotate(&text), text }
    });
    texts.filter(|t| !t.runs.is_empty()).collect()
}

/// What somebody types at once who writes a phrase or a short sentence before he looks: up to the next punctuation
/// mark, or as many whole words as fit.
pub fn phrases(run: &[Word]) -> Vec<Word> {
    let mut out: Vec<Word> = Vec::new();
    // nobody thinks in letters when he types a word of Latin ones
    let size = |w: &Word| w.text.chars().filter(|c| is_han(*c)).count() + 2 * w.text.split(is_han).filter(|t| !t.is_empty()).count();
    for w in run {
        match out.last_mut() {
            Some(p) if size(p) + size(w) <= LONGEST_PHRASE => {
                p.text.push_str(&w.text);
                p.syllables.extend(w.syllables.iter().cloned());
            }
            _ => out.push(w.clone()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(word: &str, code: &str, weight: f64) -> (String, String, f64) {
        (word.into(), code.into(), weight)
    }
    fn annotator() -> Annotator {
        let words = [
            entry("银行", "yin hang", 50.0), entry("行", "xing", 90.0), entry("银", "yin", 5.0), entry("我", "wo", 100.0),
            entry("得", "de", 80.0), entry("去", "qu", 70.0), entry("快", "kuai", 30.0), entry("跑", "pao", 20.0),
        ];
        let cuts = [entry("银行", "", 5.0), entry("我", "", 50.0), entry("去", "", 20.0), entry("得", "", 20.0)];
        Annotator { readings: Lexicon::new(words.into_iter()), cuts: Lexicon::new(cuts.into_iter()), standard: Default::default() }
    }
    fn code(runs: &[Vec<Word>]) -> String {
        let run = |r: &Vec<Word>| r.iter().map(|w| w.syllables.join("'")).collect::<Vec<_>>().join(" ");
        runs.iter().map(run).collect::<Vec<_>>().join("|")
    }

    #[test]
    fn words_settle_the_reading() {
        let a = annotator();
        assert_eq!(code(&a.annotate("我得去银行，行")), "wo dei qu yin'hang|xing");
        assert_eq!(code(&a.annotate("跑得快")), "pao de kuai");
        // a character that nobody can read ends the run
        let runs = a.annotate("我龘去");
        assert_eq!((code(&runs).as_str(), runs[1][0].at), ("wo|qu", 6));
    }
    #[test]
    fn words_of_latin_letters() {
        let a = annotator();
        let text = without_spaces("我 GitHub 去银行。得 a.exe 我去 OK，去 of the 银行 3D 我");
        assert_eq!(text, "我GitHub去银行。得a.exe我去OK，去of the银行3D我");
        let runs = a.annotate_mixed(&text);
        assert_eq!(code(&runs), "wo g'i't'h'u'b qu yin'hang|qu o'f");
        assert_eq!(phrases(&runs[0]).len(), 1);
        for w in runs.iter().flatten() {
            assert_eq!(&text[w.at..w.at + w.text.len()], w.text);
        }
    }
    #[test]
    fn the_usual_reading_of_two() {
        let l = Lexicon::new([entry("血腥", "xie xing", 5.0), entry("血腥", "xue xing", 5.0), entry("一行", "yi hang", 5.0), entry("一行", "yi xing", 4.0)].into_iter());
        assert_eq!((l.words["血腥"].0.as_str(), l.words["一行"].0.as_str()), ("xue xing", "yi hang"));
    }
    #[test]
    fn phrases_end_after_twelve() {
        let word = |t: &str| Word { at: 0, text: t.into(), syllables: t.chars().map(|_| "a".to_string()).collect() };
        let run: Vec<Word> = ["一二三", "四五六七", "八九十", "一二三", "四"].into_iter().map(word).collect();
        let p: Vec<usize> = phrases(&run).iter().map(|w| w.syllables.len()).collect();
        assert_eq!(p, [10, 4]);
    }
}
