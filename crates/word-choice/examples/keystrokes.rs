// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What the time between two keys tells about errors. Reads the files of "Observations on Typing from 136 Million
//! Keystrokes" (Dhakal et al., CHI 2018; https://userinterfaces.aalto.fi/136Mkeystrokes/) from its input, one after the other:
//!   unzip -p Keystrokes.zip 'Keystrokes/files/1*' | keystrokes > counts.1; keystrokes merge counts.*
//! People have copied English sentences. What was on the screen before each BackSpace, and at the end, is compared with the
//! sentence; every error is counted once, whether it was corrected or not. Intervals are given as shares of the median
//! interval between two letters of the same person.
//!   ... | keystrokes again counts.* > again.1; keystrokes same again.*
//! How much more often somebody makes an error again: what he does in one half of his sentences, given the other half.
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, stdin};

const EDGES: [f32; 15] = [0.05, 0.1, 0.15, 0.2, 0.3, 0.4, 0.5, 0.65, 0.8, 1.0, 1.25, 1.6, 2.2, 3.5, 6.0];
fn bin(share: f32) -> usize {
    EDGES.iter().take_while(|e| share >= **e).count()
}
#[derive(Clone, Copy)]
struct Key {
    id: u32,
    at: i64,
    letter: u8,
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Edit {
    Same,
    Other,
    Extra,
    Omitted,
    Swapped,
}
/// How `typed` came from the beginning of `text`: edits with the place in `typed`, and in `text`.
fn align(typed: &[u8], text: &[u8]) -> Option<Vec<(Edit, usize, usize)>> {
    let (n, m) = (typed.len(), text.len().min(typed.len() + 4));
    let w = m + 1;
    let mut d = vec![0u16; (n + 1) * w];
    (0..=m).for_each(|j| d[j] = j as u16);
    let swapped = |i: usize, j: usize| {
        i > 1 && j > 1 && typed[i - 1] == text[j - 2] && typed[i - 2] == text[j - 1] && typed[i - 1] != typed[i - 2]
    };
    for i in 1..=n {
        d[i * w] = i as u16;
        for j in 1..=m {
            let mut best = d[(i - 1) * w + j - 1] + (typed[i - 1] != text[j - 1]) as u16;
            best = best.min(d[(i - 1) * w + j] + 1).min(d[i * w + j - 1] + 1);
            if swapped(i, j) {
                best = best.min(d[(i - 2) * w + j - 2] + 1);
            }
            d[i * w + j] = best;
        }
    }
    let mut j = (0..=m).min_by_key(|&j| (d[n * w + j], (j as i64 - n as i64).abs()))?;
    // something else was typed
    if d[n * w + j] as usize * 5 > n + 5 {
        return None;
    }
    let mut out = Vec::new();
    let mut i = n;
    while i > 0 || j > 0 {
        let here = d[i * w + j];
        if i > 0 && j > 0 && typed[i - 1] == text[j - 1] && here == d[(i - 1) * w + j - 1] {
            (i, j) = (i - 1, j - 1);
            out.push((Edit::Same, i, j));
        } else if swapped(i, j) && here == d[(i - 2) * w + j - 2] + 1 {
            (i, j) = (i - 2, j - 2);
            out.push((Edit::Swapped, i, j));
        } else if i > 0 && j > 0 && here == d[(i - 1) * w + j - 1] + 1 {
            (i, j) = (i - 1, j - 1);
            out.push((Edit::Other, i, j));
        } else if i > 0 && here == d[(i - 1) * w + j] + 1 {
            i -= 1;
            out.push((Edit::Extra, i, j));
        } else {
            j -= 1;
            out.push((Edit::Omitted, i, j));
        }
    }
    out.reverse();
    Some(out)
}
fn is_left(l: u8) -> bool {
    b"qwertasdfgzxcvb".contains(&l)
}

type Counts = HashMap<String, u64>;
type Section = (String, Vec<(i64, String)>);

/// What one person has typed for one sentence, and what is found in it.
#[derive(Default)]
struct Found {
    events: Vec<(&'static str, i64, String)>,
    intervals: Vec<i64>,
    /// Kind, letters, and place in the sentence.
    wrong: Vec<(usize, String, usize)>,
}
/// What an error is counted by: swapped letters by the pair, one too many by the letter before it, others by what was
/// meant, and those left out by the pair as well.
const KINDS: [&str; 4] = ["swapped", "extra", "other", "omitted"];
fn chance(kind: usize, letters: &str) -> &str {
    match kind {
        0 | 3 => letters,
        _ => &letters[..1],
    }
}
/// How often each error could have happened, and did, in one half of what somebody has typed.
#[derive(Default)]
struct Half {
    chances: HashMap<(usize, String), f64>,
    wrong: HashMap<(usize, String), f64>,
    words: HashMap<String, f64>,
    in_words: HashMap<(String, usize, String, usize), f64>,
}
/// Rates of all people: errors of each kind and letters for each chance.
type Rates = HashMap<(usize, String), f64>;
fn halves(sections: &[Section]) -> [Half; 2] {
    let mut out = [Half::default(), Half::default()];
    for (n, (sentence, keys)) in sections.iter().enumerate() {
        let h = &mut out[n % 2];
        let mut keys = keys.clone();
        keys.sort_by_key(|k| k.0);
        let mut screen: Vec<Key> = Vec::new();
        let (mut seen, mut found) = (HashSet::new(), Found::default());
        for (n, (at, l)) in keys.iter().enumerate() {
            if l == "BKSP" {
                look(&screen, sentence.as_bytes(), &mut seen, &mut found);
                screen.pop();
            } else if l.len() == 1 {
                screen.push(Key { id: n as u32, at: *at, letter: l.as_bytes()[0] });
            }
        }
        look(&screen, sentence.as_bytes(), &mut seen, &mut found);
        for (kind, _, l) in found.events.iter().filter(|e| e.0 == "right") {
            debug_assert_eq!(*kind, "right");
            for key in [(0, l.clone()), (3, l.clone()), (1, l[..1].to_string()), (2, l[1..].to_string())] {
                *h.chances.entry(key).or_default() += 1.0;
            }
        }
        let b = sentence.as_bytes();
        b.split(|l| !l.is_ascii_lowercase()).filter(|w| w.len() > 1).for_each(|w| *h.words.entry(String::from_utf8_lossy(w).into()).or_default() += 1.0);
        for (kind, letters, at) in found.wrong {
            let from = b[..at].iter().rposition(|l| !l.is_ascii_lowercase()).map_or(0, |i| i + 1);
            let to = b[at..].iter().position(|l| !l.is_ascii_lowercase()).map_or(b.len(), |i| at + i);
            *h.chances.entry((kind, chance(kind, &letters).to_string())).or_default() += 1.0;
            if from < to {
                *h.in_words.entry((String::from_utf8_lossy(&b[from..to]).into(), kind, letters.clone(), at - from)).or_default() += 1.0;
            }
            *h.wrong.entry((kind, letters)).or_default() += 1.0;
        }
    }
    out
}
/// Sums for `same`: by level, kind and how often it had happened in the first half: errors in the second half, how many
/// were to be expected there, and in the first half, and how many cases that were.
type Sums = HashMap<(usize, usize, usize), [f64; 4]>;
/// Of what is expected, so much is as good as one more error that has been seen.
const FIRM: [f64; 2] = [3.0, 0.3];
fn again(sections: &[Section], rates: &Rates, sums: &mut Sums) {
    let h = halves(sections);
    for (a, b) in [(&h[0], &h[1]), (&h[1], &h[0])] {
        let expected = |h: &Half, kind: usize, l: &str| h.chances.get(&(kind, chance(kind, l).to_string())).map_or(0.0, |n| n * rates.get(&(kind, l.to_string())).copied().unwrap_or(0.0));
        for kind in 0..4 {
            let all: Vec<&String> = rates.keys().filter(|k| k.0 == kind).map(|k| &k.1).collect();
            let sum = |h: &Half| all.iter().map(|l| expected(h, kind, l)).sum::<f64>();
            let of = |h: &Half| h.wrong.iter().filter(|w| w.0.0 == kind).map(|w| w.1).sum::<f64>();
            let (e, c) = ([sum(a), sum(b)], [of(a), of(b)]);
            if e[0] < 0.2 {
                continue;
            }
            let mut add = |level: usize, seen: f64, more: [f64; 3]| {
                let s = sums.entry((level, kind, (seen as usize).min(4))).or_default();
                (0..3).for_each(|i| s[i] += more[i]);
                s[3] += 1.0;
            };
            add(0, c[0], [c[1], e[1], e[0]]);
            let usual = (c[0] + FIRM[0]) / (e[0] + FIRM[0]);
            for l in &all {
                let (x, y) = (expected(a, kind, l) * usual, expected(b, kind, l) * usual);
                let key = (kind, l.to_string());
                let seen = a.wrong.get(&key).copied().unwrap_or(0.0);
                if x > 0.0 && y > 0.0 {
                    add(1, seen, [b.wrong.get(&key).copied().unwrap_or(0.0), y, x]);
                }
            }
            // the same error in the same word, which is typed in both halves
            for (w, n) in a.in_words.iter().filter(|w| w.0.1 == kind) {
                let (Some(&here), Some(&there)) = (a.words.get(&w.0), b.words.get(&w.0)) else { continue };
                let rate = rates.get(&(kind, w.2.clone())).copied().unwrap_or(0.0) * usual;
                let seen = a.wrong.get(&(kind, w.2.clone())).copied().unwrap_or(0.0);
                let same = (seen + FIRM[1]) / (expected(a, kind, &w.2) * usual + FIRM[1]);
                let c = b.in_words.get(w).copied().unwrap_or(0.0);
                add(2, *n, [c, there * rate * same, here * rate * same]);
            }
        }
    }
}
/// How firmly people keep to what is usual: so many errors, expected and seen, do they begin with. If somebody has made
/// `c` errors where `e` were expected, he will make (c + firm) / (e + firm) times as many as usual.
fn same(files: &[String]) {
    let mut sums = Sums::new();
    for f in files {
        for l in std::fs::read_to_string(f).unwrap().lines() {
            let f: Vec<f64> = l.split('\t').map(|x| x.parse().unwrap()).collect();
            let s = sums.entry((f[0] as usize, f[1] as usize, f[2] as usize)).or_default();
            (0..4).for_each(|i| s[i] += f[3 + i]);
        }
    }
    let mut all: Vec<_> = sums.into_iter().collect();
    all.sort_by_key(|a| a.0);
    for ((level, kind, seen), [c, e, before, n]) in all {
        let (ratio, before) = (c / e, before / n);
        // ratio = (seen + firm) / (before + firm)
        let firm = (seen as f64 - ratio * before) / (ratio - 1.0);
        println!("{} {}: seen {seen}{} where {before:.3} were expected, {n} cases: {ratio:.2} times as many as usual afterwards ({c}); firm {firm:.2}", ["kind", "letters", "word"][level], KINDS[kind], if seen == 4 { "+" } else { "" });
    }
}
fn rates(files: &[String]) -> Rates {
    let mut sums: HashMap<(usize, String), (f64, f64)> = HashMap::new();
    let mut chances: HashMap<(usize, String), f64> = HashMap::new();
    for f in files {
        for l in std::fs::read_to_string(f).unwrap().lines() {
            let f: Vec<&str> = l.split('\t').collect();
            let Some(kind) = f[0].strip_prefix("wrong-").and_then(|k| KINDS.iter().position(|x| *x == k)) else {
                if let Some(kind) = f[0].strip_prefix("chance-").and_then(|k| KINDS.iter().position(|x| *x == k)) {
                    *chances.entry((kind, f[1].to_string())).or_default() += f[4].parse::<f64>().unwrap();
                }
                continue;
            };
            sums.entry((kind, f[1].to_string())).or_default().0 += f[4].parse::<f64>().unwrap();
        }
    }
    let of = |k: &(usize, String)| chances.get(&(k.0, chance(k.0, &k.1).to_string())).copied().unwrap_or(0.0);
    sums.into_iter().filter(|(k, s)| s.0 >= 20.0 && of(k) > 1000.0).map(|(k, s)| { let p = s.0 / of(&k); (k, p) }).collect()
}
fn look(screen: &[Key], text: &[u8], seen: &mut HashSet<u32>, found: &mut Found) {
    let typed: Vec<u8> = screen.iter().map(|k| k.letter).collect();
    if typed.len() < 3 {
        return;
    }
    let Some(edits) = align(&typed, text) else { return };
    let gap = |i: usize| screen[i].at - screen[i - 1].at;
    let letter = |i: usize| screen.get(i).is_some_and(|k| k.letter.is_ascii_lowercase());
    let two = |a: u8, b: u8| String::from_utf8(vec![a, b]).unwrap();
    const WRONG: u32 = 1 << 31;
    for (n, &(e, i, j)) in edits.iter().enumerate() {
        // at the very end it is not known yet what it will be
        if i + 1 >= screen.len() && e != Edit::Same {
            continue;
        }
        if i == 0 || !letter(i) || !letter(i - 1) {
            continue;
        }
        let id = screen[i].id;
        match e {
            Edit::Same => {
                if edits[n - 1].0 == Edit::Same && seen.insert(id) {
                    found.events.push(("right", gap(i), two(screen[i - 1].letter, screen[i].letter)));
                    found.intervals.push(gap(i));
                }
                continue;
            }
            Edit::Swapped if letter(i + 1) && seen.insert(id | WRONG) => {
                found.events.push(("swapped", gap(i + 1), two(text[j], text[j + 1])));
                found.wrong.push((0, two(text[j], text[j + 1]), j));
                found.events.push(("before-swapped", gap(i), String::new()));
            }
            Edit::Extra if letter(i + 1) && seen.insert(id | WRONG) => {
                let kind = if screen[i].letter == screen[i - 1].letter { "twice" } else { "extra" };
                found.wrong.push((1, two(screen[i - 1].letter, screen[i].letter), j));
                found.events.push((kind, gap(i).min(gap(i + 1)), String::new()));
            }
            Edit::Other if letter(i + 1) && text[j].is_ascii_lowercase() && seen.insert(id | WRONG) => {
                found.events.push(("other", gap(i), String::new()));
                found.wrong.push((2, two(text[j], screen[i].letter), j));
            }
            Edit::Omitted if text[j].is_ascii_lowercase() && seen.insert(id | WRONG) => {
                found.events.push(("omitted", gap(i), String::new()));
                found.wrong.push((3, two(screen[i - 1].letter, text[j]), j));
            }
            _ => continue,
        }
        // these letters are not right ones, whatever happens later
        seen.insert(id);
        if e != Edit::Omitted {
            seen.insert(screen[i + 1].id);
        }
    }
}
fn person(sections: &[Section], counts: &mut Counts) {
    let mut found = Found::default();
    for (sentence, keys) in sections {
        let mut keys = keys.clone();
        keys.sort_by_key(|k| k.0);
        let mut screen: Vec<Key> = Vec::new();
        let mut seen: HashSet<u32> = HashSet::new();
        for (n, (at, l)) in keys.iter().enumerate() {
            if l == "BKSP" {
                look(&screen, sentence.as_bytes(), &mut seen, &mut found);
                screen.pop();
            } else if l.len() == 1 {
                screen.push(Key { id: n as u32, at: *at, letter: l.as_bytes()[0] });
            }
        }
        look(&screen, sentence.as_bytes(), &mut seen, &mut found);
    }
    if found.intervals.len() < 150 {
        return;
    }
    found.intervals.sort_unstable();
    let usual = found.intervals[found.intervals.len() / 2].max(20);
    let speed = match usual {
        ..=110 => "a-fast",
        111..=150 => "b-quick",
        151..=210 => "c-medium",
        _ => "d-slow",
    };
    *counts.entry(format!("people\t{speed}\t-\t0")).or_default() += 1;
    for h in halves(sections) {
        h.chances.iter().for_each(|((k, l), n)| *counts.entry(format!("chance-{}\t{l}\t-\t0", KINDS[*k])).or_default() += *n as u64);
        h.wrong.iter().for_each(|((k, l), n)| *counts.entry(format!("wrong-{}\t{l}\t-\t0", KINDS[*k])).or_default() += *n as u64);
    }
    for (kind, gap, letters) in found.events {
        let l = letters.as_bytes();
        let hands = if l.len() < 2 { "-" } else if is_left(l[0]) != is_left(l[1]) { "two" } else { "one" };
        *counts.entry(format!("{kind}\t{speed}\t{hands}\t{}", bin(gap as f32 / usual as f32))).or_default() += 1;
        if l.len() == 2 {
            *counts.entry(format!("pair-{kind}\t{letters}\t{hands}\t0")).or_default() += 1;
            *counts.entry(format!("bins-{kind}\t{letters}\t{hands}\t{}", bin(gap as f32 / usual as f32))).or_default() += 1;
        }
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.first().is_some_and(|a| a == "merge") {
        return merge(&a[1..]);
    }
    if a.first().is_some_and(|a| a == "same") {
        return same(&a[1..]);
    }
    let known = a.first().filter(|a| *a == "again").map(|_| rates(&a[1..]));
    let mut sums = Sums::new();
    let mut counts = Counts::new();
    let mut input = BufReader::with_capacity(1 << 20, stdin().lock());
    let (mut line, mut who, mut section) = (Vec::new(), Vec::new(), Vec::new());
    let mut sections: Vec<Section> = Vec::new();
    loop {
        line.clear();
        if input.read_until(b'\n', &mut line).unwrap() == 0 {
            break;
        }
        let text = String::from_utf8_lossy(&line);
        let f: Vec<&str> = text.trim_end_matches(['\r', '\n']).split('\t').collect();
        if f.len() < 8 || f[0] == "PARTICIPANT_ID" {
            continue;
        }
        if f[0].as_bytes() != &who[..] {
            match &known {
                Some(r) => again(&sections, r, &mut sums),
                None => person(&sections, &mut counts),
            }
            sections.clear();
            section.clear();
            who = f[0].as_bytes().to_vec();
        }
        if f[1].as_bytes() != &section[..] {
            section = f[1].as_bytes().to_vec();
            sections.push((f[2].to_string(), Vec::new()));
        }
        let Ok(at) = f[5].parse::<f64>() else { continue };
        let letter = if f[7].is_empty() { " " } else { f[7] };
        sections.last_mut().unwrap().1.push((at as i64, letter.to_string()));
    }
    if let Some(r) = &known {
        again(&sections, r, &mut sums);
        for ((level, kind, seen), s) in sums {
            println!("{level}\t{kind}\t{seen}\t{}\t{}\t{}\t{}", s[0], s[1], s[2], s[3]);
        }
        return;
    }
    person(&sections, &mut counts);
    let mut all: Vec<_> = counts.into_iter().collect();
    all.sort();
    all.iter().for_each(|(k, n)| println!("{k}\t{n}"));
}

fn merge(files: &[String]) {
    let mut c: HashMap<(String, String, String, usize), f64> = HashMap::new();
    for f in files {
        for l in std::fs::read_to_string(f).unwrap().lines() {
            let f: Vec<&str> = l.split('\t').collect();
            *c.entry((f[0].into(), f[1].into(), f[2].into(), f[3].parse().unwrap())).or_default() += f[4].parse::<f64>().unwrap();
        }
    }
    let get = |kind: &str, speed: &str, hands: &[&str], b: usize| -> f64 {
        hands.iter().map(|h| c.get(&(kind.into(), speed.into(), h.to_string(), b)).copied().unwrap_or(0.0)).sum()
    };
    let bins = EDGES.len() + 1;
    let speeds = ["a-fast", "b-quick", "c-medium", "d-slow"];
    println!("people: {}", speeds.map(|s| format!("{s} {}", get("people", s, &["-"], 0))).join(", "));
    println!("shares of the usual interval, from: 0 {}", EDGES.map(|e| e.to_string()).join(" "));
    let any = ["one", "two", "-"];
    for s in speeds {
        let right: Vec<f64> = (0..bins).map(|b| get("right", s, &any, b)).collect();
        let all: f64 = right.iter().sum();
        println!("== {s}: {all} right pairs; {}", right.iter().map(|r| format!("{:.2}%", 100.0 * r / all)).collect::<Vec<_>>().join(" "));
        let kinds = [("swapped", &any[..]), ("swapped", &["one"]), ("swapped", &["two"]), ("before-swapped", &any), ("extra", &any), ("twice", &any), ("other", &any), ("omitted", &any)];
        for (kind, hands) in kinds {
            let base: Vec<f64> = if hands.len() == 1 { (0..bins).map(|b| get("right", s, hands, b)).collect() } else { right.clone() };
            let of_base: f64 = base.iter().sum();
            let x: Vec<f64> = (0..bins).map(|b| get(kind, s, hands, b)).collect();
            let sum: f64 = x.iter().sum();
            let ratio = |b: usize| ((x[b] + 1.0) / (sum + bins as f64)) / ((base[b] + 1.0) / (of_base + bins as f64));
            let ratios: Vec<String> = (0..bins).map(|b| format!("{:.2}", ratio(b))).collect();
            println!("  {kind} {}: {sum} = {:.3}% of pairs; times as often as usual: {}", hands.join("/"), 100.0 * sum / of_base, ratios.join(" "));
        }
    }
    // which pairs change places most
    let of = |k: &str, p: &str, h: &str| c.get(&(k.to_string(), p.to_string(), h.to_string(), 0)).copied().unwrap_or(0.0);
    let mut pairs: Vec<(String, String, f64, f64)> =
        c.iter().filter(|(k, _)| k.0 == "pair-right").map(|(k, n)| (k.1.clone(), k.2.clone(), *n, of("pair-swapped", &k.1, &k.2))).collect();
    for hands in [&["one", "two"][..], &["one"], &["two"]] {
        let (r, s) = pairs.iter().filter(|p| hands.contains(&&p.1[..])).fold((0.0, 0.0), |(r, s), p| (r + p.2, s + p.3));
        println!("changed places, {} hand(s): {s} of {}, {:.4}%", hands.join("/"), r + s, 100.0 * s / (r + s));
    }
    pairs.retain(|p| p.2 + p.3 > 20_000.0);
    pairs.sort_by(|a, b| (b.3 / b.2).total_cmp(&(a.3 / a.2)));
    let show = |p: &(String, String, f64, f64)| format!("{} {:.2}%", p.0, 100.0 * p.3 / (p.2 + p.3));
    println!("most often: {}", pairs.iter().take(40).map(show).collect::<Vec<_>>().join(", "));
    let vowels: Vec<String> = pairs.iter().filter(|p| p.0.bytes().all(|b| b"aeiou".contains(&b))).map(show).collect();
    println!("pairs of vowels: {}", vowels.join(", "));
}
