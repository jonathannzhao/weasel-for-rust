// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! How long do the calls take that an input method makes? (See MODEL.md for the data.)
//! WLM_ISA=plain, avx2 or avxvnni chooses the instructions.
//!
//! bench <model> <bench.bin> <typing.bin> [threads]...        ONLY=extend for that part alone

use std::hint::black_box;
use std::path::Path;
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
        u32::from_le_bytes(self.bytes(4).try_into().unwrap()) as usize
    }
    fn text(&mut self) -> String {
        let n = self.number();
        String::from_utf8(self.bytes(n).to_vec()).unwrap()
    }
}

/// Percentiles in milliseconds.
fn report(what: &str, times: &mut [Duration]) {
    times.sort();
    let at = |p: usize| times[(times.len() * p / 100).min(times.len() - 1)].as_secs_f64() * 1e3;
    let [low, median, high, max] = [10, 50, 99, 100].map(at);
    println!("  {what:42} {:5} calls  10% {low:6.3}  median {median:6.3}  99% {high:6.3}  max {max:6.3} ms", times.len());
}

const LONG: Duration = Duration::from_secs(10);

/// Groups of `size` candidates of 1 to 4 characters, each after a context of 32 characters.
fn first(model: &Arc<Model>, groups: &[(String, Vec<String>)], size: usize, threads: usize) {
    let mut scorer = Scorer::new(model.clone(), threads);
    let (mut context, mut score, mut commit) = (Vec::new(), Vec::new(), Vec::new());
    for (i, (text, candidates)) in groups.iter().filter(|g| g.1.len() == size).enumerate() {
        scorer.set_context("");
        let start = Instant::now();
        scorer.set_context(text);
        context.push(start.elapsed());
        let names: Vec<&str> = candidates.iter().map(String::as_str).collect();
        let start = Instant::now();
        black_box(scorer.score(&names, start + LONG));
        score.push(start.elapsed());
        let next = format!("{text}{}", names[i % names.len()]);
        let start = Instant::now();
        scorer.set_context(&next);
        commit.push(start.elapsed());
    }
    if size == 20 {
        report("new context of 32 characters", &mut context);
        report("the context grows by a candidate", &mut commit);
    }
    report(&format!("first scores of {size} candidates"), &mut score);
}

fn typing(model: &Arc<Model>, sequences: &[(String, Vec<Vec<String>>)], threads: usize) {
    let mut scorer = Scorer::new(model.clone(), threads);
    let (mut first, mut next) = (Vec::new(), Vec::new());
    for (text, steps) in sequences {
        scorer.set_context("");
        scorer.set_context(text);
        for (i, step) in steps.iter().enumerate() {
            let names: Vec<&str> = step.iter().map(String::as_str).collect();
            let start = Instant::now();
            black_box(scorer.score(&names, start + LONG));
            if i == 0 { &mut first } else { &mut next }.push(start.elapsed());
        }
    }
    report("typing: first key, up to 20 candidates", &mut first);
    report("typing: every further key", &mut next);
}

/// `extend` with hypotheses that have different parents, one to three tokens after a context of 32 characters.
/// `cold`: other work has driven the weights out of the caches before each call, as between two keys.
fn extend(model: &Arc<Model>, contexts: &[&str], threads: usize, cold: bool) {
    let other = vec![1u64; if cold { 16 << 20 } else { 0 }];
    for count in [1, 2, 3, 4, 5, 6, 8, 10, 12, 16, 32] {
        let mut scorer = Scorer::new(model.clone(), threads);
        let mut times = Vec::new();
        let mut seed = 1u32;
        let mut token = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            300 + (seed >> 8) % 11000
        };
        for text in contexts.iter().take(if cold { 30 } else { contexts.len() }) {
            scorer.set_context("");
            scorer.set_context(text);
            let mut parents = vec![scorer.context_state()];
            for _ in 0..3 {
                let items: Vec<(State, u32)> = (0..count).map(|i| (parents[i % parents.len()], token())).collect();
                let mut out = Vec::new();
                black_box(other.iter().step_by(8).sum::<u64>());
                if cold {
                    std::thread::sleep(Duration::from_millis(6));
                }
                let start = Instant::now();
                assert!(scorer.extend(&items, &mut out));
                times.push(start.elapsed());
                parents = out;
            }
        }
        report(&format!("extend with {count} hypotheses{}", if cold { ", cold" } else { "" }), &mut times);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [model, groups, sequences, threads @ ..] = &args[..] else {
        eprintln!("usage: bench <model> <bench.bin> <typing.bin> [threads]...");
        std::process::exit(2);
    };
    let model = Arc::new(Model::open(Path::new(model)).unwrap());
    let mut r = Reader::open(groups);
    let mut mixed = Vec::new();
    for _ in 0..r.number() {
        let context = r.text();
        let (n, _) = (r.number(), r.number());
        let candidates: Vec<String> = (0..n).map(|_| (r.text(), r.bytes(4)[0]).0).collect();
        mixed.push((context, candidates));
    }
    let mut r = Reader::open(sequences);
    let mut typed = Vec::new();
    for _ in 0..r.number() {
        let context = r.text();
        let steps = (0..r.number()).map(|_| (0..r.number()).map(|_| r.text()).collect()).collect();
        typed.push((context, steps));
    }
    let contexts: Vec<&str> = mixed.iter().map(|g| g.0.as_str()).take(150).collect();
    let threads: Vec<usize> = threads.iter().map(|t| t.parse().unwrap()).collect();
    let only = std::env::var("ONLY").unwrap_or_default();
    for threads in if threads.is_empty() { vec![1] } else { threads } {
        println!("{:?}, {threads} threads", model.isa());
        if only != "extend" {
            [5, 10, 20, 40].into_iter().for_each(|size| first(&model, &mixed, size, threads));
            typing(&model, &typed, threads);
        }
        extend(&model, &contexts, threads, false);
        extend(&model, &contexts, threads, true);
    }
}
