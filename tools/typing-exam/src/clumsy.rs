// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Somebody whose fingers slip: one letter goes wrong in everything that he types at once.
//!
//! What goes wrong how often is what users of a Pinyin input method have corrected with BackSpace (Zheng et al., "Why
//! Press Backspace?", ACL 2011, tables 2 to 6): 47.06% omitted, 28.17% too many, 19.04% other letters, 7.46% swapped;
//! which letters it is mostly about; and that swapped letters mostly belong to different hands. The numbers behind "mostly"
//! are not in the paper, the weights here are a guess. Some letters are taken at random, so that the engine meets errors
//! that it does not expect.
use crate::bank::{Random, Word};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Omitted,
    Extra,
    Other,
    Swapped,
}
impl Kind {
    pub const ALL: [(Kind, &'static str, usize); 4] =
        [(Kind::Omitted, "omitted", 4706), (Kind::Extra, "extra", 2817), (Kind::Other, "other", 1904), (Kind::Swapped, "swapped", 746)];
    fn any(r: &mut Random) -> Kind {
        let mut n = r.below(Kind::ALL.iter().map(|k| k.2).sum());
        for (k, _, share) in Kind::ALL {
            if n < share {
                return k;
            }
            n -= share;
        }
        Kind::Omitted
    }
}

/// What is typed for a word.
#[derive(Clone, Debug, PartialEq)]
pub struct Letters {
    pub typed: String,
    /// Where each syllable ends.
    pub ends: Vec<usize>,
    /// If a letter is missing or there is one too many, it cannot be said for sure where the syllable ends: so many
    /// letters before or after that is right as well.
    pub vague: usize,
    /// The time before each letter as a share of the usual one, if the typist has any.
    pub shares: Vec<f32>,
}
impl Letters {
    pub fn right(word: &Word) -> Letters {
        let mut end = 0;
        let ends = word.syllables.iter().map(|s| {
            end += s.len();
            end
        });
        Letters { ends: ends.collect(), typed: word.syllables.concat(), vague: 0, shares: Vec::new() }
    }
}

const ROWS: [&str; 3] = ["qwertyuiop", "asdfghjkl", "zxcvbnm"];
fn beside(l: u8) -> Vec<u8> {
    let row = ROWS.iter().map(|r| r.as_bytes()).find(|r| r.contains(&l));
    let near = |r: &[u8]| {
        let at = r.iter().position(|&x| x == l).unwrap_or(0);
        [at.checked_sub(1).map(|i| r[i]), r.get(at + 1).copied()].into_iter().flatten().collect()
    };
    row.map_or(Vec::new(), near)
}
fn above_or_below(l: u8) -> Vec<u8> {
    let find = |l: u8| ROWS.iter().enumerate().find_map(|(r, s)| s.bytes().position(|x| x == l).map(|i| (r as i32, i as i32)));
    let Some((r, i)) = find(l) else { return Vec::new() };
    let near = |&x: &u8| find(x).is_some_and(|(s, k)| (s == r + 1 && (k == i || k == i - 1)) || (s == r - 1 && (k == i || k == i + 1)));
    (b'a'..=b'z').filter(near).collect()
}
fn sounds_like(l: u8) -> Vec<u8> {
    let groups = ["ae", "ae", "mn", "bp", "dt", "zcs", "gkh", "jqx", "ln", "fh"];
    groups.iter().filter(|g| g.as_bytes().contains(&l)).flat_map(|g| g.bytes()).filter(|&x| x != l).collect()
}
fn is_left(l: u8) -> bool {
    b"qwertasdfgzxcvb".contains(&l)
}
/// One of them, as often as its weight says.
fn draw<T: Copy>(r: &mut Random, all: &[(T, usize)]) -> Option<T> {
    let mut n = r.below(all.iter().map(|a| a.1).sum());
    all.iter().find(|a| {
        let here = n < a.1;
        n = n.saturating_sub(a.1);
        here
    }).map(|a| a.0)
}

/// What somebody does who always types the vowels of huang, xian or shua in the wrong order: haung, xain, shau. None if there
/// is no such syllable.
pub fn vowels(word: &Word) -> Option<Letters> {
    let mut l = Letters::right(word);
    let typed: Vec<String> = word.syllables.iter().map(|s| s.replace("ua", "au").replace("ia", "ai")).collect();
    let typed = typed.concat();
    if typed == l.typed {
        return None;
    }
    l.typed = typed;
    Some(l)
}

/// How long people take from one letter to the next, as shares of what is usual for them, and how much more often they
/// need so much when something goes wrong: letters left out, too many, others, and swapped. Counted in 136 million
/// keystrokes (see crates/word-choice/examples/keystrokes.rs). The last share is the end.
const SHARES: [f32; 17] = [0.02, 0.05, 0.1, 0.15, 0.2, 0.3, 0.4, 0.5, 0.65, 0.8, 1.0, 1.25, 1.6, 2.2, 3.5, 6.0, 9.0];
const RIGHT: [f32; 16] = [0.009, 0.005, 0.02, 0.074, 0.47, 1.256, 2.807, 9.543, 14.631, 20.184, 20.357, 13.95, 7.637, 4.077, 2.63, 2.35];
const WRONG: [[f32; 16]; 4] = [
    [7.47, 4.61, 0.67, 0.31, 0.19, 0.17, 0.19, 0.22, 0.27, 0.38, 0.56, 0.92, 1.62, 2.02, 2.04, 2.04],
    [23.36, 91.23, 83.69, 32.63, 9.23, 3.2, 1.94, 1.41, 1.17, 0.99, 0.78, 0.61, 0.5, 0.37, 0.23, 0.18],
    [2.49, 6.1, 5.1, 2.08, 0.88, 0.59, 0.55, 0.56, 0.63, 0.76, 0.95, 1.2, 1.55, 1.91, 1.84, 2.75],
    [2.89, 18.73, 39.68, 26.69, 10.91, 3.98, 2.02, 1.18, 0.93, 0.82, 0.75, 0.75, 0.89, 1.08, 0.82, 0.3],
];
fn share(wrong: Option<Kind>, r: &mut Random) -> f32 {
    let weights: Vec<(usize, usize)> = (0..16).map(|i| (i, (RIGHT[i] * wrong.map_or(1.0, |k| WRONG[k as usize][i]) * 1e4) as usize)).collect();
    let i = draw(r, &weights).unwrap_or(10);
    SHARES[i] + (SHARES[i + 1] - SHARES[i]) * r.below(1000) as f32 / 1000.0
}
/// Types as people do: 1.5 letters out of 100 go wrong, and huang becomes haung in two of five cases. Takes his time, too.
pub fn natural(word: &Word, r: &mut Random) -> Letters {
    let mut typed = Letters::right(word);
    // the letter whose time tells about it
    let mut wrong: Option<(Kind, usize)> = None;
    if r.below(1000) < 15 * typed.typed.len()
        && let Some(l) = slip(word, None, r)
    {
        let first = l.typed.bytes().zip(typed.typed.bytes()).position(|(a, b)| a != b).unwrap_or(typed.typed.len());
        let same = l.typed.len() == typed.typed.len();
        let kind = match l.typed.len().cmp(&typed.typed.len()) {
            std::cmp::Ordering::Less => Kind::Omitted,
            std::cmp::Ordering::Greater => Kind::Extra,
            _ if l.typed.as_bytes().get(first + 1) != typed.typed.as_bytes().get(first + 1) => Kind::Swapped,
            _ => Kind::Other,
        };
        wrong = Some((kind, first + (same && kind == Kind::Swapped) as usize + (kind == Kind::Extra && r.below(2) == 0) as usize));
        typed = l;
    } else if vowels(word).is_some() {
        let mut syllables = word.syllables.clone();
        let mut at = 0;
        for s in &mut syllables {
            let other = s.replace("ua", "au").replace("ia", "ai");
            if other != *s && r.below(5) < 2 {
                let first = s.find("ua").or(s.find("ia")).unwrap_or(0);
                wrong = Some((Kind::Swapped, at + first + 1));
                *s = other;
            }
            at += s.len();
        }
        typed.typed = syllables.concat();
    }
    typed.shares = (0..typed.typed.len()).map(|i| share(wrong.filter(|w| w.1 == i).map(|w| w.0), r)).collect();
    typed
}

/// Types a word with one letter wrong. None if there is nothing that could go wrong that way.
pub fn slip(word: &Word, kind: Option<Kind>, r: &mut Random) -> Option<Letters> {
    let right = Letters::right(word);
    let letters = right.typed.as_bytes();
    let kind = kind.unwrap_or_else(|| Kind::any(r));
    let begins = |i: usize| i == 0 || right.ends.contains(&i);
    let alone = |i: usize| begins(i) && right.ends.contains(&(i + 1));
    let before = |i: usize| i.checked_sub(1).map_or(b' ', |i| letters[i]);
    let mut typed = letters.to_vec();
    // from which letter on the ends move, and how far
    let (at, by) = match kind {
        Kind::Omitted => {
            let weight = |i: usize| match letters[i] {
                _ if alone(i) => 0,
                b'i' => 30,
                b'g' if before(i) == b'n' && !begins(i) => 30,
                b'e' | b'u' => 25,
                b'h' if b"zcs".contains(&before(i)) && !begins(i) => 25,
                b'a' | b'o' | b'n' => 15,
                _ => 5,
            };
            let all: Vec<(usize, usize)> = (0..letters.len()).map(|i| (i, if i == 0 { weight(i) / 5 } else { weight(i) })).collect();
            let i = draw(r, &all)?;
            typed.remove(i);
            (i, -1)
        }
        Kind::Extra => {
            let i = 1 + r.below(letters.len());
            let (left, next) = (before(i), letters.get(i).copied());
            let mut all: Vec<(u8, usize)> = [(b'i', 20), (b'a', 20), (b'o', 20), (b'e', 10), (b'u', 10), (left, 15)].to_vec();
            all.extend(beside(left).into_iter().map(|l| (l, 10)));
            all.extend(next.iter().flat_map(|&n| beside(n)).map(|l| (l, 10)));
            all.push((b'a' + r.below(26) as u8, 5));
            if left == b'n' && right.ends.contains(&i) {
                all.push((b'g', 60));
            }
            if b"zcs".contains(&left) && next.is_some_and(|n| n != b'h') {
                all.push((b'h', 60));
            }
            typed.insert(i, draw(r, &all)?);
            (i - 1, 1)
        }
        Kind::Other => {
            let i = r.below(letters.len());
            let mut all: Vec<(u8, usize)> = beside(letters[i]).into_iter().map(|l| (l, 25)).collect();
            all.extend(sounds_like(letters[i]).into_iter().map(|l| (l, 15)));
            all.extend(above_or_below(letters[i]).into_iter().map(|l| (l, 3)));
            all.push((b'a' + r.below(26) as u8, 5));
            all.retain(|a| a.0 != letters[i]);
            typed[i] = draw(r, &all)?;
            (letters.len(), 0)
        }
        Kind::Swapped => {
            let weight = |i: usize| if letters[i - 1] == letters[i] { 0 } else if is_left(letters[i - 1]) != is_left(letters[i]) { 4 } else { 1 };
            let all: Vec<(usize, usize)> = (1..letters.len()).map(|i| (i, weight(i))).collect();
            let i = draw(r, &all)?;
            typed.swap(i - 1, i);
            (letters.len(), 0)
        }
    };
    let ends = right.ends.iter().map(|&e| if e > at { e.saturating_add_signed(by) } else { e }).collect();
    Some(Letters { typed: String::from_utf8(typed).ok()?, ends, vague: by.unsigned_abs(), shares: Vec::new() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(code: &str) -> Word {
        Word { at: 0, text: "字".repeat(code.split('\'').count()), syllables: code.split('\'').map(str::to_string).collect() }
    }
    #[test]
    fn one_letter_goes_wrong() {
        let mut r = Random::new(3);
        for code in ["wei'lai", "shen'me", "zhong", "a", "xiang", "de", "e'yu"] {
            let w = word(code);
            let right = Letters::right(&w);
            for (kind, name, _) in Kind::ALL {
                for _ in 0..200 {
                    let Some(s) = slip(&w, Some(kind), &mut r) else {
                        assert_eq!(code, "a", "{name}");
                        continue;
                    };
                    assert_ne!(s.typed, right.typed, "{code} {name}");
                    let more = s.typed.len() as isize - right.typed.len() as isize;
                    assert_eq!(more, [-1, 1, 0, 0][kind as usize]);
                    assert_eq!((s.ends.len(), *s.ends.last().unwrap()), (w.syllables.len(), s.typed.len()));
                    assert!(s.ends.is_sorted_by(|a, b| a < b) && s.ends[0] > 0, "{code} {name}: {s:?}");
                }
            }
        }
    }
    #[test]
    fn vowels_in_the_wrong_order() {
        assert_eq!(vowels(&word("shuang'huang")).unwrap().typed, "shaunghaung");
        assert_eq!(vowels(&word("xian'zai")).unwrap().typed, "xainzai");
        assert_eq!(vowels(&word("wei'lai")), None);
    }
    #[test]
    fn like_a_person() {
        let mut r = Random::new(5);
        let (mut wrong, mut fast) = (0, 0);
        for _ in 0..4000 {
            let l = natural(&word("huang'se"), &mut r);
            assert_eq!(l.shares.len(), l.typed.len());
            assert!(l.shares.iter().all(|s| (0.02..9.0).contains(s)));
            if l.typed == "haungse" {
                (wrong, fast) = (wrong + 1, fast + (l.shares[2] < 0.4) as usize);
            }
        }
        assert!((1300..1700).contains(&wrong), "{wrong}");
        assert!((0.1..0.3).contains(&(fast as f32 / wrong as f32)), "{fast} of {wrong}");
    }
    #[test]
    fn as_often_as_people_do() {
        let mut r = Random::new(1);
        let mut n = [0usize; 4];
        (0..100_000).for_each(|_| n[Kind::any(&mut r) as usize] += 1);
        assert!(n[0].abs_diff(46_260) < 700 && n[1].abs_diff(27_691) < 700 && n[3].abs_diff(7_333) < 400, "{n:?}");
        // e and i in "wei" belong to different hands, w and e do not
        let mut swapped = (0..1000).filter_map(|_| slip(&word("wei"), Some(Kind::Swapped), &mut r)).map(|s| s.typed);
        assert!(swapped.by_ref().take(500).filter(|t| t == "wie").count() > 300);
    }
}
