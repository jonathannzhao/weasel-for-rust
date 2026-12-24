// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! How well are English words in Chinese sentences expected? latin <model> <lines: id TAB text> <counts: word TAB n TAB ...> [lines]
use std::collections::HashMap;
use word_choice::{LanguageModel, State, open_model};

fn chain(m: &mut dyn LanguageModel, from: State, tokens: &[u32]) -> (f32, State) {
    let (mut s, mut sum) = (from, 0.0);
    for &t in tokens {
        sum += m.log_probs(s)[t as usize];
        s = m.child(s, t).unwrap_or_else(|| {
            let mut out = Vec::new();
            if !m.extend(&[(s, t)], &mut out) {
                m.make_room(&[s]);
                assert!(m.extend(&[(s, t)], &mut out));
            }
            out[0]
        });
    }
    (sum, s)
}
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let mut m = open_model(a[0].as_ref()).unwrap();
    let latin: Vec<u32> = (0..m.num_tokens() as u32).filter(|&t| m.piece(t).trim_start().chars().all(|c| c.is_ascii_alphabetic()) && !m.piece(t).trim().is_empty()).collect();
    let spaced = latin.iter().filter(|&&t| m.piece(t).starts_with(' ')).count();
    let mut by_len = [0usize; 12];
    latin.iter().for_each(|&t| by_len[m.piece(t).trim().len().min(11)] += 1);
    println!("{} pieces of Latin letters, {spaced} of them after a space; by length {by_len:?}", latin.len());
    let long: Vec<&str> = latin.iter().map(|&t| m.piece(t)).filter(|p| p.trim().len() > 4).collect();
    println!("longer than 4: {}", long.iter().take(150).copied().collect::<Vec<_>>().join("|"));
    let mut counts: HashMap<String, f32> = HashMap::new();
    let mut total = 0.0;
    for l in std::fs::read_to_string(&a[2]).unwrap().lines() {
        let f: Vec<&str> = l.split('\t').collect();
        let n: f32 = f[1].parse().unwrap();
        if f[0].len() > 1 {
            total += n;
            counts.insert(f[0].to_string(), n);
        }
    }
    let kinds = counts.len() as f32;
    // the same by the piece that a word begins with
    let mut begins: HashMap<u32, (f32, f32)> = HashMap::new();
    for (w, n) in &counts {
        let mut t = Vec::new();
        m.encode(w, &mut t);
        let b = begins.entry(t[0]).or_default();
        *b = (b.0 + n, b.1 + 1.0);
    }
    let mut more = [0f64; 8];
    let mut next = [0f64; 6];
    let n: usize = a.get(3).map_or(2000, |s| s.parse().unwrap());
    let lines = std::fs::read_to_string(&a[1]).unwrap();
    let all: Vec<&str> = lines.lines().filter(|l| l.contains('\t')).collect();
    let step = (all.len() / n).max(1);
    let (mut sums, mut count) = ([0f64; 6], 0usize);
    let mut by_rank: Vec<[f64; 5]> = vec![[0.0; 5]; 4];
    let mut after = [0f64; 3];
    let mut show = Vec::new();
    for l in all.iter().step_by(step) {
        let text = l.split_once('\t').unwrap().1;
        let b = text.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if !b[i].is_ascii_alphabetic() || (i > 0 && (b[i - 1].is_ascii_graphic())) {
                i += 1;
                continue;
            }
            let mut e = i;
            while e < b.len() && b[e].is_ascii_alphabetic() {
                e += 1;
            }
            let word = &text[i..e];
            // Chinese before it, and what comes after it
            let clean = e == b.len() || !b[e].is_ascii_graphic();
            let before = &text[..i];
            if word.len() < 2 || !clean || before.trim_end().chars().last().is_none_or(|c| (c as u32) < 0x3400) {
                i = e;
                continue;
            }
            m.set_context(before);
            let root = m.context_state();
            let mut tokens = Vec::new();
            m.encode(word, &mut tokens);
            let row = m.log_probs(root);
            let mass: f32 = latin.iter().map(|&t| row[t as usize].exp()).sum::<f32>().ln();
            let (lm, state) = chain(&mut *m, root, &tokens);
            let lower = word.to_lowercase();
            // Witten-Bell for words that have not been seen
            let uni = match counts.get(&lower) {
                Some(n) => (n / (total + kinds)).ln(),
                None => (kinds / (total + kinds)).ln() - 3.0 * word.len() as f32,
            };
            let class = mass + uni;
            let mix = |a: f32, b: f32, w: f32| (w * a.exp() + (1.0 - w) * b.exp()).ln();
            let both = mix(lm, class, 0.5);
            for (s, x) in sums.iter_mut().zip([lm, mass, uni, class, both, tokens.len() as f32]) {
                *s += x as f64;
            }
            // which piece it begins with, says the network, and which word that is, says the count
            let mut low = Vec::new();
            m.encode(&lower, &mut low);
            let row = m.log_probs(root);
            let (n1, k1) = begins.get(&low[0]).copied().unwrap_or_default();
            let given = |c: f32| (c + 0.01) / (n1 + k1 + 1.0);
            let first = mix(row[low[0] as usize], row[tokens[0] as usize], 0.5) + given(counts.get(&lower).copied().unwrap_or(0.0)).ln();
            let ab = mix(first, class, 0.5);
            for (s, x) in more.iter_mut().zip([first, ab, mix(ab, lm, 0.67), mix(first, lm, 0.5)]) {
                *s += x as f64;
            }
            if let Some(c) = text[e..].chars().next().filter(|c| (*c as u32) >= 0x4e00) {
                let mut t = Vec::new();
                m.encode(&c.to_string(), &mut t);
                let mut a1 = Vec::new();
                m.encode("app", &mut a1);
                let (_, by_first) = chain(&mut *m, root, &tokens[..1]);
                let (_, by_last) = chain(&mut *m, root, &tokens[tokens.len() - 1..]);
                let (_, by_same) = chain(&mut *m, root, &a1[a1.len() - 1..]);
                for (s, st) in next.iter_mut().zip([root, state, by_first, by_last, by_same]) {
                    *s += m.log_probs(st)[t[0] as usize] as f64;
                }
                next[5] += 1.0;
            }
            let c = counts.get(&lower).copied().unwrap_or(0.0);
            let k = if c >= 300.0 { 0 } else if c >= 30.0 { 1 } else if c >= 3.0 { 2 } else { 3 };
            for (s, x) in by_rank[k].iter_mut().zip([1.0, lm, class, both, mass]) {
                *s += x as f64;
            }
            // the next Chinese character with and without having read the word
            if let Some(next) = text[e..].chars().next().filter(|c| (*c as u32) >= 0x4e00) {
                let mut t = Vec::new();
                m.encode(&next.to_string(), &mut t);
                let known = m.log_probs(state)[t[0] as usize];
                let without = m.log_probs(root)[t[0] as usize];
                after[0] += 1.0;
                after[1] += known as f64;
                after[2] += without as f64;
            }
            if count % 97 == 0 {
                let p: Vec<&str> = tokens.iter().map(|&t| m.piece(t)).collect();
                show.push(format!("{} {:.1} | mass {mass:.1} uni {uni:.1} = {class:.1} | {before}", p.join("·"), lm));
            }
            count += 1;
            i = e;
        }
    }
    let n = count as f64;
    println!("{count} words, {:.2} pieces each; ln P: network {:.2}; Latin at all {:.2}, which word {:.2}, together {:.2}; both mixed {:.2}", sums[5] / n, sums[0] / n, sums[1] / n, sums[2] / n, sums[3] / n, sums[4] / n);
    println!("first piece by the network, then the count: {:.2}; mixed with class and word {:.2}; with the network as well {:.2}; first piece and network {:.2}", more[0] / n, more[1] / n, more[2] / n, more[3] / n);
    println!("next Chinese token as if it was not there {:.2}, after the word {:.2}, after its first piece {:.2}, after its last piece {:.2}, after always the same one {:.2}", next[0] / next[5], next[1] / next[5], next[2] / next[5], next[3] / next[5], next[4] / next[5]);
    for (k, name) in ["300 times or more", "30 or more", "3 or more", "rare or unknown"].iter().enumerate() {
        let b = by_rank[k];
        println!("  {name}: {} words; network {:.2}, class and word {:.2}, mixed {:.2}, Latin at all {:.2}", b[0], b[1] / b[0], b[2] / b[0], b[3] / b[0], b[4] / b[0]);
    }
    println!("next Chinese token: {:.2} after having read the word, {:.2} as if it was not there ({} times)", after[1] / after[0], after[2] / after[0], after[0]);
    show.iter().take(25).for_each(|s| println!("  {s}"));
}
