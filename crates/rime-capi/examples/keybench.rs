// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Time per key of the engine by itself, and where it goes. Makes the calls that a front end makes
//! for each key, like `oracle bench`.
//!   keybench <shared dir> <user dir> <schema> <keys file> <seconds> [profile [group]]
//! On Unix `profile` adds a table of functions by the time spent in them.
#[path = "../../../tools/oracle/src/keys.rs"]
mod keys;
use rime_core::env::Env;
use rime_core::key::KeyEvent;
use rime_core::session::Session;
use rime_levers::{Deployer, Traits};
use std::alloc::{GlobalAlloc, Layout, System};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// Counts allocations.
struct Counting;
static COUNT: AtomicU64 = AtomicU64::new(0);
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        COUNT.store(COUNT.load(Relaxed) + 1, Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        COUNT.store(COUNT.load(Relaxed) + 1, Relaxed);
        unsafe { System.realloc(p, l, n) }
    }
}
#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn key(s: &Session, code: i32, mask: i32) -> (u64, u64) {
    let t0 = Instant::now();
    s.process_key(KeyEvent::new(code as u32, mask as u32));
    let t1 = t0.elapsed();
    s.take_commit_with(|t| {
        std::hint::black_box(t.len());
    });
    // the second time nothing has changed
    for _ in 0..1 {
        std::hint::black_box(s.status_bits());
        let c = s.context();
        if let Some(m) = &c.menu {
            for x in &m.candidates {
                x.with_text(|t| std::hint::black_box(t.len()));
                x.with_comment(|t| std::hint::black_box(t.len()));
            }
        }
        std::hint::black_box(&c);
    }
    (t1.as_nanos() as u64, t0.elapsed().as_nanos() as u64)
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
    let only = a.get(6);
    let mut groups: Vec<(String, Vec<Vec<(i32, i32)>>, Vec<u64>, Vec<u64>)> = Vec::new();
    for l in std::fs::read_to_string(&a[3]).unwrap().lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let (g, k) = l.split_once('\t').unwrap();
        if only.is_some_and(|o| o != g) {
            continue;
        }
        if groups.last().is_none_or(|x| x.0 != g) {
            groups.push((g.into(), vec![], vec![], vec![]));
        }
        groups.last_mut().unwrap().1.push(keys::parse(k));
    }
    let run = |groups: &mut Vec<(String, Vec<Vec<(i32, i32)>>, Vec<u64>, Vec<u64>)>, time: Duration| {
        let begin = Instant::now();
        while begin.elapsed() < time {
            for (_, cases, process, all) in groups.iter_mut() {
                for c in cases.iter() {
                    for &(code, mask) in c {
                        let (p, t) = key(&s, code, mask);
                        process.push(p);
                        all.push(t);
                    }
                    s.clear_composition();
                }
            }
        }
    };
    if a.get(5).is_some_and(|p| p == "keys") {
        by_position(&s, &groups);
        return;
    }
    let time = Duration::from_secs_f64(a[4].parse().unwrap());
    run(&mut groups, Duration::from_millis(200)); // warm up
    groups.iter_mut().for_each(|g| (g.2.clear(), g.3.clear()).0);
    #[cfg(unix)]
    let guard = (a.get(5).is_some_and(|p| p == "profile")).then(|| pprof::ProfilerGuardBuilder::default().frequency(997).build().unwrap());
    run(&mut groups, time);
    #[cfg(unix)]
    if let Some(g) = guard {
        report(&g.report().build().unwrap());
    }
    println!("group\tkeys\tmean us\tp50\tp90\tp99\tmax\t| process_key mean");
    for (g, _, process, all) in &mut groups {
        let mean = |v: &Vec<u64>| v.iter().sum::<u64>() as f64 / v.len() as f64 / 1e3;
        let (p, m) = (mean(process), mean(all));
        all.sort_unstable();
        let q = |x: f64| all[((all.len() - 1) as f64 * x) as usize] as f64 / 1e3;
        println!("{g}\t{}\t{m:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.1}\t| {p:.2}", all.len(), q(0.5), q(0.9), q(0.99), q(1.0));
    }
}

/// Each key of each input by itself: median time and allocations, in process_key and in the calls after it.
fn by_position(s: &Session, groups: &[(String, Vec<Vec<(i32, i32)>>, Vec<u64>, Vec<u64>)]) {
    for (g, cases, _, _) in groups {
        for c in cases {
            let mut t: Vec<Vec<(u64, u64, u64)>> = vec![vec![]; c.len()];
            for _ in 0..300 {
                for (i, &(code, mask)) in c.iter().enumerate() {
                    let n = COUNT.load(Relaxed);
                    let (p, all) = key(s, code, mask);
                    t[i].push((p, all - p, COUNT.load(Relaxed) - n));
                }
                s.clear_composition();
            }
            print!("{g}\t");
            for (i, v) in t.iter_mut().enumerate() {
                let mid = |f: fn(&(u64, u64, u64)) -> u64, v: &mut Vec<(u64, u64, u64)>| { v.sort_by_key(f); f(&v[v.len() / 2]) };
                let (p, r, n) = (mid(|x| x.0, v), mid(|x| x.1, v), mid(|x| x.2, v));
                let name = if (33..127).contains(&c[i].0) { (c[i].0 as u8 as char).to_string() } else { format!("{:x}", c[i].0) };
                print!("{name} {:.2}+{:.2} ({n})  ", p as f64 / 1e3, r as f64 / 1e3);
            }
            println!();
        }
    }
}

/// Functions by their own time and with everything they call, and the lines that take most.
#[cfg(unix)]
fn report(r: &pprof::Report) {
    use std::collections::{HashMap, HashSet};
    let (mut own, mut with, mut lines, mut total) = (HashMap::new(), HashMap::new(), HashMap::new(), 0isize);
    let short = |s: &pprof::Symbol| {
        let n = s.name();
        let n = n.rsplit_once("::h").filter(|x| x.1.len() == 16).map_or(n.as_str(), |x| x.0).to_string();
        n
    };
    for (frames, &n) in &r.data {
        total += n;
        let all: Vec<&pprof::Symbol> = frames.frames.iter().flatten().collect();
        if let Some(f) = all.first() {
            *own.entry(short(f)).or_insert(0) += n;
        }
        // the innermost line that is in one of our crates
        if let Some(f) = all.iter().find(|f| f.filename().contains("/crates/")) {
            let file = f.filename().rsplit("/crates/").next().unwrap_or("").to_string();
            *lines.entry(format!("{file}:{} {}", f.lineno(), short(f))).or_insert(0) += n;
        }
        for f in all.iter().map(|f| short(f)).collect::<HashSet<_>>() {
            *with.entry(f).or_insert(0) += n;
        }
    }
    for (title, m, count) in [("own time", own, 45), ("with callees", with, 70), ("lines", lines, 60)] {
        let mut v: Vec<_> = m.into_iter().collect();
        v.sort_by_key(|x| -x.1);
        println!("---- {title} ({total} samples)");
        for (f, n) in v.iter().take(count) {
            println!("{:5.1}%  {f}", *n as f64 * 100.0 / total as f64);
        }
    }
}
