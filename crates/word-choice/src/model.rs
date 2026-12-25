// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The language model of `ime-lm`.
use crate::{LanguageModel, Lessons, State};
use ime_lm::{Adviser, Model, Scorer};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Tiny {
    scorer: Scorer,
    /// Room for the answer of the scorer.
    states: Vec<ime_lm::State>,
    items: Vec<(ime_lm::State, u32)>,
    pace: Pace,
    /// The same for tokens of the context, whose probabilities are not needed.
    reading: Pace,
    /// How often room had to be made.
    cleared: usize,
}
/// So many tokens are read at least, however slow the machine seems to be.
const LEAST: usize = 4;
impl Tiny {
    /// Tokens of a context that can be read in this time.
    fn readable(&self, time: Duration) -> usize {
        self.reading.fits(time.as_secs_f32()).max(LEAST)
    }
    fn timed<T>(&mut self, read: impl FnOnce(&mut Scorer) -> T) -> T {
        let (before, began) = (self.scorer.context_tokens_read(), Instant::now());
        let result = read(&mut self.scorer);
        let tokens = self.scorer.context_tokens_read() - before;
        if tokens > 0 {
            self.reading.saw(began.elapsed().as_secs_f32(), tokens);
        }
        result
    }
}
/// What a run costs in addition, in pairs: mostly reading the weights from the memory.
const FIXED: usize = 4;

/// Seconds that a pair takes, going by the last runs.
#[derive(Clone, Copy, Debug)]
struct Pace(f32);
impl Pace {
    /// What is assumed at the beginning: a slow machine.
    const FIRST: Pace = Pace(3e-4);
    /// Nothing is that slow for long. With more than that nothing would seem to fit into the time for a key, the
    /// model would not be run any more, and nobody would notice that it is fast again.
    const SLOWEST: f32 = 8e-4;

    /// A slow run may be followed by another one, so it counts at once; but the system may just have been busy with
    /// something else for a moment, so a single one does not count in full.
    fn saw(&mut self, seconds: f32, pairs: usize) {
        let now = seconds / (pairs + FIXED) as f32;
        self.0 = if now > self.0 { now.min(self.0 * 2.0) } else { now.max(self.0 * 0.8) }.min(Self::SLOWEST);
    }
    fn fits(self, seconds: f32) -> usize {
        ((seconds / self.0) as usize).saturating_sub(FIXED)
    }
}
#[cfg(test)]
#[test]
fn a_moment_of_waiting_is_forgotten_soon() {
    let mut p = Pace::FIRST;
    (0..20).for_each(|_| p.saw(1.2e-3, 8)); // 0.1 ms for each
    assert!((40..60).contains(&p.fits(5e-3)), "{p:?}");
    p.saw(0.1, 8);
    assert!(p.fits(5e-3) >= 12, "{p:?}");
    // the machine is busy for a while: the model is still run, and so it is known when that is over
    (0..50).for_each(|_| p.saw(0.1, 8));
    assert!(p.fits(5e-3) >= 1, "{p:?}");
    (0..10).for_each(|_| p.saw(1.2e-3, 8));
    assert!(p.fits(5e-3) >= 30, "{p:?}");
    // really slow machines are given little to do
    assert!(Pace(6e-4).fits(5e-3) < 8 && p.fits(0.0) == 0);
}
/// States that are kept: enough for the longest input that makes sense.
const STATES: usize = 768;

/// Threads that work on one key. A second one halves the longest keys, and sleeps between them.
fn threads() -> usize {
    let n = std::env::var("WLM_THREADS").ok().and_then(|n| n.parse().ok());
    n.unwrap_or(if std::thread::available_parallelism().is_ok_and(|n| n.get() >= 4) { 2 } else { 1 })
}

/// Opens a model file.
pub fn open_model(path: &Path) -> Result<Box<dyn LanguageModel>, String> {
    let model = Arc::new(Model::open(path)?);
    Ok(Box::new(Tiny { scorer: Scorer::with_capacity(model, threads(), STATES), states: Vec::new(), items: Vec::new(), pace: Pace::FIRST, reading: Pace::FIRST, cleared: 0 }))
}

impl LanguageModel for Tiny {
    fn set_context(&mut self, text: &str) {
        self.timed(|s| s.set_context(text));
    }
    fn set_context_within(&mut self, text: &str, time: Duration) -> bool {
        let n = self.readable(time);
        self.timed(|s| s.set_context_within(text, n))
    }
    fn read_ahead(&mut self, text: &str, time: Duration) -> bool {
        let n = self.readable(time);
        self.timed(|s| s.read_ahead(text, n))
    }
    fn context_state(&self) -> State {
        State(self.scorer.context_state().0)
    }
    fn context_tail(&self, n: usize, out: &mut Vec<(State, u32)>) {
        out.extend(self.scorer.context_tail(n).map(|(s, t)| (State(s.0), t)));
    }
    fn extend(&mut self, items: &[(State, u32)], out: &mut Vec<State>) -> bool {
        self.items.clear();
        self.items.extend(items.iter().map(|i| (ime_lm::State(i.0.0), i.1)));
        self.states.clear();
        let began = Instant::now();
        let done = self.scorer.extend(&self.items, &mut self.states);
        if done {
            self.pace.saw(began.elapsed().as_secs_f32(), items.len());
        }
        out.extend(self.states.iter().map(|s| State(s.0)));
        done
    }
    fn make_room(&mut self, keep: &[State]) {
        self.states.clear();
        self.states.extend(keep.iter().map(|s| ime_lm::State(s.0)));
        self.scorer.make_room(&self.states);
        self.cleared += 1;
    }
    fn room(&self) -> usize {
        self.scorer.room()
    }
    fn cleared(&self) -> usize {
        self.cleared
    }
    fn fits(&self, deadline: Instant) -> usize {
        self.pace.fits(deadline.saturating_duration_since(Instant::now()).as_secs_f32())
    }
    fn child(&self, state: State, token: u32) -> Option<State> {
        self.scorer.child(ime_lm::State(state.0), token).map(|s| State(s.0))
    }
    fn log_probs(&self, state: State) -> &[f32] {
        self.scorer.log_probs(ime_lm::State(state.0))
    }
    fn wake(&self) {
        self.scorer.model().warm_up();
    }
    fn stay_in_memory(&self) -> bool {
        self.scorer.model().stay_in_memory()
    }
    fn num_tokens(&self) -> usize {
        self.scorer.model().tokenizer().len()
    }
    fn fingerprint(&self) -> u64 {
        self.scorer.model().tokenizer().fingerprint()
    }
    fn piece(&self, token: u32) -> &str {
        self.scorer.model().tokenizer().piece(token)
    }
    fn encode(&self, text: &str, out: &mut Vec<u32>) {
        self.scorer.model().tokenizer().encode(text, out);
    }
    fn study(&mut self, lessons: Option<Lessons>) -> bool {
        self.scorer.take_advice(lessons.map(|l| Box::new(l) as Box<dyn Adviser>));
        true
    }
}
