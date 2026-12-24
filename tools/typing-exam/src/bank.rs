// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The questions: texts with the places of their words and the letters to type for each character.
//!
//! One text per line: time, source, the text itself, then its runs of Chinese characters (what stands between two
//! punctuation marks) separated by " | ". A run is the byte in the text where it begins, a colon, and its words
//! separated by spaces, each as `word/syl'syl`. A new line in the text is written as `\n`.
use std::fmt::Write;
use std::path::Path;

/// Something that is typed at once.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    /// Where it stands in the text.
    pub at: usize,
    pub text: String,
    /// One for each character.
    pub syllables: Vec<String>,
}
pub struct Text {
    pub time: String,
    pub source: String,
    pub text: String,
    /// The words of a run follow each other without a gap.
    pub runs: Vec<Vec<Word>>,
}

pub fn escape(text: &str) -> String {
    text.replace('\n', "\\n").replace('\t', " ")
}

impl Text {
    pub fn chars(&self) -> usize {
        self.runs.iter().flatten().map(|w| w.syllables.len()).sum()
    }
    pub fn line(&self) -> String {
        let mut s = format!("{}\t{}\t{}\t", self.time, self.source, escape(&self.text));
        for (i, run) in self.runs.iter().enumerate() {
            let _ = write!(s, "{}{}:", if i > 0 { " | " } else { "" }, run.first().map_or(0, |w| w.at));
            for (k, w) in run.iter().enumerate() {
                let _ = write!(s, "{}{}/{}", if k > 0 { " " } else { "" }, w.text, w.syllables.join("'"));
            }
        }
        s
    }
    fn parse(line: &str) -> Option<Text> {
        let mut f = line.split('\t');
        let (time, source, text, runs) = (f.next()?, f.next()?, f.next()?.replace("\\n", "\n"), f.next()?);
        let run = |r: &str| {
            let (at, words) = r.split_once(':')?;
            let mut at: usize = at.parse().ok()?;
            let word = |w: &str| {
                let (word, code) = w.split_once('/')?;
                let syllables: Vec<String> = code.split('\'').map(str::to_string).collect();
                let begin = at;
                at += word.len();
                let right = syllables.len() == word.chars().count() && text.get(begin..at) == Some(word);
                right.then(|| Word { at: begin, text: word.into(), syllables })
            };
            words.split(' ').map(word).collect::<Option<Vec<Word>>>()
        };
        let runs = runs.split(" | ").map(run).collect::<Option<Vec<_>>>()?;
        Some(Text { time: time.into(), source: source.into(), text, runs })
    }
}

pub fn read(path: &Path) -> Result<Vec<Text>, String> {
    let all = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let texts = all.lines().enumerate().map(|(i, l)| Text::parse(l).ok_or(format!("{}, line {}: not a question", path.display(), i + 1)));
    texts.collect()
}

/// Small and always the same for the same seed.
pub struct Random(u64);
impl Random {
    pub fn new(seed: u64) -> Random {
        Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }
    pub fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 33) as usize) % n.max(1)
    }
    pub fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            v.swap(i, self.below(i + 1));
        }
    }
}

/// Leaves out the texts that share `length` Chinese characters in a row with one of `known`, whatever stands between
/// them. Returns how many are gone.
pub fn drop_known(texts: &mut Vec<Text>, known: &[Text], length: usize) -> usize {
    let han = |t: &Text| t.text.chars().filter(|c| crate::corpus::is_han(*c)).collect::<Vec<char>>();
    let seen: std::collections::HashSet<Box<[char]>> = known.iter().flat_map(|t| han(t).windows(length).map(Box::from).collect::<Vec<_>>()).collect();
    let before = texts.len();
    texts.retain(|t| !han(t).windows(length).any(|w| seen.contains(w)));
    before - texts.len()
}

/// About `chars` characters in the order they were written. Neighbouring texts stay together: what somebody has just
/// said is what he is likely to say again, and that is what learning is about.
pub fn sample(texts: Vec<Text>, chars: usize, seed: u64) -> Vec<Text> {
    const BLOCK: usize = 40;
    let mut blocks: Vec<usize> = (0..texts.len().div_ceil(BLOCK)).collect();
    Random::new(seed).shuffle(&mut blocks);
    let mut take = vec![false; blocks.len()];
    let mut n = 0;
    for b in blocks {
        if n >= chars {
            break;
        }
        take[b] = true;
        n += texts[b * BLOCK..].iter().take(BLOCK).map(Text::chars).sum::<usize>();
    }
    texts.into_iter().enumerate().filter(|(i, _)| take[i / BLOCK]).map(|(_, t)| t).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_come_back() {
        let line = "2026-01-01\town\t嘿，你好啊\\n走\t6:你好/ni'hao 啊/a | 16:走/zou";
        let t = Text::parse(line).unwrap();
        assert_eq!((t.line().as_str(), t.chars(), t.runs.len()), (line, 4, 2));
        assert_eq!((t.runs[0][1].at, t.runs[1][0].at, &t.text[..t.runs[1][0].at]), (12, 16, "嘿，你好啊\n"));
        // the place has to be right, and a syllable for each character
        assert!(Text::parse("t\ts\t你好\t3:你好/ni'hao").is_none());
        assert!(Text::parse("t\ts\t你好\t0:你好/ni").is_none());
    }
    #[test]
    fn known_texts_are_left_out() {
        let text = |t: &str| Text { time: "-".into(), source: "s".into(), text: t.into(), runs: Vec::new() };
        let known = [text("一二三，四五六七八九十甲乙丙"), text("子丑寅卯")];
        // punctuation does not hide anything, and twelve are needed
        let mut texts = vec![text("说：二三四五六、七八九十甲乙丙！"), text("二三四五六七八九十甲乙"), text("寅卯一二三四五六七八九十")];
        assert_eq!(drop_known(&mut texts, &known, 12), 1);
        assert_eq!(texts.len(), 2);
    }
    #[test]
    fn samples_keep_the_order_and_the_neighbours() {
        let texts = |n: usize| (0..n).map(|i| Text::parse(&format!("{i:05}\ts\t好\t0:好/hao")).unwrap()).collect::<Vec<_>>();
        let s = sample(texts(1000), 200, 7);
        assert_eq!(s.len(), 200);
        assert!(s.is_sorted_by(|a, b| a.time < b.time));
        let again: Vec<String> = sample(texts(1000), 200, 7).into_iter().map(|t| t.time).collect();
        assert_eq!(again, s.iter().map(|t| t.time.clone()).collect::<Vec<_>>());
        assert_eq!(sample(texts(10), 200, 7).len(), 10);
    }
}
