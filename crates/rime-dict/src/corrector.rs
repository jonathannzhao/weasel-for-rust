// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Spellings for letters that went wrong (dict/corrector): each key may have been hit instead of one beside it in the
//! same row. librime has another way, by edit distance, which is not compiled in.
use crate::prism::{self, Prism};
use smallvec::{SmallVec, smallvec};

/// What a reading counts if letters were wrong, however many: log(0.01).
pub const CREDIBILITY: f64 = -4.605170185988091;
/// More wrong letters than that are too many.
const TOLERANCE: u8 = 5;

/// The keys that may have been meant.
fn beside(key: u8) -> &'static [u8] {
    match key {
        b'1' => b"2qw",
        b'2' => b"13qwe",
        b'3' => b"24wer",
        b'4' => b"35ert",
        b'5' => b"46rty",
        b'6' => b"57tyu",
        b'7' => b"68yui",
        b'8' => b"79uio",
        b'9' => b"80iop",
        b'0' => b"9-op[",
        b'-' => b"0=p[]",
        b'=' => b"-[]\\",
        b'q' => b"w",
        b'w' => b"qe",
        b'e' => b"wr",
        b'r' => b"et",
        b't' => b"ry",
        b'y' => b"tu",
        b'u' => b"yi",
        b'i' => b"uo",
        b'o' => b"ip",
        b'p' => b"o[",
        b'[' => b"p]",
        b']' => b"[\\",
        b'\\' => b"]",
        b'a' => b"s",
        b's' => b"ad",
        b'd' => b"sf",
        b'f' => b"dg",
        b'g' => b"fh",
        b'h' => b"gj",
        b'j' => b"hk",
        b'k' => b"jl",
        b'l' => b"k;",
        b';' => b"l'",
        b'\'' => b";",
        b'z' => b"x",
        b'x' => b"zc",
        b'c' => b"xv",
        b'v' => b"cb",
        b'b' => b"vn",
        b'n' => b"bm",
        b'm' => b"n,",
        b',' => b"m.",
        b'.' => b",/",
        b'/' => b".",
        _ => b"",
    }
}

/// Finds the spellings that the first letters of `typed` may have been meant for, those without a wrong letter
/// included, in no particular order: calls `found` with each one and its length.
pub fn search(prism: &Prism, typed: &[u8], mut found: impl FnMut(u32, usize)) {
    // node, letters before it, how many of them were wrong
    let mut todo: SmallVec<[(u32, u32, u8); 64]> = smallvec![(0, 0, 0)];
    while let Some((node, at, wrong)) = todo.pop() {
        let Some(&key) = typed.get(at as usize) else { continue };
        let mut follow = |key: u8, wrong: u8| {
            let next = prism.step(node, key);
            if next == prism::NONE {
                return;
            }
            let spelling = prism.value(next);
            if spelling != prism::NONE {
                found(spelling, at as usize + 1);
            }
            todo.push((next, at + 1, wrong));
        };
        follow(key, wrong);
        if wrong < TOLERANCE {
            beside(key).iter().for_each(|&k| follow(k, wrong + 1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::algebra::Script;

    #[test]
    fn beside_goes_both_ways() {
        // digits stand for letters below them, but not the other way round
        for a in (0..=255u8).filter(|a| !b"1234567890-=".contains(a)) {
            for &b in beside(a) {
                assert!(a != b && beside(b).contains(&a), "{} {}", a as char, b as char);
            }
        }
    }
    #[test]
    fn finds_what_a_comparison_with_all_spellings_finds() {
        // any strings of up to seven of these keys: many of them are near each other
        let mut seed = 7u64;
        let mut string = |least: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let digits = seed >> 34;
            (0..least + (seed >> 31) % 7).map(|i| b"asdasdl;"[(digits >> (3 * i) & 7) as usize] as char).collect::<String>()
        };
        let mut names: Vec<String> = (0..4000).map(|_| string(1)).collect();
        names.sort();
        names.dedup();
        let p = Prism::from_bytes(&Prism::build(&Script::from_syllables(names.iter().map(|n| n.as_str())), [1, 2])).unwrap();
        let mut wrong_letters = [0; 9];
        for _ in 0..300 {
            let typed = string(0);
            let mut found = Vec::new();
            search(&p, typed.as_bytes(), |s, len| found.push((names[s as usize].clone(), len)));
            found.sort();
            let wrong = |n: &str| {
                let near = n.len() <= typed.len() && n.bytes().zip(typed.bytes()).all(|(n, t)| n == t || beside(t).contains(&n));
                near.then(|| n.bytes().zip(typed.bytes()).filter(|(n, t)| n != t).count())
            };
            let expected: Vec<_> = names.iter().filter(|n| wrong(n).is_some_and(|w| w <= 5)).map(|n| (n.clone(), n.len())).collect();
            assert_eq!(found, expected, "{typed}");
            names.iter().filter_map(|n| wrong(n)).for_each(|w| wrong_letters[w] += 1);
        }
        assert!(wrong_letters[0] > 100 && wrong_letters[5] > 10 && wrong_letters[6] > 0, "{wrong_letters:?}");
    }
}
