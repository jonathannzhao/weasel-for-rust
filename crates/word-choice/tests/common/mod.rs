// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! A small model for tests.
#![allow(dead_code)]
use std::collections::HashMap;
use word_choice::*;

/// Knows pairs of tokens. Its texts are split by the longest token first.
pub struct Pairs {
    pub texts: Vec<&'static str>,
    pub rows: Vec<Vec<f32>>,
    /// Last token of each state, and its parent.
    pub states: Vec<(u32, u32)>,
    pub children: HashMap<(u32, u32), u32>,
    pub context: (u32, Vec<(State, u32)>),
    pub asked: usize,
    /// At most so many states, and so many tokens one after another.
    pub room: usize,
    pub longest: usize,
    pub depths: Vec<usize>,
    pub dead: Vec<bool>,
    pub cleared: usize,
}
impl Pairs {
    pub fn new(texts: &[&'static str], seed: u64) -> Pairs {
        let n = texts.len();
        let mut x = seed | 1;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 40) as f32 / (1u64 << 24) as f32
        };
        let rows = (0..=n)
            .map(|_| {
                let raw: Vec<f32> = (0..n).map(|_| next() * 6.0).collect();
                let sum = raw.iter().map(|r| r.exp()).sum::<f32>().ln();
                raw.iter().map(|r| r - sum).collect()
            })
            .collect();
        let mut p = Pairs { texts: texts.to_vec(), rows, states: Vec::new(), children: HashMap::new(), context: (0, Vec::new()), asked: 0, room: usize::MAX, longest: usize::MAX, depths: Vec::new(), dead: Vec::new(), cleared: 0 };
        p.set_context("");
        p
    }
}
impl LanguageModel for Pairs {
    fn set_context(&mut self, text: &str) {
        self.states = vec![(self.texts.len() as u32, u32::MAX)];
        self.depths = vec![0];
        self.dead = vec![false];
        self.children.clear();
        let mut tokens = Vec::new();
        self.encode(text, &mut tokens);
        let (mut at, mut before) = (0, Vec::new());
        for t in tokens {
            let mut out = Vec::new();
            before.push((State(at), t));
            self.extend(&[(State(at), t)], &mut out);
            at = out[0].0;
        }
        self.context = (at, before);
        self.asked = 0;
    }
    fn context_state(&self) -> State {
        State(self.context.0)
    }
    fn context_tail(&self, n: usize, out: &mut Vec<(State, u32)>) {
        out.extend_from_slice(&self.context.1[self.context.1.len().saturating_sub(n)..]);
    }
    fn extend(&mut self, items: &[(State, u32)], out: &mut Vec<State>) -> bool {
        self.asked += 1;
        let alive = self.dead.iter().filter(|d| !**d).count();
        if alive + items.len() > self.room || items.iter().any(|i| self.depths[i.0.0 as usize] >= self.longest) {
            return false;
        }
        for &(s, t) in items {
            assert!(!self.children.contains_key(&(s.0, t)), "asked again");
            assert!(!self.dead[s.0 as usize], "a state that is not there any more");
            self.states.push((t, s.0));
            self.depths.push(self.depths[s.0 as usize] + 1);
            self.dead.push(false);
            let n = self.states.len() as u32 - 1;
            self.children.insert((s.0, t), n);
            out.push(State(n));
        }
        true
    }
    fn cleared(&self) -> usize {
        self.cleared
    }
    fn make_room(&mut self, keep: &[State]) {
        self.cleared += 1;
        let mut kept = vec![false; self.states.len()];
        for s in keep.iter().copied().chain([State(self.context.0)]) {
            let mut s = s.0;
            while s != u32::MAX && !kept[s as usize] {
                kept[s as usize] = true;
                s = self.states[s as usize].1;
            }
        }
        for (d, k) in self.dead.iter_mut().zip(&kept) {
            *d |= !k;
        }
        self.children.retain(|_, c| kept[*c as usize]);
    }
    fn child(&self, s: State, token: u32) -> Option<State> {
        self.children.get(&(s.0, token)).map(|&n| State(n))
    }
    fn log_probs(&self, s: State) -> &[f32] {
        assert!(!self.dead[s.0 as usize], "a state that is not there any more");
        &self.rows[self.states[s.0 as usize].0 as usize]
    }
    fn num_tokens(&self) -> usize {
        self.texts.len()
    }
    fn piece(&self, token: u32) -> &str {
        self.texts[token as usize]
    }
    fn encode(&self, mut text: &str, out: &mut Vec<u32>) {
        while !text.is_empty() {
            let t = (0..self.texts.len()).filter(|&t| text.starts_with(self.texts[t])).max_by_key(|&t| self.texts[t].len()).unwrap();
            out.push(t as u32);
            text = &text[self.texts[t].len()..];
        }
    }
}

pub const TEXTS: [&str; 14] = ["我", "们", "我们", "明", "天", "明天", "名", "去", "吃", "饭", "吃饭", "去吃", "窝", "犯"];
/// The same, and what other words consist of.
pub const MORE_TEXTS: [&str; 46] = [
    "我", "们", "我们", "明", "天", "明天", "名", "去", "吃", "饭", "吃饭", "去吃", "窝", "犯", " ", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m",
    "n", "o", "p", "q", "r", "s", "t", "u", "v", "w", "x", "y", "z", "an", "men", "K", "M", "T",
];
// 0 wo, 1 men, 2 ming, 3 tian, 4 qu, 5 chi, 6 fan
pub const CODES: [(&str, u32); 10] =
    [("我", 0), ("窝", 0), ("们", 1), ("明", 2), ("名", 2), ("天", 3), ("去", 4), ("吃", 5), ("饭", 6), ("犯", 6)];

pub fn pieces() -> Pieces {
    let mut b = PieceBuilder::new(TEXTS.iter().enumerate().map(|(i, t)| (i as u32, *t)));
    for (t, s) in CODES {
        b.add(t, &[s], 1.0);
    }
    b.build()
}
