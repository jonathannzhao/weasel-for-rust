// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The search for what was meant, with a small model.
use word_choice::*;

mod common;
use common::*;

/// By number, as in `common`.
const SYLLABLES: [&str; 7] = ["wo", "men", "ming", "tian", "qu", "chi", "fan"];

/// Nodes are numbers of prefixes. `short`: first letters stand for syllables as well.
struct Spelled {
    prefixes: Vec<&'static [u8]>,
    short: bool,
}
impl Spelled {
    fn new(short: bool) -> Spelled {
        let mut prefixes: Vec<&[u8]> = vec![b""];
        for s in SYLLABLES {
            for n in 1..=s.len() {
                if !prefixes.contains(&&s.as_bytes()[..n]) {
                    prefixes.push(&s.as_bytes()[..n]);
                }
            }
        }
        Spelled { prefixes, short }
    }
}
impl Spelling for &Spelled {
    fn next(&self, node: u32, letter: u8) -> Option<u32> {
        let wanted = [self.prefixes[node as usize], &[letter]].concat();
        self.prefixes.iter().position(|p| *p == wanted).map(|i| i as u32)
    }
    fn readings(&self, node: u32, f: &mut dyn FnMut(u32, f32, bool)) {
        let p = self.prefixes[node as usize];
        for (i, s) in SYLLABLES.iter().enumerate() {
            if s.as_bytes() == p {
                f(i as u32, 0.0, true);
            } else if self.short && p.len() == 1 && s.as_bytes().starts_with(p) {
                f(i as u32, -0.7, false);
            }
        }
    }
}

struct Random(u64);
impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 20) % n as u64) as usize
    }
    /// So many syllables, and so many letters that went wrong.
    fn typed(&mut self, syllables: usize, slips: usize) -> Vec<u8> {
        let mut letters: Vec<u8> = (0..syllables).flat_map(|_| SYLLABLES[self.below(7)].bytes()).collect();
        for _ in 0..slips {
            let at = self.below(letters.len());
            match self.below(4) {
                0 if letters.len() > 1 => _ = letters.remove(at),
                1 => letters.insert(at, b'a' + self.below(26) as u8),
                2 => letters[at] = b'a' + self.below(26) as u8,
                _ => {
                    let to = (at + 1) % letters.len();
                    letters.swap(at, to);
                }
            }
        }
        letters
    }
}

struct All {
    model: Pairs,
    beam: Beam,
    pieces: Pieces,
    habits: Habits,
    slips: Slips,
    spelled: Spelled,
    words: Option<Foreign>,
}
impl All {
    fn new(seed: u64, context: &str, short: bool) -> All {
        let mut model = Pairs::new(&TEXTS, seed);
        model.set_context(context);
        let (pieces, mut beam) = (pieces(), Beam::default());
        beam.set_context(&model, &pieces);
        let slips = Slips::new(SYLLABLES.iter().enumerate().map(|(i, s)| (*s, i as u32)));
        All { model, beam, pieces, habits: Habits::default(), slips, spelled: Spelled::new(short), words: None }
    }
    /// Knows words, too. Some of them are syllables as well.
    fn with_words(seed: u64, context: &str, short: bool) -> All {
        let mut all = All::new(seed, "", short);
        all.model = Pairs::new(&MORE_TEXTS, seed);
        all.model.set_context(context);
        all.beam = Beam::default();
        all.beam.set_context(&all.model, &all.pieces);
        let mut w = Foreign::new(&all.model, "men\t50\nMen\t20\nfan\t9\nTim\t30\nchi\t8\nwow\t5\n去K\t3\tquk\nx\t100\n2B\t7\nqu\t0\nwo\n", None);
        assert_eq!(w.len(), 7, "one letter, none at all, and what cannot be typed do not count");
        (0..seed % 4).for_each(|_| w.say(&all.model, "Tim", "tim"));
        all.words = Some(w);
        all
    }
    fn means(&mut self) -> Means<'_, &Spelled> {
        Means { model: &mut self.model, beam: &self.beam, pieces: &self.pieces, habits: &self.habits, slips: &self.slips, haste: &[], words: self.words.as_ref(), spelling: &self.spelled, advised: false }
    }
    /// One step after another; it has to come to an end.
    fn follow(&mut self, g: &mut Guesser, letters: &[u8], bounds: Bounds, runs: usize) -> Vec<Guess> {
        let mut m = self.means();
        let steps = (0..2000).find(|_| g.follow(letters, Place::default(), &mut m, bounds, None, runs));
        assert!(steps.is_some(), "it goes on for ever");
        g.guesses(&m, f32::NEG_INFINITY, 5)
    }
    /// All ways to read these letters as Chinese with words in it, without errors: the best score for each text.
    fn all_mixed(&mut self, letters: &[u8], from: usize, state: State, score: f32, text: &str, found: &mut Vec<(String, f32)>) {
        if from == letters.len() {
            if text.bytes().any(|b| b.is_ascii_alphabetic()) {
                found.push((text.to_string(), score));
            }
            return;
        }
        let read = |m: &mut Pairs, tokens: &[u32]| {
            tokens.iter().fold(state, |s, &t| {
                m.child(s, t).unwrap_or_else(|| {
                    let mut out = Vec::new();
                    m.extend(&[(s, t)], &mut out);
                    out[0]
                })
            })
        };
        let row = self.model.log_probs(state).to_vec();
        for (t, (piece, p)) in MORE_TEXTS.iter().zip(&row).enumerate().take(TEXTS.len()) {
            let code: Vec<u32> = piece.chars().map(|c| CODES.iter().find(|x| x.0 == c.to_string()).unwrap().1).collect();
            let typed: String = code.iter().map(|&s| SYLLABLES[s as usize]).collect();
            if letters[from..].starts_with(typed.as_bytes()) {
                let state = read(&mut self.model, &[t as u32]);
                self.all_mixed(letters, from + typed.len(), state, score + p, &(text.to_string() + piece), found);
            }
        }
        // the probability of a word: how likely is anything of that kind, or its first piece, and which word is that then
        let counts = [("men", "men", 50.0), ("Men", "men", 20.0), ("fan", "fan", 9.0), ("Tim", "tim", 30.0), ("chi", "chi", 8.0), ("wow", "wow", 5.0), ("去K", "quk", 3.0)];
        let total: f32 = counts.iter().map(|c| c.2).sum();
        let first = |w: &str| {
            let mut t = Vec::new();
            self.model.encode(w, &mut t);
            t[0]
        };
        let firsts = counts.map(|c| first(c.0));
        let mass: f32 = row.iter().zip(MORE_TEXTS).filter(|(_, t)| t.bytes().all(|b| b.is_ascii_alphabetic())).map(|r| r.0.exp()).sum();
        for (i, (word, typed, n)) in counts.into_iter().enumerate() {
            if !letters[from..].starts_with(typed.as_bytes()) {
                continue;
            }
            let begin: f32 = counts.iter().zip(firsts).filter(|c| c.1 == firsts[i]).map(|c| c.0.2).sum::<f32>() / total;
            let space = if text.is_empty() || text.bytes().last().is_some_and(|b| b >= 128) { "" } else { " " };
            let mut tokens = Vec::new();
            self.model.encode(&format!("{space}{word}"), &mut tokens);
            let state = read(&mut self.model, &tokens);
            let score = score + if space == " " { TOGETHER } else { 0.0 } + (n / total).ln() + (0.5 * mass + 0.5 * row[firsts[i] as usize].exp() / begin).ln();
            self.all_mixed(letters, from + typed.len(), state, score, &format!("{text}{space}{word}"), found);
        }
    }
}
fn same_mixed(a: &[Mixed], b: &[Mixed]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.parts == b.parts && (a.score - b.score).abs() < 1e-3)
}
fn same(a: &[Guess], b: &[Guess]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.repair == b.repair && a.line.text == b.line.text && (a.line.score - b.line.score).abs() < 1e-3)
}

#[test]
fn however_it_was_typed() {
    let mut r = Random(0x1234_5678_9abc);
    let mut found = 0;
    for seed in 0..40 {
        let mut all = All::new(seed + 1, ["", "明", "我们去"][seed as usize % 3], seed % 2 == 0);
        if seed % 4 > 1 {
            let words: Vec<(u64, f32)> = TEXTS.iter().map(|t| (hash_text(t), -1.0)).collect();
            (0..6).for_each(|_| all.habits.learn(Place::default(), &words, r.below(TEXTS.len()), 1));
        }
        let mut detour = Guesser::default();
        for _ in 0..12 {
            let (n, slips) = (1 + r.below(7), r.below(3));
            let letters = r.typed(n, slips);
            let bounds = Bounds::default();
            let wanted = all.follow(&mut Guesser::default(), &letters, bounds, usize::MAX);
            found += wanted.len();
            // letter by letter, with and without a pause between them
            let mut g = Guesser::default();
            for n in 1..=letters.len() {
                all.follow(&mut g, &letters[..n], bounds, 1);
                if r.below(2) == 0 {
                    g.prepare(&mut all.means(), 1);
                }
            }
            assert!(same(&all.follow(&mut g, &letters, bounds, 1), &wanted), "{}", String::from_utf8_lossy(&letters));
            // after something else, that has been deleted
            assert!(same(&all.follow(&mut detour, &letters, bounds, usize::MAX), &wanted), "{}", String::from_utf8_lossy(&letters));
            let more = [&letters[..], &r.typed(3, 1)].concat();
            all.follow(&mut detour, &more, bounds, 1);
            assert!(same(&all.follow(&mut detour, &letters, bounds, usize::MAX), &wanted), "{}", String::from_utf8_lossy(&letters));
            // others have needed the room
            all.model.make_room(&[]);
            assert!(same(&all.follow(&mut detour, &letters, bounds, 1), &wanted), "{}", String::from_utf8_lossy(&letters));
        }
        // something else has been learned
        let letters = r.typed(4, 1);
        all.follow(&mut detour, &letters, Bounds::default(), 1);
        let words: Vec<(u64, f32)> = TEXTS.iter().map(|t| (hash_text(t), -1.0)).collect();
        all.habits.begin();
        all.habits.learn(Place::default(), &words, 3, 1);
        for _ in 0..2 {
            let wanted = all.follow(&mut Guesser::default(), &letters, Bounds::default(), usize::MAX);
            assert!(same(&all.follow(&mut detour, &letters, Bounds::default(), usize::MAX), &wanted));
            all.habits.undo();
        }
    }
    assert!(found > 150, "{found}");
}
#[test]
fn words_of_other_languages() {
    let mut r = Random(0x2468_1357_9bdf);
    let mut found = 0;
    for seed in 0..60 {
        let mut all = All::with_words(4 * seed + 4, ["", "饭", "我们天"][seed as usize % 3], false);
        all.words.as_mut().unwrap().unknown = f32::NEG_INFINITY;
        for _ in 0..10 {
            let mut letters: Vec<u8> = Vec::new();
            for _ in 0..1 + r.below(4) {
                letters.extend(["wo", "men", "ming", "tian", "qu", "chi", "fan", "tim", "wow", "quk", "men"][r.below(11)].bytes());
            }
            let bounds = Bounds { width: [100, 0, 400], gap: 80.0, behind: 80.0, ..Default::default() };
            let mut g = Guesser::default();
            all.follow(&mut g, &letters, bounds, usize::MAX);
            let got = g.mixed(&all.means(), 3);
            let mut wanted = Vec::new();
            let root = all.model.context_state();
            all.all_mixed(&letters, 0, root, 0.0, "", &mut wanted);
            wanted.sort_by(|a, b| b.1.total_cmp(&a.1));
            assert_eq!(got.is_empty(), wanted.is_empty(), "{}", String::from_utf8_lossy(&letters));
            if let (Some(a), Some(b)) = (got.first(), wanted.first()) {
                assert!((a.score - b.1).abs() < 1e-3, "{}: {} {} instead of {b:?}", String::from_utf8_lossy(&letters), a.text(), a.score);
                assert!(wanted.iter().any(|w| w.0 == a.text() && (w.1 - a.score).abs() < 1e-3));
                // each part stands for its letters
                let ends: Vec<usize> = a.parts.iter().flat_map(|p| p.ends.iter().copied()).collect();
                assert!(ends.is_sorted_by(|a, b| a < b) && ends.last() == Some(&letters.len()), "{ends:?}");
                assert!(a.parts.iter().all(|p| p.code.is_empty() || p.code.len() == p.ends.len()));
                found += 1;
            }
        }
    }
    assert!(found > 200, "{found}");
}
#[test]
fn words_however_they_were_typed() {
    let mut r = Random(0xfeed_1234_5678);
    let mut found = 0;
    for seed in 0..30 {
        let mut all = All::with_words(seed + 1, ["", "明", "我们去", "an"][seed as usize % 4], seed % 2 == 0);
        let mut detour = Guesser::default();
        for _ in 0..10 {
            let mut letters = Vec::new();
            for _ in 0..1 + r.below(5) {
                letters.extend(["wo", "men", "ming", "tian", "qu", "chi", "fan", "tim", "wow", "quk", "nem", "x"][r.below(12)].bytes());
            }
            let bounds = Bounds::default();
            let mut g = Guesser::default();
            let guesses = all.follow(&mut g, &letters, bounds, usize::MAX);
            let wanted = g.mixed(&all.means(), 5);
            found += wanted.len();
            let mut g = Guesser::default();
            for n in 1..=letters.len() {
                all.follow(&mut g, &letters[..n], bounds, 1);
                if r.below(2) == 0 {
                    g.prepare(&mut all.means(), 1);
                }
            }
            assert!(same(&all.follow(&mut g, &letters, bounds, 1), &guesses));
            assert!(same_mixed(&g.mixed(&all.means(), 5), &wanted), "{}", String::from_utf8_lossy(&letters));
            all.follow(&mut detour, &[&letters[..], b"wowtim"].concat(), bounds, 1);
            assert!(same(&all.follow(&mut detour, &letters, bounds, usize::MAX), &guesses));
            assert!(same_mixed(&detour.mixed(&all.means(), 5), &wanted), "{}", String::from_utf8_lossy(&letters));
            all.model.make_room(&[]);
            all.follow(&mut detour, &letters, bounds, 1);
            assert!(same_mixed(&detour.mixed(&all.means(), 5), &wanted), "{}", String::from_utf8_lossy(&letters));
        }
    }
    assert!(found > 200, "{found}");
}
#[test]
fn as_if_it_had_been_typed_right() {
    let mut r = Random(0x9876_5432_1fed);
    let mut found = 0;
    for seed in 0..60 {
        let mut all = All::new(seed + 100, ["", "明", "我们去"][seed as usize % 3], false);
        for _ in 0..10 {
            let n = 1 + r.below(5);
            let letters = r.typed(n, 1);
            // wide enough to find the best of all
            let bounds = Bounds { width: [200, 400, 0], gap: 60.0, behind: 60.0, ..Default::default() };
            let guesses = all.follow(&mut Guesser::default(), &letters, bounds, usize::MAX);
            assert!(guesses.is_sorted_by(|a, b| a.line.score >= b.line.score));
            for g in guesses {
                let right = g.repair.letters.as_bytes();
                let mut edges = Edges::default();
                for p in 0..right.len() {
                    let from = SYLLABLES.iter().enumerate().filter(|(_, s)| right[p..].starts_with(s.as_bytes()));
                    edges.add_position(from.map(|(i, s)| Edge { end: (p + s.len()) as u32, syllable: i as u32, penalty: 0.0 }));
                }
                let limits = Limits { width: 400, gap: 60.0, ..Default::default() };
                assert!(all.beam.search(&mut all.model, &all.pieces, None, Place::default(), &edges, right.len(), limits));
                let best = &all.beam.lines(&all.model, &all.pieces, right.len(), 1)[0];
                assert_eq!(best.text, g.line.text, "{} for {}", g.repair.letters, String::from_utf8_lossy(&letters));
                assert!((best.score + g.repair.penalty - g.line.score).abs() < 1e-3, "{best:?} {g:?}");
                found += 1;
            }
        }
    }
    assert!(found > 300, "{found}");
}
#[test]
fn long_inputs_and_little_room() {
    let mut r = Random(0x1357_9bdf_2468);
    for seed in 0..12 {
        let mut letters = r.typed(20, 0);
        letters.truncate(60);
        let n = letters.len();
        letters.swap(n - 4, n - 3);
        let mut all = All::new(seed + 7, "", true);
        let mut free = Guesser::default();
        let wanted: Vec<Vec<Guess>> = (1..=letters.len()).map(|n| all.follow(&mut free, &letters[..n], Bounds::default(), usize::MAX)).collect();
        // letter by letter, while a search for the letters as they are needs the model as well; then with less room than that
        // takes altogether
        let run = |room: usize| {
            let mut all = All::new(seed + 7, "", true);
            all.model.room = room;
            // the same search without that
            let mut alone = All::new(seed + 7, "", true);
            alone.model.room = room;
            let mut g = Guesser::default();
            let mut missed = 0;
            for n in 1..=letters.len() {
                let mut edges = Edges::default();
                for p in 0..n {
                    let from = SYLLABLES.iter().enumerate().filter(|(_, s)| letters[p..n].starts_with(s.as_bytes()));
                    edges.add_position(from.map(|(i, s)| Edge { end: (p + s.len()) as u32, syllable: i as u32, penalty: 0.0 }));
                }
                all.beam.others = g.states().collect();
                let search = |a: &mut All| {
                    let found = a.beam.search(&mut a.model, &a.pieces, None, Place::default(), &edges, n, Limits::default());
                    found.then(|| a.beam.lines(&a.model, &a.pieces, n, 3))
                };
                let (found, wanted_there) = (search(&mut all), search(&mut alone));
                assert!(wanted_there.is_none() || found == wanted_there, "{n} of {letters:?}: {found:?} {wanted_there:?}");
                let mut m = all.means();
                if g.follow(&letters[..n], Place::default(), &mut m, Bounds::default(), None, 3) {
                    assert!(same(&g.guesses(&m, f32::NEG_INFINITY, 5), &wanted[n - 1]), "{n} of {letters:?}");
                } else {
                    missed += 1;
                }
                g.prepare(&mut m, 5);
            }
            (all.model.states.len(), all.model.cleared, missed)
        };
        let (used, cleared, missed) = run(usize::MAX);
        assert_eq!((cleared, missed), (0, 0));
        let (_, cleared, missed) = run(used * 3 / 4);
        assert!(cleared > 0 && missed < 15, "{used} {cleared} {missed}");
    }
}
