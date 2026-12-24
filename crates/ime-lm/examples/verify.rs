// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Compares this library with the answers of the published Python code (see MODEL.md for how those were made).
//!
//! verify tokens <model> <sentences.bin>
//! verify logits <model> <logits.bin>
//! verify scores <model> <groups.bin> [threads]
//! verify same <model> <groups.bin>       cached, batched and searched scores against fresh ones
//!
//! WLM_ISA=plain, avx2 or avxvnni chooses the instructions.

use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ime_lm::{Model, Scorer, State};

struct Reader(Vec<u8>, usize);

impl Reader {
    fn open(path: &str) -> Reader {
        Reader(std::fs::read(path).expect(path), 0)
    }
    fn bytes(&mut self, n: usize) -> &[u8] {
        self.1 += n;
        &self.0[self.1 - n..self.1]
    }
    fn number(&mut self) -> usize {
        self.float().to_bits() as usize
    }
    fn float(&mut self) -> f32 {
        f32::from_le_bytes(self.bytes(4).try_into().unwrap())
    }
    fn text(&mut self) -> String {
        let n = self.number();
        String::from_utf8(self.bytes(n).to_vec()).unwrap()
    }
    fn tokens(&mut self) -> Vec<u32> {
        let n = self.number();
        self.bytes(n * 2).chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]]) as u32).collect()
    }
}

struct Group {
    context: String,
    truth: i32,
    candidates: Vec<String>,
    scores: Vec<f32>,
}

fn groups(path: &str) -> Vec<Group> {
    let mut r = Reader::open(path);
    let n = r.number();
    let mut group = || {
        let context = r.text();
        let (n, truth) = (r.number(), r.number() as i32);
        let (candidates, scores) = (0..n).map(|_| (r.text(), r.float())).unzip();
        Group { context, truth, candidates, scores }
    };
    (0..n).map(|_| group()).collect()
}

fn best(scores: &[f32]) -> usize {
    (0..scores.len()).rev().max_by(|&a, &b| scores[a].total_cmp(&scores[b])).unwrap_or(0)
}

#[derive(Default)]
struct Errors(Vec<f32>);

impl Errors {
    fn add(&mut self, a: f32, b: f32) {
        self.0.push((a - b).abs());
    }
    fn report(&mut self, what: &str) {
        self.0.sort_by(f32::total_cmp);
        let n = self.0.len();
        let mean = self.0.iter().map(|&e| e as f64).sum::<f64>() / n as f64;
        println!("{what}: {n} values, mean {mean:.6}, 99% below {:.6}, max {:.6}", self.0[n * 99 / 100], self.0[n - 1]);
    }
}

fn tokens(model: &Model, path: &str) -> bool {
    let mut r = Reader::open(path);
    let (n, mut wrong, mut count) = (r.number(), 0, 0);
    let mut out = Vec::new();
    let mut time = Duration::ZERO;
    for _ in 0..n {
        let (text, expected) = (r.text(), r.tokens());
        out.clear();
        let start = Instant::now();
        model.tokenizer().encode(&text, &mut out);
        time += start.elapsed();
        count += out.len();
        if out != expected {
            wrong += 1;
            if wrong <= 5 {
                println!("{text:?}\n  here {out:?}\n  there {expected:?}");
            }
        }
    }
    println!("{n} texts, {count} tokens, {wrong} different; {:.0} ns per token", time.as_nanos() as f64 / count as f64);
    wrong == 0
}

fn logits(model: &Model, path: &str) -> bool {
    let mut r = Reader::open(path);
    let mut e = Errors::default();
    for _ in 0..r.number() {
        let tokens = r.tokens();
        for v in model.logits(&tokens) {
            e.add(v, r.float());
        }
    }
    e.report("logits");
    e.0.last().is_some_and(|&m| m < 1e-3)
}

const LONG: Duration = Duration::from_secs(60);

fn scores(model: &Arc<Model>, path: &str, threads: usize) -> bool {
    let mut scorer = Scorer::new(model.clone(), threads);
    let (mut all, mut relative) = (Errors::default(), Errors::default());
    let (mut same, mut n, mut truth, mut hits, mut hits_there, mut longer) = (0, 0, 0, 0, 0, 0);
    let mut tokens = Vec::new();
    for g in groups(path) {
        tokens.clear();
        model.tokenizer().encode(&g.context, &mut tokens);
        if tokens.len() >= Scorer::CONTEXT_TOKENS {
            // Only the end of it is read here, all of it there.
            longer += 1;
            continue;
        }
        scorer.set_context(&g.context);
        let names: Vec<&str> = g.candidates.iter().map(String::as_str).collect();
        let s: Vec<f32> = scorer.score(&names, Instant::now() + LONG).into_iter().map(|s| s.expect("a score")).collect();
        let (a, b) = (best(&s), best(&g.scores));
        n += 1;
        same += usize::from(a == b);
        if g.truth >= 0 {
            truth += 1;
            hits += usize::from(a == g.truth as usize);
            hits_there += usize::from(b == g.truth as usize);
        }
        let mean = |s: &[f32]| s.iter().sum::<f32>() / s.len() as f32;
        for (x, y) in s.iter().zip(&g.scores) {
            all.add(*x, *y);
            relative.add(x - mean(&s), y - mean(&g.scores));
        }
    }
    println!("{longer} groups with a longer context than is read here left out");
    all.report("scores");
    relative.report("scores relative to the mean of the group");
    println!("same first candidate in {same} of {n} groups, {:.2}%", 100.0 * same as f64 / n as f64);
    println!("first candidate right in {hits} of {truth} here, {hits_there} there");
    true
}

/// Whatever was cached or batched, the numbers have to be those of a new session.
fn same(model: &Arc<Model>, path: &str) -> bool {
    let groups = groups(path);
    let mut e = Errors::default();
    let mut warm = Scorer::new(model.clone(), 1);
    for g in groups.iter().step_by(23) {
        let names: Vec<&str> = g.candidates.iter().map(String::as_str).collect();
        // Type the context piece by piece, score as if after every key, commit a candidate.
        let mut fresh = Scorer::new(model.clone(), 1);
        fresh.set_context(&g.context);
        let expected = fresh.score(&names, Instant::now() + LONG);
        let chars: Vec<usize> = g.context.char_indices().map(|(i, _)| i).collect();
        for &cut in chars.iter().rev().take(5).rev().step_by(2) {
            warm.set_context(&g.context[..cut]);
            let rest = &g.context[cut..];
            warm.score(&[rest, names[0]], Instant::now() + LONG);
        }
        warm.set_context(&g.context);
        for n in 1..=names.len() {
            warm.score(&names[..n], Instant::now() + LONG);
        }
        for (a, b) in warm.score(&names, Instant::now() + LONG).iter().zip(&expected) {
            e.add(a.unwrap(), b.unwrap());
        }
        // The tail of the context: its tokens, and the same probabilities as when the context ended there.
        let mut ids = vec![2];
        model.tokenizer().encode(&g.context, &mut ids);
        let tail: Vec<(State, u32)> = fresh.context_tail(3).collect();
        assert_eq!(tail.iter().map(|t| t.1).collect::<Vec<_>>(), ids[ids.len() - tail.len()..]);
        assert_eq!(tail.len(), 3.min(ids.len() - 1));
        assert_eq!(tail.last().copied(), fresh.before_last());
        for (i, (state, token)) in tail.iter().enumerate() {
            let row = fresh.log_probs(*state);
            assert!(row.len() == model.tokenizer().len());
            // The next state of the chain is the child by that token.
            let next = tail.get(i + 1).map_or(fresh.context_state(), |t| t.0);
            assert_eq!(fresh.child(*state, *token), Some(next));
            e.add(row.iter().map(|p| p.exp()).sum::<f32>(), 1.0);
        }
        // The same with the search interface, for candidates that leave the tokens of the context alone.
        let mut searched = Scorer::new(model.clone(), 1);
        searched.set_context(&g.context);
        let mut context = Vec::new();
        model.tokenizer().encode(&g.context, &mut context);
        let mut paths = Vec::new();
        for c in &names {
            let mut t = Vec::new();
            model.tokenizer().encode(&format!("{}{c}", g.context), &mut t);
            if t.starts_with(&context) {
                paths.push((t.split_off(context.len()), searched.context_state(), 0.0f32));
            }
        }
        if paths.len() < names.len() {
            continue;
        }
        for step in 0.. {
            let mut items: Vec<(State, u32)> = Vec::new();
            for (t, state, sum) in paths.iter_mut().filter(|p| step < p.0.len()) {
                *sum += searched.log_probs(*state)[t[step] as usize];
                items.push((*state, t[step]));
            }
            if items.is_empty() {
                break;
            }
            let mut out = Vec::new();
            assert!(searched.extend(&items, &mut out));
            for ((_, state, _), new) in paths.iter_mut().filter(|p| step < p.0.len()).zip(out) {
                *state = new;
            }
        }
        for ((_, _, sum), b) in paths.iter().zip(&expected) {
            e.add(*sum, b.unwrap());
        }
    }
    e.report("against a new session");
    e.0.last().is_some_and(|&m| m < 2e-3)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [what, model, data, ..] = &args[..] else {
        eprintln!("usage: verify tokens|logits|scores|same <model> <data>");
        return ExitCode::from(2);
    };
    let start = Instant::now();
    let model = Arc::new(Model::open(Path::new(model)).unwrap());
    println!("opened in {:?}, {:?}, {:?}", start.elapsed(), model.isa(), model.config());
    let threads = args.get(3).and_then(|t| t.parse().ok()).unwrap_or(1);
    let good = match what.as_str() {
        "tokens" => tokens(&model, data),
        "logits" => logits(&model, data),
        "scores" => scores(&model, data, threads),
        "same" => same(&model, data),
        _ => false,
    };
    if good { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
