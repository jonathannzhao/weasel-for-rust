// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What is typed when a finger slips, and what was meant then.
//!
//! How often each kind of error happens is known from what users of a Pinyin input method have corrected with BackSpace:
//! 47% were letters left out (mostly i, g, e, u and h), 28% letters too many (mostly g, i, a, o and h), 19% other letters
//! (neighbours on the keyboard, or letters that sound alike), 7% letters that have changed places, most of them one of the
//! left hand with one of the right (Zheng et al., "Why Press Backspace?", ACL 2011: 54 million corrections). About 1.5
//! letters out of 100 go wrong (Zheng et al., "CHIME", IJCAI 2011).
//!
//! The logarithm of the probability of an error is added to what the language model thinks of the words. So nothing has to
//! be decided about the letters alone: a rare word that was typed as it should be competes with a usual one that was not.
//!
//! That is how it begins. Everybody has errors of his own, and what has happened is counted (see `Slips::adapt`). The time
//! between the keys tells something as well (see [`crate::Keys`]).
use crate::habits::{Habits, mix};
use crate::hash::Direct;
use crate::keys::{Haste, KINDS, Kind};
use std::collections::HashMap;

/// Of all letters that are typed.
const WRONG: f64 = 0.0151;
const OMITTED: f64 = WRONG * 0.463;
const EXTRA: f64 = WRONG * 0.277;
const OTHER: f64 = WRONG * 0.187;
const SWAPPED: f64 = WRONG * 0.073;

const ROWS: [&[u8]; 3] = [b"qwertyuiop", b"asdfghjkl", b"zxcvbnm"];
/// Letters that are taken for each other because they sound alike: in the South, and everywhere.
const ALIKE: [&[u8]; 11] = [b"ae", b"mn", b"zcs", b"ln", b"lr", b"fh", b"bp", b"dt", b"gkh", b"jqx", b"ou"];
const OFTEN_ALIKE: usize = 6;
/// People who type whole syllables do not abbreviate one in the middle. How odd that would be, is at first a guess: as if
/// somebody had abbreviated so many of the first ones. Then it is known (see `Slips::adapt`).
const SHORT: (f32, f32) = (0.4, 10.0);
/// What a syllable costs that this user does not usually type like that, as a logarithm: beside what the schema has for it,
/// which is that half of all are abbreviated.
fn oddness(short: f32, all: f32) -> f32 {
    (2.0 * (short + SHORT.0) / (all + SHORT.1)).ln().clamp(-5.0, -0.2)
}
/// The beginning of a syllable that stands for all of it.
fn is_short(typed: &[u8]) -> bool {
    matches!(typed, [_] | [b'z' | b'c' | b's', b'h'])
}

/// Row and place in the row, in halves of a key.
fn key(letter: u8) -> Option<(i32, i32)> {
    let row = ROWS.iter().position(|r| r.contains(&letter))?;
    let at = ROWS[row].iter().position(|&l| l == letter)?;
    // the second row is a quarter of a key to the right of the first one, the third one three quarters
    Some((row as i32, at as i32 * 4 + [0, 1, 3][row]))
}
fn is_left(letter: u8) -> bool {
    b"qwertasdfgzxcvb".contains(&letter)
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Nearness {
    Beside,
    AboveOrBelow,
    Far,
}
fn nearness(a: u8, b: u8) -> Nearness {
    match (key(a), key(b)) {
        (Some((r, x)), Some((s, y))) if a != b => match ((r - s).abs(), (x - y).abs()) {
            (0, ..=4) => Nearness::Beside,
            (1, ..=3) => Nearness::AboveOrBelow,
            _ => Nearness::Far,
        },
        _ => Nearness::Far,
    }
}
/// The first group of letters that sound alike with both of them.
fn alike(a: u8, b: u8) -> Option<usize> {
    ALIKE.iter().position(|g| a != b && g.contains(&a) && g.contains(&b))
}

/// How often the letter at `i` is left out, compared with an average one.
fn omission(meant: &[u8], i: usize) -> f64 {
    let after = |l: &[u8]| i > 0 && l.contains(&meant[i - 1]);
    let usual = match meant[i] {
        b'i' | b'e' | b'u' => 1.6,
        b'g' if after(b"n") => 1.6,
        b'h' if after(b"zcs") => 1.6,
        b'a' | b'o' | b'n' => 0.8,
        _ => 0.4,
    };
    // the beginning of a syllable is what one thinks of
    if i == 0 { usual * 0.25 } else { usual }
}
/// How often `letter` is what is typed too much between the first `i` letters and the others, compared with all letters.
fn addition(meant: &[u8], i: usize, letter: u8) -> f64 {
    let (before, after) = (i.checked_sub(1).map(|i| meant[i]), meant.get(i).copied());
    let beside = |l: Option<u8>| l.is_some_and(|l| nearness(l, letter) == Nearness::Beside);
    let nasal = letter == b'g' && before == Some(b'n') && after.is_none();
    let tongue = letter == b'h' && i == 1 && before.is_some_and(|b| b"zcs".contains(&b));
    match letter {
        _ if nasal || tongue => 0.35,
        _ if before == Some(letter) || after == Some(letter) => 0.12,
        b'a' | b'e' | b'i' | b'o' | b'u' if i > 0 => 0.1,
        _ if beside(before) || beside(after) => 0.05,
        _ => 0.0,
    }
}
/// How often `letter` is typed instead of `meant`, compared with all wrong letters.
fn replacement(meant: u8, letter: u8) -> f64 {
    let place = match nearness(meant, letter) {
        Nearness::Beside => 0.2,
        Nearness::AboveOrBelow => 0.03,
        Nearness::Far => 0.0,
    };
    let sound = match (meant, letter) {
        (b'a', b'e') | (b'e', b'a') => 0.25,
        _ => alike(meant, letter).map_or(0.0, |i| if i < OFTEN_ALIKE { 0.12 } else { 0.05 }),
    };
    place + sound
}
/// How often two letters change places, compared with an average pair: 0.37% with two hands and 0.16% with one. Vowels do
/// that much more often: ia 1.8%, ai 1.3%, ie 1.1%, au 1.0%, ao 0.6%, ua 0.5%, and with one hand iu 2.9%, ui 0.3%
/// (`examples/keystrokes.rs`).
fn exchange(a: u8, b: u8) -> f64 {
    let vowels = [a, b].iter().all(|l| b"aeiou".contains(l));
    match is_left(a) != is_left(b) {
        true if vowels => 14.0,
        false if vowels => 2.4,
        true => 1.4,
        false => 0.6,
    }
}

/// How firmly people keep to what is usual: so many errors do they begin with, expected as well as made. The first row is
/// for all errors of a kind, the second one for each pair of letters, the last one for the same error in the same syllable.
/// Measured with what 168 000 people did in one half of the sentences that they typed, and in the other half: whoever has
/// typed two letters in the wrong order once does that twice as often as others, and in the same word six times as often. Of
/// letters that are left out, and even more so of those too many, there is little that belongs to a person.
const FIRM: [[f32; KINDS]; 3] = [[2.7; KINDS], [1.2, 5.0, 0.7, 0.8], [5.0, 1.7, 0.45, 0.4]];
/// An error is never more likely than that, nor do errors of one kind get rarer than others by more than that.
const SURE: f32 = 0.5;
const RARE: f32 = 0.25;

/// Errors of one kind that are about the same letters. Those are: the letter before it and the one that is left out or too
/// many; the one that was meant and the one that was typed; those that have changed places, as they were meant.
fn group(kind: Kind, letters: [u8; 2]) -> u16 {
    ((kind as usize * LETTERS + place(letters[0])) * LETTERS + place(letters[1])) as u16
}
/// The alphabet, and nothing.
const LETTERS: usize = 27;
const GROUPS: usize = KINDS * LETTERS * LETTERS;

/// A syllable that letters stand for if one of them went wrong.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Slip {
    syllable: u32,
    /// Logarithm of the probability of the error, for this user.
    penalty: f32,
    /// The probability for anybody.
    usual: f32,
    /// Which spelling was meant.
    meant: u32,
    group: u16,
    /// The time before these letters says something about it.
    timed: [u8; 2],
    /// The letters that were typed are a syllable as they are.
    regular: bool,
}
const NEVER: u8 = u8::MAX;
impl Slip {
    fn kind(&self) -> usize {
        self.group as usize / (LETTERS * LETTERS)
    }
    /// `haste`: for the letters of the syllable.
    fn hint(&self, haste: &[Haste]) -> f32 {
        let known = self.timed.iter().filter_map(|&i| haste.get(i as usize)).map(|h| h[self.kind()]);
        known.reduce(f32::max).unwrap_or(0.0)
    }
}
/// Up to seven letters; the last byte tells how many.
fn pack(letters: &[u8]) -> u64 {
    let mut b = [0u8; 8];
    b[..letters.len()].copy_from_slice(letters);
    b[7] = letters.len() as u8;
    // a product with an odd number is as good a name, and mixed enough for the table
    u64::from_le_bytes(b).wrapping_mul(0x9e37_79b9_7f4a_7c15)
}
const LONGEST: usize = 7;
fn pairs() -> impl Iterator<Item = (u8, u8)> {
    (b'a'..=b'z').flat_map(|a| (b'a'..=b'z').filter(move |&b| b != a).map(move |b| (a, b)))
}
/// So many letters may belong to one syllable, with one too many and a separator.
pub(crate) const SPAN: usize = 8;

/// How letters are spelled when nothing goes wrong: node 0 is before the first one.
pub trait Spelling {
    fn next(&self, node: u32, letter: u8) -> Option<u32>;
    /// The syllables that the letters on the way to a node stand for: number, penalty, and whether all of it was typed.
    fn readings(&self, node: u32, f: &mut dyn FnMut(u32, f32, bool));
}

/// A syllable that leads from one position to another one. Position 2p is after p letters. Position 2p + 1 is after the
/// letters before p and the one behind it: those two have changed places, and p is still to come. (Within a syllable this is
/// an error like others; here it is about the last letter of one and the first of the next.)
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Way {
    pub syllable: u32,
    /// For how it was spelled, or for the error.
    pub penalty: f32,
    /// How many letters went wrong: 0 or 1.
    pub slips: u8,
    /// Not abbreviated.
    pub whole: bool,
}

/// What was probably meant instead of the letters that were typed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Repair {
    pub letters: String,
    /// For each position in `letters`, and the one after them, the position in what was typed.
    pub typed: Vec<u32>,
    /// What the errors cost.
    pub penalty: f32,
    /// How many syllables are changed that made sense as they were typed.
    pub regular: usize,
}

pub struct Slips {
    /// Strings of letters that are no spelling of a syllable but may stand for it all the same: a part of `list`.
    known: HashMap<u64, (u32, u32), Direct>,
    list: Vec<Slip>,
    spellings: Vec<Box<[u8]>>,
    /// The spelling of a syllable that letters are just as they should be.
    right: HashMap<u64, u32, Direct>,
    /// Logarithms of the probabilities that the last letter of a syllable and the first one of the next have changed places.
    across: Box<[[f32; LETTERS]; LETTERS]>,
    /// What an error counts beside the language model, compared with its probability.
    pub scale: f32,
    /// How much speaks for letters that are a syllable as they are, besides what is known about errors.
    pub doubt: f32,
    /// How odd it is if a syllable is abbreviated, as a logarithm.
    pub odd: f32,
}
fn is_letter(l: &u8) -> bool {
    l.is_ascii_lowercase()
}
fn place(l: u8) -> usize {
    if is_letter(&l) { (l - b'a') as usize + 1 } else { 0 }
}
/// Keys of what is counted: how often a syllable has been typed, how often it went wrong like that, how often one letter
/// came after another one in the next syllable, and how often those two have changed places.
fn syllable_key(meant: u64) -> u64 {
    mix(meant, 0, 4)
}
fn error_key(typed: u64, meant: u64) -> u64 {
    mix(typed, meant, 5)
}
/// How many syllables have been abbreviated.
fn short_key() -> u64 {
    mix(0, 0, 7)
}
fn across_key(a: u8, b: u8, swapped: bool) -> u64 {
    mix(u64::from_le_bytes([a, b, swapped as u8, 0, 0, 0, 0, 0]), 0, 6)
}
impl Slips {
    /// `spellings`: how syllables are spelled as a whole.
    pub fn new<'s>(spellings: impl Iterator<Item = (&'s str, u32)>) -> Slips {
        let all: Vec<(Box<[u8]>, u32)> = spellings
            .filter(|(s, _)| s.len() < LONGEST && s.as_bytes().iter().all(is_letter))
            .map(|(s, id)| (s.as_bytes().into(), id))
            .collect();
        let right: HashMap<u64, u32, Direct> = all.iter().enumerate().map(|(n, (s, id))| (mix(pack(s), *id as u64, 0), n as u32)).collect();
        let mut found: HashMap<(u64, u32), Slip> = HashMap::new();
        for (n, (meant, id)) in all.iter().enumerate() {
            let mut add = |typed: &[u8], probability: f64, kind: Kind, letters: [u8; 2], timed: [Option<usize>; 2]| {
                let key = (pack(typed), *id);
                if probability > 0.0 && !right.contains_key(&mix(key.0, *id as u64, 0)) {
                    let timed = timed.map(|t| t.filter(|&t| t < typed.len()).map_or(NEVER, |t| t as u8));
                    let usual = probability as f32;
                    let new = Slip { syllable: *id, penalty: usual.ln(), usual, meant: n as u32, group: group(kind, letters), timed, regular: false };
                    let old = found.entry(key).or_insert(new);
                    if new.usual > old.usual {
                        *old = new;
                    }
                }
            };
            let before = |i: usize| i.checked_sub(1).map_or(0, |i| meant[i]);
            for i in 0..meant.len() {
                let mut typed = meant.to_vec();
                for l in b'a'..=b'z' {
                    typed[i] = l;
                    add(&typed, OTHER * replacement(meant[i], l), Kind::Other, [meant[i], l], [Some(i), None]);
                }
                // of two letters nothing is left that could be told from an abbreviation
                if meant.len() > 2 {
                    let mut typed = meant.to_vec();
                    typed.remove(i);
                    // people who do not hear the difference between shen and sheng, or si and shi, are not in a hurry
                    let heard = !matches!((before(i), meant[i]), (b'n', b'g') | (b'z' | b'c' | b's', b'h'));
                    add(&typed, OMITTED * omission(meant, i), Kind::Omitted, [before(i), meant[i]], [heard.then_some(i), None]);
                }
                if i > 0 && meant[i] != meant[i - 1] {
                    let mut typed = meant.to_vec();
                    typed.swap(i - 1, i);
                    add(&typed, SWAPPED * exchange(meant[i - 1], meant[i]), Kind::Swapped, [meant[i - 1], meant[i]], [Some(i), None]);
                }
            }
            for i in 0..=meant.len() {
                let mut typed = meant.to_vec();
                typed.insert(i, b'a');
                for l in b'a'..=b'z' {
                    typed[i] = l;
                    // two keys were hit at once if they are neighbours, or one of them twice
                    let near = |other: Option<u8>| other.is_some_and(|o| o == l || nearness(o, l) == Nearness::Beside);
                    let timed = [near(Some(before(i))).then_some(i), near(meant.get(i).copied()).then_some(i + 1)];
                    add(&typed, EXTRA * addition(meant, i, l), Kind::Extra, [before(i), l], timed);
                }
            }
        }
        let mut found: Vec<(u64, Slip)> = found.into_iter().map(|((key, _), s)| (key, s)).collect();
        found.sort_unstable_by_key(|(key, s)| (*key, s.syllable));
        let mut slips = Slips {
            known: HashMap::default(),
            list: Vec::with_capacity(found.len()),
            spellings: all.into_iter().map(|s| s.0).collect(),
            right,
            across: Box::new([[0.0; LETTERS]; LETTERS]),
            scale: 0.8,
            doubt: 2.0,
            odd: oddness(0.0, 0.0),
        };
        let regular: std::collections::HashSet<u64> = slips.spellings.iter().map(|s| pack(s)).collect();
        for (a, b) in pairs() {
            slips.across[place(a)][place(b)] = (SWAPPED * exchange(a, b)).ln() as f32;
        }
        for (key, s) in found {
            let n = slips.list.len() as u32;
            slips.list.push(Slip { regular: regular.contains(&key), ..s });
            slips.known.entry(key).or_insert((n, n)).1 = n + 1;
        }
        slips
    }
    pub fn len(&self) -> usize {
        self.list.len()
    }
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
    /// Somebody types two vowels in the wrong order so many times as often as others. To be called once, before `adapt`.
    pub fn favour_vowels(&mut self, times: f32) {
        for s in self.list.iter_mut().filter(|s| s.kind() == Kind::Swapped as usize) {
            let pair = s.group as usize % (LETTERS * LETTERS);
            let vowel = |l: usize| b"aeiou".iter().any(|&v| place(v) == l);
            if vowel(pair / LETTERS) && vowel(pair % LETTERS) {
                s.usual *= times;
            }
        }
    }
    /// Makes errors more likely, or less, as often as this user has made them, compared with others who have typed as much.
    pub fn adapt(&mut self, habits: &Habits) {
        let names: Vec<u64> = self.spellings.iter().map(|s| pack(s)).collect();
        let typed: Vec<f32> = names.iter().map(|&n| habits.count(syllable_key(n))).collect();
        let short = habits.count(short_key());
        self.odd = oddness(short, short + typed.iter().sum::<f32>());
        let mut made = vec![0.0f32; self.list.len()];
        for (&key, &(from, to)) in &self.known {
            for i in from as usize..to as usize {
                made[i] = habits.count(error_key(key, names[self.list[i].meant as usize]));
            }
        }
        let across: Vec<(u8, u8, f32, f32, f32)> = pairs()
            .map(|(a, b)| {
                let usual = (SWAPPED * exchange(a, b)) as f32;
                (a, b, usual, habits.count(across_key(a, b, false)), habits.count(across_key(a, b, true)))
            })
            .collect();
        // what there was, and what would be usual, for all errors of a kind and then for each pair of letters
        let more = |(made, usual): (f32, f32), firm: f32| (made + firm) / (usual + firm);
        let mut kinds = [(0.0f32, 0.0f32); KINDS];
        for (s, made) in self.list.iter().zip(&made) {
            let k = &mut kinds[s.kind()];
            *k = (k.0 + made, k.1 + typed[s.meant as usize] * s.usual);
        }
        for (_, _, usual, typed, made) in &across {
            let k = &mut kinds[Kind::Swapped as usize];
            *k = (k.0 + made, k.1 + typed * usual);
        }
        let mut kind = [0.0; KINDS];
        (0..KINDS).for_each(|k| kind[k] = more(kinds[k], FIRM[0][k]).clamp(RARE, 1.0 / RARE));
        let mut groups = vec![(0.0f32, 0.0f32); GROUPS];
        for (s, made) in self.list.iter().zip(&made) {
            let g = &mut groups[s.group as usize];
            *g = (g.0 + made, g.1 + typed[s.meant as usize] * s.usual * kind[s.kind()]);
        }
        for (s, made) in self.list.iter_mut().zip(made) {
            let k = s.kind();
            let p = s.usual * kind[k] * more(groups[s.group as usize], FIRM[1][k]);
            s.penalty = (p * more((made, typed[s.meant as usize] * p), FIRM[2][k])).min(SURE).ln();
        }
        for (a, b, usual, typed, made) in across {
            let p = usual * kind[Kind::Swapped as usize];
            self.across[place(a)][place(b)] = (p * more((made, typed * p), FIRM[1][Kind::Swapped as usize])).min(SURE).ln();
        }
    }
    /// What these letters should have been if they were typed for this syllable, or for a part of it: how it is spelled. The
    /// same if nothing went wrong. None if it was abbreviated, or if it cannot be explained.
    pub fn meant(&self, typed: &[u8], syllable: u32) -> Option<&[u8]> {
        if typed.len() > LONGEST {
            return None;
        }
        let right = self.right.get(&mix(pack(typed), syllable as u64, 0)).copied();
        if right.is_none() && is_short(typed) {
            return None;
        }
        let n = right.or_else(|| self.readings(typed).iter().find(|s| s.syllable == syllable).map(|s| s.meant))?;
        Some(&self.spellings[n as usize])
    }
    /// The same for two syllables if the last letter of one and the first of the next have changed places.
    pub fn meant_across(&self, typed: [&[u8]; 2], syllables: [u32; 2]) -> Option<[Vec<u8>; 2]> {
        let mut meant = typed.map(|t| t.to_vec());
        let (last, first) = (meant[0].last().copied()?, meant[1].first().copied()?);
        *meant[0].last_mut()? = first;
        meant[1][0] = last;
        let right = |i: usize| self.meant(&meant[i], syllables[i]) == Some(&meant[i]);
        (first != last && right(0) && right(1)).then_some(meant)
    }
    /// What somebody had typed for a syllable, or was about to, when he took it back. `before`: everything that was there
    /// from its beginning on; `now`: what has come of that, the first `n` letters of which are the syllable. None if he may
    /// have changed his mind, or if it cannot be told yet what he did.
    pub fn taken_back(&self, before: &[u8], now: &[u8], n: usize, syllable: u32) -> Option<Vec<u8>> {
        let meant = now.get(..n).filter(|m| self.meant(m, syllable) == Some(m))?;
        let same = before.iter().zip(now).take_while(|(a, b)| a == b).count();
        if same == before.len() || same == now.len() {
            return None;
        }
        let mut best: Option<(f64, Vec<u8>)> = None;
        // `seen`: so many letters have to be there to tell this error from others
        let mut consider = |typed: Vec<u8>, probability: f64, seen: usize| {
            let fits = |(i, l): (usize, &u8)| typed.get(i).or_else(|| now.get(n + i - typed.len())).is_none_or(|x| x == l);
            if probability > 0.0 && before.len() >= seen && before.iter().enumerate().all(fits) && best.as_ref().is_none_or(|b| b.0 < probability) {
                best = Some((probability, typed));
            }
        };
        for i in 0..n {
            let changed = |f: &dyn Fn(&mut Vec<u8>)| {
                let mut m = meant.to_vec();
                f(&mut m);
                m
            };
            if let Some(&l) = before.get(i).filter(|l| **l != meant[i]) {
                consider(changed(&|m| m[i] = l), OTHER * replacement(meant[i], l), i + 1);
            }
            if n > 2 {
                consider(changed(&|m| _ = m.remove(i)), OMITTED * omission(meant, i), i + 2);
            }
            if i > 0 && meant[i - 1] != meant[i] {
                consider(changed(&|m| m.swap(i - 1, i)), SWAPPED * exchange(meant[i - 1], meant[i]), i + 1);
            }
        }
        for i in 0..=n {
            if let Some(&l) = before.get(i) {
                let typed = [&meant[..i], &[l], &meant[i..]].concat();
                consider(typed, EXTRA * addition(meant, i, l), i + 2);
            }
        }
        best.map(|b| b.1).filter(|t| t.len() <= LONGEST && self.readings(t).iter().any(|s| s.syllable == syllable))
    }
    /// How odd it is to type these syllables like that, as a logarithm; of the last one, somebody may be about to type the
    /// rest. `ends`: up to where each of them goes.
    pub fn oddness(&self, typed: &[u8], code: &[i32], ends: &[u32]) -> f32 {
        let mut at = 0;
        let mut short = 0;
        for (&syllable, &e) in code.iter().zip(ends).take(code.len().saturating_sub(1)) {
            let letters = typed.get(at..e as usize).unwrap_or_default();
            short += (is_short(letters) && self.meant(letters, syllable as u32).is_none()) as usize;
            at = e as usize;
        }
        short as f32 * self.odd
    }
    /// If these letters are only the beginning of a syllable, somebody has typed that on purpose.
    pub fn count_short(&self, habits: &mut Habits, typed: &[u8]) {
        if is_short(typed) {
            habits.happened(short_key());
        }
    }
    /// A syllable has been typed, right in the end.
    pub fn count(&self, habits: &mut Habits, meant: &[u8]) {
        if meant.len() <= LONGEST {
            habits.happened(syllable_key(pack(meant)));
        }
    }
    /// It went wrong like that.
    pub fn count_error(&self, habits: &mut Habits, typed: &[u8], meant: &[u8]) {
        if typed.len().max(meant.len()) <= LONGEST {
            habits.happened(error_key(pack(typed), pack(meant)));
        }
    }
    /// A syllable with this last letter came before one with that first letter, and whether they were typed the wrong way
    /// round.
    pub fn count_across(&self, habits: &mut Habits, last: u8, first: u8, swapped: bool) {
        habits.happened(across_key(last, first, false));
        if swapped {
            habits.happened(across_key(last, first, true));
        }
    }
    fn readings(&self, typed: &[u8]) -> &[Slip] {
        if typed.len() > LONGEST {
            return &[];
        }
        self.known.get(&pack(typed)).map_or(&[], |&(a, b)| &self.list[a as usize..b as usize])
    }
    /// The letters of a syllable from position 2p to 2e. What separates syllables belongs to the one before it, or to the
    /// first one.
    fn body(typed: &[u8], p: usize, e: usize) -> std::ops::Range<usize> {
        let first = if p == 0 { typed[..e].iter().take_while(|l| !is_letter(l)).count() } else { p };
        first..e - typed[first..e].iter().rev().take_while(|l| !is_letter(l)).count()
    }

    /// The syllables that lead from one position to another one.
    /// `haste`: what the time before each letter says; there may be less of that than letters.
    pub(crate) fn ways(&self, typed: &[u8], haste: &[Haste], spelling: &impl Spelling, from: usize, to: usize, mut f: impl FnMut(Way)) {
        let (p, e) = (from / 2, to / 2);
        let read = |letters: &mut dyn Iterator<Item = u8>, f: &mut dyn FnMut(u32, f32, bool)| {
            let mut node = 0;
            for l in letters {
                let Some(next) = Some(l).filter(is_letter).and_then(|l| spelling.next(node, l)) else { return };
                node = next;
            }
            if node != 0 {
                spelling.readings(node, f);
            }
        };
        match (from % 2, to % 2) {
            (0, 0) => {
                let body = Self::body(typed, p, e);
                let haste = haste.get(body.start..body.end.min(haste.len())).unwrap_or_default();
                let body = &typed[body];
                read(&mut body.iter().copied(), &mut |syllable, penalty, whole| f(Way { syllable, penalty, slips: 0, whole }));
                for s in self.readings(body) {
                    let doubt = if s.regular { self.doubt } else { 0.0 };
                    let penalty = (s.penalty + s.hint(haste)).min(0.0) * self.scale - doubt;
                    f(Way { syllable: s.syllable, penalty, slips: 1, whole: true });
                }
            }
            (0, 1) if is_letter(&typed[e]) && is_letter(&typed[e + 1]) && typed[e] != typed[e + 1] => {
                let first = Self::body(typed, p, e).start;
                let told = haste.get(e + 1).map_or(0.0, |h| h[Kind::Swapped as usize]);
                let cost = (self.across[place(typed[e + 1])][place(typed[e])] + told).min(0.0) * self.scale;
                read(&mut typed[first..e].iter().chain([&typed[e + 1]]).copied(), &mut |syllable, penalty, whole| {
                    if whole {
                        f(Way { syllable, penalty: penalty + cost, slips: 1, whole });
                    }
                });
            }
            (1, 0) if e >= p + 2 => {
                let rest = Self::body(typed, p + 2, e);
                read(&mut [typed[p]].iter().chain(&typed[rest]).copied(), &mut |syllable, penalty, whole| f(Way { syllable, penalty, slips: 0, whole }));
            }
            _ => {}
        }
    }

    /// What was meant if the letters were read as `code`. `into`: for each position the ways that lead there, and from
    /// where. None if they cannot be read like that; of several ways it is the most likely one.
    pub(crate) fn repair(&self, typed: &[u8], into: &[Vec<(u32, Way)>], code: &[u32]) -> Option<Repair> {
        struct Step {
            from: u32,
            to: u32,
            score: f32,
            way: Way,
            /// The step after it, in the layer before this one.
            next: usize,
        }
        // from the last syllable to the first one
        let mut layers: Vec<Vec<Step>> = Vec::with_capacity(code.len());
        for &syllable in code.iter().rev() {
            let known = layers.last().map_or(vec![(2 * typed.len() as u32, 0.0)], |l| l.iter().map(|s| (s.from, s.score)).collect());
            let mut layer: Vec<Step> = Vec::new();
            for (next, (to, score)) in known.into_iter().enumerate() {
                for &(from, way) in into.get(to as usize)?.iter().filter(|w| w.1.syllable == syllable) {
                    let odd = if !way.whole && next < layers.len() { self.odd } else { 0.0 };
                    let step = Step { from, to, score: score + way.penalty + odd, way, next };
                    match layer.iter_mut().find(|s| s.from == from) {
                        Some(s) if s.score >= step.score => {}
                        Some(s) => *s = step,
                        None => layer.push(step),
                    }
                }
            }
            layers.push(layer);
        }
        let mut at = layers.last()?.iter().position(|s| s.from == 0)?;
        let mut r = Repair { typed: vec![0], ..Default::default() };
        let mut letters: Vec<u8> = Vec::with_capacity(typed.len() + 2);
        for layer in layers.iter().rev() {
            let s = &layer[at];
            at = s.next;
            if s.way.slips > 0 {
                r.penalty += s.way.penalty;
            }
            let (p, e) = (s.from as usize / 2, s.to as usize / 2);
            let mut same = |range: std::ops::Range<usize>, r: &mut Repair| {
                // as they were typed, though perhaps in another order: so many letters are used up
                for i in range {
                    letters.push(typed[i]);
                    r.typed.push(r.typed.last().map_or(1, |t| t + 1));
                }
            };
            match (s.from % 2, s.to % 2, s.way.slips) {
                (0, 0, 0) => same(p..e, &mut r),
                (0, 1, _) => {
                    same(p..e, &mut r);
                    same(e + 1..e + 2, &mut r);
                }
                (1, ..) => {
                    same(p..p + 1, &mut r);
                    same(p + 2..e, &mut r);
                }
                _ => {
                    let body = Self::body(typed, p, e);
                    same(p..body.start, &mut r);
                    let slip = self.readings(&typed[body.clone()]).iter().find(|x| x.syllable == s.way.syllable)?;
                    let meant = &self.spellings[slip.meant as usize];
                    r.regular += slip.regular as usize;
                    letters.extend_from_slice(meant);
                    let place = |i: usize| if i == meant.len() { body.end } else { body.end.min(body.start + i) };
                    r.typed.extend((1..=meant.len()).map(|i| place(i) as u32));
                    letters.extend_from_slice(&typed[body.end..e]);
                    r.typed.extend(body.end as u32 + 1..=e as u32);
                }
            }
        }
        r.letters = String::from_utf8(letters).ok()?;
        Some(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whole syllables, and their first letters.
    struct Plain<'a>(&'a [&'a str]);
    impl Plain<'_> {
        /// Nodes are numbers of prefixes, in the order in which they are found.
        fn prefixes(&self) -> Vec<&[u8]> {
            let mut all: Vec<&[u8]> = vec![b""];
            for s in self.0 {
                for n in 1..=s.len() {
                    if !all.contains(&&s.as_bytes()[..n]) {
                        all.push(&s.as_bytes()[..n]);
                    }
                }
            }
            all
        }
    }
    impl Spelling for Plain<'_> {
        fn next(&self, node: u32, letter: u8) -> Option<u32> {
            let all = self.prefixes();
            let wanted = [all[node as usize], &[letter]].concat();
            all.iter().position(|p| *p == wanted).map(|i| i as u32)
        }
        fn readings(&self, node: u32, f: &mut dyn FnMut(u32, f32, bool)) {
            let p = self.prefixes()[node as usize];
            for (i, s) in self.0.iter().enumerate() {
                if s.as_bytes() == p {
                    f(i as u32, 0.0, true);
                } else if p.len() == 1 && s.as_bytes().starts_with(p) {
                    f(i as u32, -0.7, false);
                }
            }
        }
    }
    const SYLLABLES: [&str; 18] = ["bie", "dao", "dian", "hao", "jin", "lai", "lian", "me", "nao", "ni", "shang", "shen", "te", "tian", "wei", "xi", "zhi", "zhong"];
    fn code(syllables: &str) -> Vec<u32> {
        syllables.split(' ').map(|s| SYLLABLES.iter().position(|x| *x == s).unwrap() as u32).collect()
    }
    fn repaired(typed: &str, meant: &str) -> Option<Repair> {
        let slips = Slips::new(SYLLABLES.iter().enumerate().map(|(i, s)| (*s, i as u32)));
        let (typed, spelling) = (typed.as_bytes(), Plain(&SYLLABLES));
        let mut into: Vec<Vec<(u32, Way)>> = vec![Vec::new(); 2 * typed.len() + 1];
        // the last letter has not changed places with one that is not there
        for to in (1..=2 * typed.len()).filter(|t| t % 2 == 0 || t + 3 <= 2 * typed.len()) {
            for from in 0..to {
                slips.ways(typed, &[], &spelling, from, to, |w| into[to].push((from as u32, w)));
            }
        }
        slips.repair(typed, &into, &code(meant))
    }

    #[test]
    fn finds_what_was_meant() {
        // what people have typed, among it the examples of the paper
        for (typed, meant) in [
            ("wielai", "wei lai"),
            ("shenem", "shen me"),
            ("dianao", "dian nao"),
            ("zhdiao", "zhi dao"),
            ("tiebie", "te bie"),
            ("sahng", "shang"),
            ("jitnian", "jin tian"),
            ("lainxi", "lian xi"),
            ("nihoa", "ni hao"),
            ("zhogn", "zhong"),
            ("zhiddao", "zhi dao"),
        ] {
            let r = repaired(typed, meant).unwrap_or_else(|| panic!("{typed}"));
            assert_eq!(r.letters, meant.replace(' ', ""), "{typed}");
            assert_eq!(r.typed.len(), r.letters.len() + 1, "{typed}");
            assert_eq!((r.typed[0], *r.typed.last().unwrap()), (0, typed.len() as u32), "{typed}");
            assert!(r.typed.is_sorted(), "{typed}: {r:?}");
            assert!((-8.0..-3.0).contains(&r.penalty), "{typed}: {r:?}");
        }
        assert_eq!(repaired("wielai", "zhi dao"), None);
    }
    #[test]
    fn keeps_what_was_right() {
        let r = repaired("ni'hao", "ni hao").unwrap();
        assert_eq!((r.letters.as_str(), r.penalty, &r.typed[..]), ("ni'hao", 0.0, &[0, 1, 2, 3, 4, 5, 6][..]));
        // abbreviated, and separated after the syllable that went wrong
        let r = repaired("'wie'l", "wei lai").unwrap();
        assert_eq!((r.letters.as_str(), &r.typed[..]), ("'wei'l", &[0, 1, 2, 3, 4, 5, 6][..]));
        // the end of a syllable is left out more often than the beginning
        let r = repaired("dianao", "dian nao").unwrap();
        assert_eq!((r.letters.as_str(), &r.typed[..]), ("diannao", &[0, 1, 2, 3, 3, 4, 5, 6][..]));
        // nothing goes wrong across a separator
        assert_eq!(repaired("zhd'iao", "zhi dao"), None);
    }
    #[test]
    fn usual_errors_cost_less() {
        let penalty = |typed: &str, meant: &str| repaired(typed, meant).unwrap().penalty;
        // e and i belong to different hands, as n and a do; a and s do not
        assert!(exchange(b'e', b'i') > exchange(b'a', b'n') && exchange(b'a', b'n') > exchange(b'a', b's'));
        // the tongue slips more often than the finger, and either rather than far away
        assert!(penalty("shag", "shang") < penalty("shan", "shang"));
        assert!(penalty("tianm", "tian") < penalty("tiang", "tian"));
        assert_eq!(repaired("tiabn", "tian").map(|r| r.penalty), repaired("tiamn", "tian").map(|r| r.penalty));
        assert_eq!(repaired("tiaqn", "tian"), None);
    }
    #[test]
    fn everybody_has_errors_of_his_own() {
        let syllables = ["huang", "shuang", "hang", "hun", "gang", "guang"];
        let mut s = Slips::new(syllables.iter().enumerate().map(|(i, s)| (*s, i as u32)));
        let penalty = |s: &Slips, typed: &str, meant: u32| s.readings(typed.as_bytes()).iter().find(|r| r.syllable == meant).unwrap().penalty;
        let mut h = Habits::default();
        let usual = s.list.clone();
        s.adapt(&h);
        assert_eq!(s.list, usual, "nothing is known about him yet");
        let before = penalty(&s, "haung", 0);
        assert!(before < -4.0);
        // once is not nothing, and somebody who does it all the time is understood
        let mut last = before;
        for n in 1..=12 {
            assert_eq!(s.meant(b"haung", 0), Some(&b"huang"[..]));
            s.count(&mut h, b"huang");
            s.count_error(&mut h, b"haung", b"huang");
            s.adapt(&h);
            let now = penalty(&s, "haung", 0);
            assert!(now > last || now == SURE.ln(), "{n}: {last} {now}");
            last = now;
        }
        assert!(last > -1.0, "{last}");
        // it is about these letters, wherever they are, but not about others
        assert!(penalty(&s, "shaung", 1) > penalty(&s, "hang", 0) && penalty(&s, "shaung", 1) > before + 2.0);
        assert!((penalty(&s, "hagn", 2) - s.list[0].usual.ln()).abs() < 9.0 && penalty(&s, "hagn", 2) < penalty(&s, "shaung", 1) - 1.0);
        // whoever types a thousand of them right afterwards has got rid of it
        (0..1000).for_each(|_| s.count(&mut h, b"huang"));
        s.adapt(&h);
        assert!(penalty(&s, "haung", 0) < last - 2.5);
        assert!(s.list.iter().all(|s| s.penalty <= SURE.ln() && s.penalty > -20.0));
    }
    #[test]
    fn vowels_can_be_favoured() {
        let mut s = Slips::new(["huang", "gui"].iter().enumerate().map(|(i, s)| (*s, i as u32)));
        let penalty = |s: &Slips, typed: &str| s.readings(typed.as_bytes()).iter().map(|r| r.penalty).fold(f32::NEG_INFINITY, f32::max);
        let typed = ["haung", "giu", "huagn", "hung", "ugi"];
        let before = typed.map(|t| penalty(&s, t));
        s.favour_vowels(2.0);
        s.adapt(&Habits::default());
        let more: Vec<f32> = typed.iter().zip(before).map(|(t, b)| ((penalty(&s, t) - b).exp() * 10.0).round() / 10.0).collect();
        assert_eq!(more, [2.0, 2.0, 1.0, 1.0, 1.0]);
    }
    #[test]
    fn what_was_taken_back() {
        let syllables = ["huang", "zhong", "guo", "ni", "hao", "hen"];
        let s = Slips::new(syllables.iter().enumerate().map(|(i, s)| (*s, i as u32)));
        let f = |before: &str, now: &str, syllable: u32| {
            let n = syllables[syllable as usize].len();
            s.taken_back(before.as_bytes(), now.as_bytes(), n, syllable).map(|t| String::from_utf8(t).unwrap())
        };
        assert_eq!(f("haung", "huang", 0).as_deref(), Some("haung"));
        // noticed at once, or later
        assert_eq!(f("hau", "huangguo", 0).as_deref(), Some("haung"));
        assert_eq!(f("haungguo", "huangguo", 0).as_deref(), Some("haung"));
        assert_eq!(f("haungguo", "huang", 0).as_deref(), Some("haung"));
        assert_eq!(f("hyang", "huang", 0).as_deref(), Some("hyang"));
        assert_eq!(f("hy", "huang", 0).as_deref(), Some("hyang"));
        assert_eq!(f("zhonguo", "zhongguo", 1).as_deref(), Some("zhon"));
        // it is not known yet what it would have been
        assert_eq!(f("ha", "huang", 0), None);
        assert_eq!(f("zhonu", "zhongguo", 1), None);
        // that was no error
        assert_eq!(f("huang", "huangguo", 0), None);
        assert_eq!(f("hen", "hao", 4), None);
        assert_eq!(f("nihen", "nihao", 3), None);
    }
    #[test]
    fn the_clock_tells() {
        use crate::Keys;
        let slips = Slips::new(SYLLABLES.iter().enumerate().map(|(i, s)| (*s, i as u32)));
        let best = |typed: &str, shares: &[f32], syllable: &str| {
            let mut k = Keys::default();
            k.suppose(typed, shares);
            let mut best = f32::NEG_INFINITY;
            slips.ways(typed.as_bytes(), k.haste(), &Plain(&SYLLABLES), 0, 2 * typed.len(), |w| {
                if w.syllable == code(syllable)[0] {
                    best = best.max(w.penalty);
                }
            });
            best
        };
        // e came right after i
        assert!(best("wie", &[1.0, 1.0, 0.1], "wei") > best("wie", &[], "wei") + 2.0);
        assert!(best("wie", &[1.0, 0.1, 1.0], "wei") < best("wie", &[], "wei"));
        // b and n together with their neighbours; without a neighbour the time means nothing
        assert!(best("nqi", &[1.0, 0.1, 1.0], "ni").is_infinite());
        assert!(best("nmi", &[1.0, 0.1, 1.0], "ni") > best("nmi", &[1.0, 1.0, 1.0], "ni") + 2.0);
        assert_eq!(best("nia", &[1.0, 1.0, 0.1], "ni"), best("nia", &[], "ni"));
        // somebody who does not say zh takes his time
        assert_eq!(best("zong", &[1.0, 0.5, 1.0, 1.0], "zhong"), best("zong", &[], "zhong"));
        assert!(best("tan", &[1.0, 2.0, 1.0], "tian") > best("tan", &[1.0, 0.5, 1.0], "tian") + 1.0);
    }
    #[test]
    fn some_people_abbreviate() {
        let mut s = Slips::new(["zhe", "guo", "e"].iter().enumerate().map(|(i, s)| (*s, i as u32)));
        assert_eq!((s.meant(b"zh", 0), s.meant(b"g", 1), s.meant(b"e", 2)), (None, None, Some(&b"e"[..])));
        let mut h = Habits::default();
        let first = s.odd;
        assert!((-3.0..-2.0).contains(&first));
        (0..300).for_each(|_| s.count(&mut h, b"guo"));
        s.adapt(&h);
        assert_eq!(s.odd, -5.0);
        (0..100).for_each(|_| s.count_short(&mut h, b"zh"));
        s.count_short(&mut h, b"zhe");
        s.adapt(&h);
        assert!((-1.0..-0.5).contains(&s.odd), "{}", s.odd);
        // the last one is not odd, and e is all of it
        assert_eq!(s.oddness(b"zhguoeg", &[0, 1, 2, 1], &[2, 5, 6, 7]), s.odd);
        assert_eq!(s.oddness(b"g", &[1], &[1]), 0.0);
    }
    #[test]
    fn letters_of_two_syllables() {
        let syllables = ["jin", "tian"];
        let mut s = Slips::new(syllables.iter().enumerate().map(|(i, s)| (*s, i as u32)));
        let meant = s.meant_across([b"jit", b"nian"], [0, 1]).unwrap();
        assert_eq!(meant, [b"jin".to_vec(), b"tian".to_vec()]);
        assert_eq!(s.meant_across([b"jin", b"tian"], [0, 1]), None);
        let mut h = Habits::default();
        let before = s.across[place(b'n')][place(b't')];
        for _ in 0..5 {
            s.count_across(&mut h, b'n', b't', true);
        }
        s.adapt(&h);
        assert!(s.across[place(b'n')][place(b't')] > before + 2.0);
        assert!(s.across[place(b't')][place(b'n')] < before + 1.5);
    }
    #[test]
    fn neighbours_on_the_keyboard() {
        use Nearness::*;
        for (a, b, n) in [("q", "w", Beside), ("m", "n", Beside), ("a", "q", AboveOrBelow), ("a", "z", AboveOrBelow), ("g", "b", AboveOrBelow), ("p", "a", Far), ("e", "e", Far), ("q", "z", Far)] {
            assert_eq!(nearness(a.as_bytes()[0], b.as_bytes()[0]), n, "{a} {b}");
        }
    }
}
