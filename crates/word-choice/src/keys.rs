// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! When each letter was typed, and what was there before letters were taken back.
//!
//! Fingers that are too fast leave a trace: of two letters that have changed places, the second one often comes in a tenth of
//! the usual time, and so does a key that was hit together with the one beside it. How often that is so, and how often
//! right letters come as fast, was counted in 136 million keystrokes of 168 000 people (Dhakal et al., "Observations on
//! Typing from 136 Million Keystrokes", CHI 2018) with `examples/keystrokes.rs`.
use std::time::{Duration, Instant};

/// How a letter goes wrong.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Omitted,
    Extra,
    Other,
    Swapped,
}
pub(crate) const KINDS: usize = 4;

/// What the time before a letter says about errors, for each kind of them: the logarithm of how much more often that is so
/// if something went wrong.
pub type Haste = [f32; KINDS];

/// Times as shares of what is usual for this user, and how much more often they are seen with errors. The last one is for
/// all that take longer.
const SHARES: [f32; 14] = [0.1, 0.15, 0.2, 0.3, 0.4, 0.5, 0.65, 0.8, 1.0, 1.25, 1.6, 2.2, 3.5, 6.0];
const TIMES: [[f32; SHARES.len() + 1]; KINDS] = [
    // nobody waits for a letter that he does not miss: without those that took longer than anything
    [1.0, 0.97, 0.45, 0.28, 0.25, 0.28, 0.32, 0.39, 0.55, 0.81, 1.33, 2.3, 2.9, 2.9, 2.9],
    [60.0, 84.0, 33.0, 9.2, 3.2, 1.9, 1.4, 1.2, 1.0, 0.78, 0.61, 0.5, 0.37, 0.23, 0.18],
    [5.0, 5.0, 2.1, 0.88, 0.59, 0.55, 0.56, 0.63, 0.76, 0.95, 1.2, 1.55, 1.9, 1.85, 2.0],
    [12.0, 40.0, 27.0, 11.0, 4.0, 2.0, 1.2, 0.93, 0.82, 0.75, 0.75, 0.89, 1.0, 0.82, 0.5],
];
/// Letters that come fast one after the other when everything is right, too, and how much more often than others.
const ROLLS: [(&[u8; 2], f32); 9] =
    [(b"ha", 3.7), (b"he", 2.9), (b"ng", 2.1), (b"wo", 2.0), (b"me", 1.7), (b"ti", 1.7), (b"ma", 1.5), (b"er", 1.2), (b"sh", 1.3)];
const FAST: f32 = 0.4;

/// Milliseconds between two letters until it is known how fast somebody types.
const USUAL: f32 = 160.0;
/// Two keys in less than that either were hit together, or have waited until the program had time for them.
const TOGETHER: f32 = 8.0;
/// Letters that were taken back longer ago than that have nothing to do with what is there now.
const RECENT: Duration = Duration::from_secs(10);
const PEAKS: usize = 8;

/// Letters that were there when somebody began to take some of them back.
#[derive(Clone, Debug)]
pub struct Before {
    pub letters: Vec<u8>,
    times: Vec<Option<Instant>>,
    at: Instant,
}
impl Before {
    /// Milliseconds before each letter from one to another one, as far as they were there.
    pub fn gaps(&self, letters: std::ops::Range<usize>) -> Vec<Option<u32>> {
        gaps(&self.times, letters)
    }
}
fn gap(times: &[Option<Instant>], i: usize) -> Option<Duration> {
    let (a, b) = (*times.get(i.checked_sub(1)?)?, *times.get(i)?);
    Some(b?.saturating_duration_since(a?))
}
fn gaps(times: &[Option<Instant>], letters: std::ops::Range<usize>) -> Vec<Option<u32>> {
    letters.take_while(|&i| i < times.len()).map(|i| gap(times, i).map(|d| d.as_millis().min(u32::MAX as u128) as u32)).collect()
}

/// The letters of the input as they come.
#[derive(Debug)]
pub struct Keys {
    letters: Vec<u8>,
    times: Vec<Option<Instant>>,
    haste: Vec<Haste>,
    before: Vec<Before>,
    /// The last change was one more letter.
    grows: bool,
    /// The usual time between two letters, and how many have told so.
    usual: f32,
    told: u32,
    /// How much the time between two letters counts; 0 if it is not to be looked at.
    pub weight: f32,
}
impl Default for Keys {
    fn default() -> Keys {
        Keys { letters: Vec::new(), times: Vec::new(), haste: Vec::new(), before: Vec::new(), grows: false, usual: USUAL, told: 0, weight: 1.0 }
    }
}
impl Keys {
    /// To be called for each key, with the whole input.
    pub fn follow(&mut self, input: &str, now: Instant) {
        let input = input.as_bytes();
        let same = self.letters.iter().zip(input).take_while(|(a, b)| a == b).count();
        if same < self.letters.len() {
            if self.grows {
                if self.before.len() >= PEAKS {
                    self.before.remove(0);
                }
                self.before.push(Before { letters: self.letters.clone(), times: self.times.clone(), at: now });
            }
            self.grows = false;
            self.letters.truncate(same);
            self.times.truncate(same);
            self.haste.truncate(same);
        }
        let more = &input[same..];
        for &l in more {
            // several at once were not typed
            self.push(l, (more.len() == 1).then_some(now));
        }
        self.grows |= !more.is_empty();
    }
    fn push(&mut self, letter: u8, time: Option<Instant>) {
        let before = self.letters.last().copied();
        self.letters.push(letter);
        self.times.push(time);
        let n = self.letters.len();
        let ms = |d: Duration| d.as_secs_f32() * 1e3;
        let mut haste = Haste::default();
        if let Some(before) = before.filter(|b| b.is_ascii_lowercase() && letter.is_ascii_lowercase())
            && let Some(gap) = gap(&self.times, n - 1).map(ms)
        {
            let usual = self.usual;
            let calm = gap_before(&self.times, n - 1).map(ms).is_some_and(|g| (0.3 * usual..2.0 * usual).contains(&g));
            if gap >= TOGETHER || calm {
                haste = self.hint([before, letter], gap / usual);
            }
            if (20.0..1000.0).contains(&gap) {
                // goes to the median, fast at first
                self.told += 1;
                let step = (1.0 / self.told as f32).clamp(0.02, 0.2);
                self.usual = (usual * if gap > usual { 1.0 + step } else { 1.0 / (1.0 + step) }).clamp(40.0, 600.0);
            }
        }
        self.haste.push(haste);
    }
    /// For each letter of the input.
    pub fn haste(&self) -> &[Haste] {
        &self.haste
    }
    /// Instead of what the clock says: the times before the letters that are there, as shares of the usual one.
    pub fn suppose(&mut self, input: &str, shares: &[f32]) {
        self.letters = input.as_bytes().to_vec();
        self.times = vec![None; input.len()];
        let pair = |i: usize| input.as_bytes()[i - 1..=i].try_into().unwrap_or_default();
        self.haste = (0..input.len()).map(|i| shares.get(i).filter(|_| i > 0).map_or(Haste::default(), |&s| self.hint(pair(i), s))).collect();
    }
    /// What it means that so little, or so much, time has passed between two letters.
    fn hint(&self, letters: [u8; 2], share: f32) -> Haste {
        let i = SHARES.iter().take_while(|s| share >= **s).count();
        let roll = if share < FAST { ROLLS.iter().find(|r| *r.0 == letters).map_or(1.0, |r| r.1) } else { 1.0 };
        TIMES.map(|t| (t[i] / roll).ln() * self.weight)
    }
    /// Milliseconds before each of these letters.
    pub fn gaps(&self, letters: std::ops::Range<usize>) -> Vec<Option<u32>> {
        gaps(&self.times, letters)
    }
    /// What was there when letters have been taken back lately.
    pub fn before(&self, now: Instant) -> impl Iterator<Item = &Before> {
        self.before.iter().filter(move |b| now.saturating_duration_since(b.at) < RECENT)
    }
    /// The input is done with.
    pub fn finish(&mut self) {
        self.letters.clear();
        self.times.clear();
        self.haste.clear();
        self.before.clear();
        self.grows = false;
    }
}
fn gap_before(times: &[Option<Instant>], i: usize) -> Option<Duration> {
    gap(times, i.checked_sub(1)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Types letters with the time in milliseconds before each of them; '<' is BackSpace.
    fn typed(keys: &mut Keys, input: &mut String, at: &mut Instant, what: &[(char, u64)]) {
        for &(l, ms) in what {
            *at += Duration::from_millis(ms);
            match l {
                '<' => _ = input.pop(),
                l => input.push(l),
            }
            if !input.is_empty() {
                keys.follow(input, *at);
            }
        }
    }
    fn at(keys: &Keys, i: usize, kind: Kind) -> f32 {
        keys.haste()[i][kind as usize]
    }

    #[test]
    fn fast_fingers() {
        let (mut k, mut input, mut now) = (Keys::default(), String::new(), Instant::now());
        // somebody who needs 100 ms
        for _ in 0..40 {
            typed(&mut k, &mut input, &mut now, &[('w', 100), ('e', 90), ('i', 110)]);
            input.clear();
            k.finish();
        }
        assert!((85.0..115.0).contains(&k.usual), "{}", k.usual);
        typed(&mut k, &mut input, &mut now, &[('h', 500), ('a', 100), ('u', 15), ('n', 100), ('g', 250)]);
        assert_eq!(k.haste().len(), 5);
        assert_eq!(k.haste()[0], [0.0; 4]);
        assert!(at(&k, 2, Kind::Swapped) > 3.0 && at(&k, 1, Kind::Swapped) < 0.0);
        assert!(at(&k, 2, Kind::Omitted) < 0.1 && at(&k, 4, Kind::Omitted) > 0.8);
        assert_eq!(k.gaps(0..9), [None, Some(100), Some(15), Some(100), Some(250)]);
    }
    #[test]
    fn keys_that_had_to_wait() {
        let (mut k, mut input, mut now) = (Keys::default(), String::new(), Instant::now());
        // the program was busy: they come all together
        typed(&mut k, &mut input, &mut now, &[('w', 0), ('o', 900), ('m', 2), ('e', 2), ('n', 3)]);
        assert!(k.haste()[2..].iter().all(|h| *h == [0.0; 4]), "{:?}", k.haste());
        // but two keys were really hit at once here
        k.finish();
        input.clear();
        typed(&mut k, &mut input, &mut now, &[('w', 900), ('o', 150), ('m', 150), ('n', 2), ('e', 150)]);
        assert!(at(&k, 3, Kind::Extra) > 3.0);
        // a machine types: nothing can be said, and nothing is learned from it
        let usual = k.usual;
        k.finish();
        k.follow("womenqu", now);
        assert!(k.haste().iter().all(|h| *h == [0.0; 4]));
        assert_eq!(k.usual, usual);
    }
    #[test]
    fn what_was_taken_back() {
        let (mut k, mut input, mut now) = (Keys::default(), String::new(), Instant::now());
        let show = |k: &Keys, now: Instant| k.before(now).map(|b| String::from_utf8_lossy(&b.letters).to_string()).collect::<Vec<_>>();
        typed(&mut k, &mut input, &mut now, &[('h', 100), ('a', 100), ('u', 20), ('<', 200), ('<', 100), ('u', 100), ('a', 100), ('m', 100), ('<', 100), ('n', 90)]);
        assert_eq!(show(&k, now), ["hau", "huam"]);
        assert_eq!(k.before(now).next().unwrap().gaps(0..5), [None, Some(100), Some(20)]);
        // all of it, and typed again
        typed(&mut k, &mut input, &mut now, &[('<', 100), ('<', 100), ('<', 100), ('<', 100), ('n', 100), ('i', 100)]);
        assert_eq!(show(&k, now), ["hau", "huam", "huan"]);
        assert_eq!(show(&k, now + RECENT), Vec::<String>::new());
        k.finish();
        assert_eq!(show(&k, now), Vec::<String>::new());
        assert!(k.haste().is_empty());
    }
    #[test]
    fn right_letters_say_nothing_on_the_average() {
        // how often each time is seen when everything is right: from the same count
        let right = [0.014, 0.02, 0.074, 0.47, 1.256, 2.807, 9.543, 14.631, 20.184, 20.357, 13.95, 7.637, 4.077, 2.63, 2.35];
        for (kind, t) in TIMES.iter().enumerate() {
            let sum: f32 = t.iter().zip(right).map(|(t, r)| t * r / 100.0).sum();
            assert!((0.9..1.1).contains(&sum), "{kind}: {sum}");
        }
    }
}
