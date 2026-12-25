// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The search with a small model that can be checked by trying everything.
use std::collections::HashMap;
use word_choice::*;

mod common;
use common::*;

/// One letter for each syllable; some letters can be read in two ways.
fn edges(input: &[&[u32]]) -> Edges {
    let mut e = Edges::default();
    for (i, s) in input.iter().enumerate() {
        e.add_position(s.iter().enumerate().map(|(k, &s)| Edge { end: i as u32 + 1, syllable: s, penalty: -(k as f32) }));
    }
    e
}
/// Tries every way to write the input.
#[allow(clippy::too_many_arguments)]
fn all(m: &Pairs, p: &Pieces, input: &[&[u32]], previous: u32, at: usize, text: &str, score: f32, out: &mut HashMap<String, f32>) {
    if at == input.len() {
        let e = out.entry(text.to_string()).or_insert(f32::NEG_INFINITY);
        *e = e.max(score);
        return;
    }
    for t in 0..TEXTS.len() as u32 {
        let n = TEXTS[t as usize].chars().count();
        if at + n > input.len() {
            continue;
        }
        // all codes for these positions
        let mut codes: Vec<(Vec<u32>, f32)> = vec![(vec![], 0.0)];
        for s in &input[at..at + n] {
            codes = codes.iter().flat_map(|(c, q)| s.iter().enumerate().map(move |(k, &s)| ([&c[..], &[s]].concat(), q - k as f32))).collect();
        }
        let best = codes.iter().filter_map(|(c, q)| Some(p.share(t, c)? + q)).fold(f32::NEG_INFINITY, f32::max);
        if best.is_finite() {
            all(m, p, input, t, at + n, &format!("{text}{}", TEXTS[t as usize]), score + m.rows[previous as usize][t as usize] + best, out);
        }
    }
}

#[test]
fn finds_the_best_of_all() {
    let p = pieces();
    let inputs: [&[&[u32]]; 4] = [
        &[&[0], &[1], &[2], &[3], &[4], &[5], &[6]],
        &[&[0], &[1]],
        &[&[5], &[6, 3], &[4, 2], &[3]],
        &[&[6], &[6], &[6], &[2, 0], &[3, 1]],
    ];
    let (mut same, mut lost) = (0, 0);
    for seed in 1..60 {
        let mut m = Pairs::new(&TEXTS, seed * 7919);
        let mut b = Beam::default();
        b.set_context(&m, &p);
        for input in inputs {
            let limits = Limits { width: 200, gap: 1e9, ..Default::default() };
            assert!(b.search(&mut m, &p, None, Place::default(), &edges(input), input.len(), limits));
            let lines = b.lines(&m, &p, input.len(), 1000);
            let mut every = HashMap::new();
            all(&m, &p, input, TEXTS.len() as u32, 0, "", 0.0, &mut every);
            assert_eq!(lines.len(), every.len());
            for l in &lines {
                // of the ways to spell the same beginning only the best one is followed, so a better
                // one for the whole can get lost
                assert!(l.score < every[&l.text] + 1e-3, "{l:?} {}", every[&l.text]);
                if l.score > every[&l.text] - 1e-3 { same += 1 } else { lost += 1 }
                assert_eq!(l.code.len(), l.text.chars().count());
            }
            assert!(lines.windows(2).all(|w| w[0].score >= w[1].score));
        }
    }
    assert!(lost * 10 < same, "{lost} of {same}");
}
#[test]
fn asks_the_model_once() {
    let p = pieces();
    let mut m = Pairs::new(&TEXTS, 5);
    let mut b = Beam::default();
    b.set_context(&m, &p);
    let input: [&[u32]; 7] = [&[0], &[1], &[2], &[3], &[4], &[5], &[6]];
    for n in 1..=7 {
        let before = m.asked;
        b.search(&mut m, &p, None, Place::default(), &edges(&input[..n]), n, Limits::default());
        assert!(m.asked - before <= 1);
        assert_eq!(b.runs, m.asked - before);
    }
    // after BackSpace nothing is new
    let before = m.asked;
    b.search(&mut m, &p, None, Place::default(), &edges(&input[..4]), 4, Limits::default());
    assert_eq!(m.asked, before);
}
#[test]
fn joins_the_context() {
    let p = pieces();
    let mut found = 0;
    for seed in 1..40 {
        let mut m = Pairs::new(&TEXTS, seed * 104729);
        m.set_context("我们去吃");
        let mut b = Beam::default();
        b.set_context(&m, &p);
        b.search(&mut m, &p, None, Place::after("我们去吃"), &edges(&[&[6]]), 1, Limits { gap: 1e9, ..Default::default() });
        let lines = b.lines(&m, &p, 1, 10);
        assert_eq!(m.piece(m.context.1.last().unwrap().1), "去吃");
        assert_eq!(lines.len(), 2, "{lines:?}");
        let row = m.log_probs(m.context_state());
        for l in &lines {
            let t = TEXTS.iter().position(|t| *t == l.text).unwrap();
            assert!((l.score - row[t]).abs() < 1e-5);
        }
        // "吃" + "饭" is one token as well
        m.set_context("我们吃");
        b.set_context(&m, &p);
        b.search(&mut m, &p, None, Place::after("我们吃"), &edges(&[&[6]]), 1, Limits { gap: 1e9, ..Default::default() });
        let lines = b.lines(&m, &p, 1, 10);
        assert_eq!(lines.len(), 2);
        let (before, last) = *m.context.1.last().unwrap();
        let split = m.log_probs(m.context_state())[9];
        let whole = m.log_probs(before)[10] - m.log_probs(before)[last as usize];
        let rice = lines.iter().find(|l| l.text == "饭").unwrap();
        assert!((rice.score - split.max(whole)).abs() < 1e-4, "{rice:?} {split} {whole}");
        assert_eq!(rice.code, [6]);
        found += (whole > split) as u32;
    }
    assert!(found > 5);
}
#[test]
fn habits_count_inside_sentences() {
    let p = pieces();
    let mut m = Pairs::new(&TEXTS, 77);
    let mut b = Beam::default();
    b.set_context(&m, &p);
    let input: [&[u32]; 4] = [&[0], &[2], &[3], &[4]];
    b.search(&mut m, &p, None, Place::default(), &edges(&input), 4, Limits::default());
    let lines = b.lines(&m, &p, 4, 20);
    let (wanted, other) = if lines[0].text.contains('名') { ("明", "名") } else { ("名", "明") };
    let mut h = Habits::default();
    for _ in 0..3 {
        h.learn(Place::after("我"), &[(hash_text(other), -1.0), (hash_text(wanted), -9.0)], 1, 1);
    }
    b.search(&mut m, &p, Some(&h), Place::default(), &edges(&input), 4, Limits::default());
    let lines = b.lines(&m, &p, 4, 20);
    assert!(lines[0].text.contains(wanted), "{lines:?}");
}
#[test]
fn joins_several_tokens() {
    // "没关系" is a token, "没关" is not
    const T: [&str; 6] = ["没", "关", "系", "没关系", "习", "们"];
    let mut b = PieceBuilder::new(T.iter().enumerate().map(|(i, t)| (i as u32, *t)));
    for (t, s) in [("没", 0), ("关", 1), ("系", 2), ("习", 2), ("们", 3)] {
        b.add(t, &[s], 1.0);
    }
    let p = b.build();
    for seed in 1..30 {
        let mut m = Pairs::new(&T, seed * 7907);
        m.set_context("们没关");
        let mut b = Beam::default();
        b.set_context(&m, &p);
        let limits = Limits { gap: 1e9, ..Default::default() };
        b.search(&mut m, &p, None, Place::after("们没关"), &edges(&[&[2]]), 1, limits);
        let lines = b.lines(&m, &p, 1, 10);
        assert_eq!(lines.len(), 2);
        let tail = m.context.1.clone();
        let known: f32 = tail[1..].iter().map(|t| m.log_probs(t.0)[t.1 as usize]).sum();
        let whole = m.log_probs(tail[1].0)[3] - known;
        let split = m.log_probs(m.context_state())[2];
        let found = lines.iter().find(|l| l.text == "系").unwrap();
        assert!((found.score - split.max(whole)).abs() < 1e-4);
        assert_eq!(b.joined(&m, TextHash::of("系"), |h| (h == hash_text("没关系")).then_some(3)), Some(whole));
    }
}
#[test]
fn settles_the_beginning_of_a_long_input() {
    let p = pieces();
    let mut m = Pairs::new(&TEXTS, 31);
    m.set_context("我们去吃");
    let mut b = Beam::default();
    b.set_context(&m, &p);
    let place = Place::after("我们去吃");
    let syllables: Vec<[u32; 1]> = (0..90).map(|i| [(i * i + i / 7) % 7]).collect();
    let input: Vec<&[u32]> = syllables.iter().map(|s| &s[..]).collect();
    let best = |b: &mut Beam, m: &mut Pairs, n: usize| {
        assert!(b.search(m, &p, None, place, &edges(&input[..n]), n, Limits::default()));
        b.lines(m, &p, n, 5).into_iter().next().unwrap()
    };
    let (mut same, mut all, mut before) = (0, 0, 0);
    // letter by letter, with a few steps back, as if typed at once
    for n in (1..=90).chain((10..90).rev().step_by(9)).chain([40, 41, 90]) {
        let line = best(&mut b, &mut m, n);
        assert_eq!(line.code, syllables[..n].concat());
        let mut fresh = Beam::default();
        fresh.set_context(&m, &p);
        let whole = best(&mut fresh, &mut m, n);
        // what is dropped on the way depends on where the search begins, so either may be better
        assert!(line.score > whole.score - 3.0, "{n}: {line:?} {whole:?}");
        same += (line.score > whole.score - 1e-3) as usize;
        all += 1;
        assert!(n > before + 1 || b.states().count() < 30 * 13 + 90, "{n}: {}", b.states().count());
        before = n;
    }
    assert!(same * 10 > all * 9, "{same} of {all}");
    // other letters at the beginning: nothing of it counts any more
    let mut other = input.clone();
    other[2] = &[6];
    assert!(b.search(&mut m, &p, None, place, &edges(&other), 90, Limits::default()));
    let code = b.lines(&m, &p, 90, 1)[0].code.clone();
    assert_eq!((code[2], code.len()), (6, 90));
}
#[test]
fn manages_with_little_room() {
    let p = pieces();
    let syllables: Vec<[u32; 1]> = (0..200).map(|i| [(i * i + i / 7) % 7]).collect();
    let input: Vec<&[u32]> = syllables.iter().map(|s| &s[..]).collect();
    let search = |m: &mut Pairs, b: &mut Beam, n: usize, limits: Limits| b.search(m, &p, None, Place::default(), &edges(&input[..n]), n, limits);
    // all at once, with room for a part of it
    let mut free = Pairs::new(&TEXTS, 31);
    let mut b = Beam::default();
    b.set_context(&free, &p);
    assert!(search(&mut free, &mut b, 200, Limits::default()));
    let wanted = b.lines(&free, &p, 200, 3);
    let mut m = Pairs::new(&TEXTS, 31);
    m.room = 768; // as many as `open_model` gives
    let mut b = Beam::default();
    b.set_context(&m, &p);
    assert!(search(&mut m, &mut b, 200, Limits::default()));
    assert_eq!(b.lines(&m, &p, 200, 3), wanted);
    assert!(free.states.len() > 1000, "{}", free.states.len());
    // letter by letter, going on in steps between them
    for n in 1..=200 {
        assert!(search(&mut m, &mut b, n, Limits::default()));
        assert_eq!(b.lines(&m, &p, n, 1)[0].code, syllables[..n].concat());
        b.prepare(&mut m);
    }
    // too long for the model: it says so, and trying again in steps does not go on for ever
    m.longest = 40;
    m.set_context("");
    b.set_context(&m, &p);
    let mut steps = 0;
    while !search(&mut m, &mut b, 200, Limits { runs: 1, ..Default::default() }) && b.runs > 0 {
        steps += 1;
        assert!(steps < 300);
    }
    assert!(!search(&mut m, &mut b, 200, Limits::default()));
    assert!(search(&mut m, &mut b, 20, Limits::default()));
}
/// Letter by letter, with steps back and other letters in between, the answers are those of a search from the beginning.
#[test]
fn goes_on_as_if_it_had_begun_anew() {
    let p = pieces();
    let mut dice = 88172645463325252u64;
    let mut below = |n: u64| {
        dice ^= dice << 13;
        dice ^= dice >> 7;
        dice ^= dice << 17;
        dice % n
    };
    for seed in 1..40 {
        let mut m = Pairs::new(&TEXTS, seed * 7919);
        m.set_context("我们去吃");
        let (mut b, mut habits) = (Beam::default(), Habits::default());
        b.set_context(&m, &p);
        let mut input: Vec<Vec<u32>> = Vec::new();
        for step in 0..120 {
            match below(8) {
                0 if !input.is_empty() => input.truncate(input.len() - 1 - below(input.len() as u64) as usize),
                1 if !input.is_empty() => *input.last_mut().unwrap() = vec![below(7) as u32],
                _ if input.len() < 28 => input.push((0..1 + below(3)).map(|_| below(7) as u32).collect()),
                _ => input.clear(),
            }
            if step % 37 == 36 {
                habits.learn(Place::default(), &[(hash_text("我们"), 0.0), (hash_text("没"), -1.0)], 1, 1);
            }
            // each letter leads to the next position, and some syllables take two
            let mut e = Edges::default();
            for (i, s) in input.iter().enumerate() {
                let far = |k: usize| if k == 2 && i + 2 <= input.len() { 2 } else { 1 };
                e.add_position(s.iter().enumerate().map(|(k, &s)| Edge { end: (i + far(k)) as u32, syllable: s, penalty: -(k as f32) }));
            }
            let place = Place::after("我们去吃");
            let limits = Limits { runs: if below(5) == 0 { 1 } else { usize::MAX }, ..Default::default() };
            let done = b.search(&mut m, &p, Some(&habits), place, &e, input.len(), limits);
            if !done {
                continue;
            }
            let mut fresh = Beam::default();
            fresh.set_context(&m, &p);
            assert!(fresh.search(&mut m, &p, Some(&habits), place, &e, input.len(), Limits::default()));
            assert_eq!(b.lines(&m, &p, input.len(), 20), fresh.lines(&m, &p, input.len(), 20), "{seed} {step} {input:?}");
        }
    }
}
