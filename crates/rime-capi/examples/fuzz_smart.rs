// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Types at random with the new order of candidates and checks what always has to be true.
//!   fuzz_smart <shared dir> <user dir> <schema> <seconds> <seed>
//! Between two keys all, some or none of the preparations are done, as when somebody types fast.
//! With SLOW=<ms> it tells where the time of slower keys went. Only numbers.
use rime_core::env::Env;
use rime_core::key::{self, KeyEvent};
use rime_core::session::Session;
use rime_levers::{Deployer, Traits};
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

struct Random(u64);
impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}
const WORDS: [&str; 38] = [
    "ni", "hao", "zhongguo", "shi", "de", "women", "jintian", "wan", "z", "zg", "xianzai", "xi'an", "lve", "nv", "ang", "e", "g", "shurufa",
    "qve", "mm", "wielai", "shuibian", "zhdiao", "hsi", "windows", "xiahuan", "jitnian", "woemngqu", "haung", "github", "woyongwindows",
    "zhegebug", "ok", "qwen", "kubernetes", "agu", "tade", "app",
];
const TEXTS: [&str; 8] =
    ["", "今天", "我们一起去", "他说：“", "let x = ", "没关", "😀 好的，", "这是一段比较长的前文，用来检查模型在换了地方以后还能不能接着往下读，不会读错。"];

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let abs = |s: &str| std::path::absolute(PathBuf::from(s)).unwrap();
    let traits = Traits { shared_data_dir: abs(&a[0]), user_data_dir: abs(&a[1]), ..Default::default() };
    let mut d = Deployer::new(traits);
    d.start_maintenance(false, |_, _| {});
    d.join_maintenance_thread();
    let env = Env::new(d.dirs.clone(), |m| {
        if !m.contains("custom_phrase") {
            eprintln!("{m}");
        }
    });
    let sessions: Vec<Session> = (0..3).map(|_| Session::new(&env, Rc::new(|_, _| {}))).collect();
    sessions.iter().for_each(|s| _ = s.select_schema(&a[2]));
    let end = Instant::now() + Duration::from_secs(a[3].parse().unwrap());
    let mut r = Random(a[4].parse::<u64>().unwrap().wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let slow: f64 = std::env::var("SLOW").map_or(f64::MAX, |s| s.parse().unwrap());
    let counts = || env.choosers().first().map_or((0, 0, [0.0; 6]), |c| (c.borrow().runs, c.borrow().read, c.borrow().spent));
    let (mut keys, mut lists, mut taught, mut first, mut longest) = (0usize, 0usize, 0usize, 0usize, 0f64);
    let mut times: Vec<f32> = Vec::new();
    // what somebody would have waited whose key had come when the step before it had just begun
    let (mut felt, mut step): (Vec<f32>, f64) = (Vec::new(), 0.0);
    let mut s = &sessions[0];
    while Instant::now() < end {
        if r.below(12) == 0 {
            s = &sessions[r.below(3)];
        }
        let mut press = |r: &mut Random, code: u32, mask: u32| {
            let before = counts();
            let t = Instant::now();
            s.process_key(KeyEvent::new(code, mask));
            let processed = t.elapsed().as_secs_f64() * 1e3;
            let c = s.context();
            let ms = t.elapsed().as_secs_f64() * 1e3;
            if ms > slow {
                let after = counts();
                let part = |i: usize| (after.2[i] - before.2[i]) * 1e3;
                println!(
                    "slow {ms:.2}: key {code:x} input {}; context {:.2} search {:.2} guess {:.2} collect {:.2} rate {:.2} make {:.2}, else {:.2}, asking {:.2}; {} runs {} tokens",
                    s.active().input_len(), part(4), part(0), part(5), part(1), part(2), part(3),
                    processed - (0..6).map(part).sum::<f64>(), ms - processed, after.0 - before.0, after.1 - before.1
                );
            }
            times.push(ms as f32);
            felt.push((ms + step) as f32);
            longest = longest.max(ms);
            keys += 1;
            if let Some(m) = &c.menu {
                assert!(!m.candidates.is_empty(), "an empty page");
                for c in m.candidates.iter() {
                    assert!(!c.text().is_empty(), "an empty candidate");
                }
            }
            step = 0.0;
            for _ in 0..[0, 1, 2, 100][r.below(4)] {
                let t = Instant::now();
                if !s.prepare() {
                    step = 0.0;
                    break;
                }
                step = t.elapsed().as_secs_f64() * 1e3;
            }
        };
        let dice = r.below(1 << 20);
        match r.below(20) {
            0..=6 => WORDS[r.below(WORDS.len())].bytes().for_each(|b| press(&mut r, b as u32, 0)),
            7 | 8 => {
                // one letter goes wrong
                let mut word = WORDS[r.below(WORDS.len())].as_bytes().to_vec();
                let at = r.below(word.len());
                match r.below(4) {
                    0 => _ = word.remove(at),
                    1 => word.insert(at, b'a' + dice as u8 % 26),
                    2 => word[at] = b'a' + dice as u8 % 26,
                    _ => {
                        let to = dice % word.len();
                        word.swap(at, to);
                    }
                }
                word.into_iter().for_each(|b| press(&mut r, b as u32, 0));
            }
            9 => press(&mut r, b'a' as u32 + dice as u32 % 26, 0),
            10 | 11 => (0..=r.below(4)).for_each(|_| press(&mut r, key::XK_BackSpace, 0)),
            12 => press(&mut r, [key::XK_Page_Down, key::XK_Page_Up, key::XK_Down, key::XK_Up][dice % 4], 0),
            13 => press(&mut r, [key::XK_Left, key::XK_Right, key::XK_Home, key::XK_End][dice % 4], 0),
            14 => press(&mut r, key::XK_Delete, key::CONTROL),
            15 => press(&mut r, [key::XK_Escape, key::XK_Return][dice % 2], 0),
            16 => {
                let text = TEXTS[r.below(TEXTS.len())];
                if !s.active().is_composing() {
                    s.set_text_before((r.below(5) > 0).then_some(text));
                }
            }
            _ => press(&mut r, b' ' as u32 + [0, 17 + dice as u32 / 2 % 5][dice % 2], 0),
        }
        // all candidates for the last part of the input
        let e = s.active();
        let segment = e.composition.borrow().last().cloned();
        if let Some(seg) = segment.filter(|_| r.below(8) == 0) {
            let mut seen = HashSet::new();
            for i in 0..200 {
                let Some(c) = seg.candidate_at(i) else { break };
                assert!(seen.insert(c.text().to_string()), "the same candidate twice");
                assert!(c.start.get() < c.end.get() && c.end.get() <= e.input_len(), "a candidate for {}..{}", c.start.get(), c.end.get());
            }
            lists += 1;
        }
        // what is chosen for some letters in some place is the first one there the next time
        if r.below(25) == 0 {
            let (text, word) = (TEXTS[r.below(TEXTS.len())], WORDS[r.below(WORDS.len())]);
            let ask = |s: &Session| {
                s.clear_composition();
                let _ = s.take_commit();
                s.set_text_before(Some(text));
                while s.prepare() {}
                for b in word.bytes() {
                    s.process_key(KeyEvent::new(b as u32, 0));
                    while s.prepare() {}
                }
                s.active().composition.borrow().last().cloned()
            };
            if let Some(seg) = ask(s) {
                let i = r.below(12);
                if let Some(c) = seg.candidate_at(i).filter(|c| c.end.get() == s.active().input_len()) {
                    let wanted = c.text().to_string();
                    s.active().select(i);
                    let _ = s.commit_composition();
                    let _ = s.take_commit();
                    taught += 1;
                    let again = ask(s).and_then(|seg| Some(seg.candidate_at(0)?.text().to_string()));
                    first += (again.as_deref() == Some(&wanted)) as usize;
                    if std::env::var("SHOW").is_ok() && again.as_deref() != Some(&wanted) {
                        println!("after '{text}', {word}: wanted {wanted}, number {i}, a {:?}; first is now {again:?}", c.ty.get());
                    }
                }
            }
            s.clear_composition();
            let _ = s.take_commit();
        }
    }
    times.sort_by(f32::total_cmp);
    felt.sort_by(f32::total_cmp);
    println!(
        "seed {}: {keys} keys, {lists} lists without a fault; chosen once, first the next time: {first} of {taught}; 99% {:.2} ms, 99.9% {:.2}, longest {longest:.2}; with the step before it 99% {:.2}, 99.9% {:.2}, longest {:.2}",
        a[4],
        times[times.len() * 99 / 100],
        times[times.len() * 999 / 1000],
        felt[felt.len() * 99 / 100],
        felt[felt.len() * 999 / 1000],
        felt[felt.len() - 1]
    );
}
