// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Shows the candidates for some input after some text, and how long that took.
//!   smart <shared dir> <user dir> <schema> <file of lines "text before<TAB>keys[<TAB>what comes first or is committed]"> [candidates]
#[path = "../../../tools/oracle/src/keys.rs"]
mod keys;
use rime_core::env::Env;
use rime_core::key::KeyEvent;
use rime_core::session::Session;
use rime_levers::{Deployer, Traits};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

/// What the server does between two keys. Collects how long each step takes in ms.
fn ready(s: &Session, steps: &mut Vec<f64>) {
    loop {
        let began = Instant::now();
        let more = s.prepare();
        steps.push(began.elapsed().as_secs_f64() * 1e3);
        if !more {
            break;
        }
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let abs = |s: &str| std::path::absolute(PathBuf::from(s)).unwrap();
    let traits = Traits { shared_data_dir: abs(&a[0]), user_data_dir: abs(&a[1]), ..Default::default() };
    let mut d = Deployer::new(traits).with_logger(|m| eprintln!("{m}"));
    d.start_maintenance(false, |_, _| {});
    d.join_maintenance_thread();
    let t = Instant::now();
    let env = Env::new(d.dirs.clone(), |m| eprintln!("{m}"));
    let s = Session::new(&env, Rc::new(|_, _| {}));
    s.select_schema(&a[2]);
    println!("first session {:.2} ms", t.elapsed().as_secs_f64() * 1e3);
    let t = Instant::now();
    s.warm_up();
    println!("warming up {:.2} ms", t.elapsed().as_secs_f64() * 1e3);
    let t = Instant::now();
    let s = Session::new(&env, Rc::new(|_, _| {}));
    s.select_schema(&a[2]);
    println!("another session {:.2} ms", t.elapsed().as_secs_f64() * 1e3);
    let (mut asked, mut wrong) = (0, 0);
    let count = a.get(4).map_or(10, |n| n.parse().unwrap());
    let (mut times, mut steps) = (Vec::new(), Vec::new());
    let slow: f64 = std::env::var("SLOW").map_or(f64::MAX, |s| s.parse().unwrap());
    let counts = || env.choosers().first().map_or((0, 0, [0.0; 6]), |c| (c.borrow().runs, c.borrow().read, c.borrow().spent));
    for l in std::fs::read_to_string(&a[3]).unwrap().lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let mut f = l.split('\t');
        let (before, k, wanted) = (f.next().unwrap(), f.next().unwrap(), f.next());
        s.set_text_before(Some(before));
        ready(&s, &mut steps);
        let mut out = String::new();
        for (code, mask) in keys::parse(k) {
            let before_key = counts();
            let t = Instant::now();
            s.process_key(KeyEvent::new(code as u32, mask as u32));
            let processed = t.elapsed().as_secs_f64() * 1e3;
            let c = s.context();
            times.push(t.elapsed().as_secs_f64() * 1e3);
            if *times.last().unwrap() > slow {
                let after = counts();
                let parts: Vec<String> = (0..6).map(|i| format!("{:.2}", (after.2[i] - before_key.2[i]) * 1e3)).collect();
                println!(
                    "  {:.2} ms, {processed:.2} before asking for candidates ({}), {} runs, {} tokens: {}",
                    times.last().unwrap(),
                    parts.join(" "),
                    after.0 - before_key.0,
                    after.1 - before_key.1,
                    c.preedit.as_ref().map_or("", |p| p.text.as_str())
                );
            }
            out.clear();
            if let Some(m) = &c.menu {
                out = m.candidates.iter().map(|c| c.text().to_string()).collect::<Vec<_>>().join(" ");
            }
            if std::env::var("SHOW").is_ok() {
                // what the window would show after each key
                let comment = |c: &rime_core::candidate::CandRef| if c.comment().is_empty() { String::new() } else { format!("({})", c.comment()) };
                let list: Vec<String> = c.menu.iter().flat_map(|m| &m.candidates).map(|c| format!("{}{}", c.text(), comment(c))).collect();
                println!("    [{}] {}", c.preedit.as_ref().map_or("", |p| p.text.as_str()), list.join(" "));
            }
            ready(&s, &mut steps);
        }
        let e = s.active();
        let segment = e.composition.borrow().last().cloned();
        let more: Vec<String> = segment
            .map(|s| (0..count).filter_map(|i| s.candidate_at(i)).map(|c| c.text().to_string()).collect())
            .unwrap_or_default();
        let commit = s.take_commit();
        if let Some(w) = wanted {
            let got = commit.as_deref().or(more.first().map(|c| c.as_str())).unwrap_or("");
            asked += 1;
            if got != w {
                wrong += 1;
                println!("WRONG: {before}|{k} should be {w}, not {got}");
            }
        }
        let commit = commit.map(|t| format!("[{t}] ")).unwrap_or_default();
        println!("{before}|{k}: {commit}{}", if more.is_empty() { out } else { more.join(" ") });
        s.clear_composition();
    }
    if asked > 0 {
        println!("{asked} answers were known, {wrong} came out differently");
    }
    let e = s.active();
    if let Some(c) = e.env.choosers().first() {
        let c = c.borrow();
        let n = times.len() as f64;
        println!(
            "per key: {:.2} runs for {:.1} tokens; in advance {:.2} runs for {:.1} tokens",
            c.runs as f64 / n,
            c.read as f64 / n,
            c.runs_ahead as f64 / n,
            c.read_ahead as f64 / n
        );
        let parts = ["searching", "collecting", "rating", "making", "context", "guessing"];
        let parts: Vec<String> = parts.iter().zip(c.spent).map(|(p, s)| format!("{p} {:.3}", s * 1e3 / n)).collect();
        println!("ms per key: {}", parts.join(", "));
        println!("the model had to forget something {} times", c.cleared());
    }
    steps.sort_by(f64::total_cmp);
    println!("{} steps between keys: 99% {:.2} ms, longest {:.2}", steps.len(), steps[(steps.len() - 1) * 99 / 100], steps[steps.len() - 1]);
    times.sort_by(f64::total_cmp);
    let q = |p: f64| times[((times.len() - 1) as f64 * p) as usize];
    if let Ok(s) = std::fs::read_to_string("/proc/self/status") {
        let of = |key: &str| s.lines().find_map(|l| l.strip_prefix(key)).map_or(0, |v| v.trim_matches(|c: char| !c.is_ascii_digit()).parse::<u64>().unwrap_or(0) / 1024);
        println!("memory: {} MB of its own, {} MB of files", of("RssAnon:"), of("RssFile:"));
    }
    println!("mean {:.2} ms", times.iter().sum::<f64>() / times.len() as f64);
    println!("{} keys: median {:.2} ms, 90% {:.2}, 99% {:.2}, longest {:.2}", times.len(), q(0.5), q(0.9), q(0.99), q(1.0));
}
