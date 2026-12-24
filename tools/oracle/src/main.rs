// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Drives a librime-compatible DLL with scripted keys; measures time per key and
//! records everything a frontend can see, for key-by-key comparison of two engines.
mod api;
mod keys;
mod prof;
mod typist;
use api::*;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Instant;

struct Args {
    map: std::collections::HashMap<String, String>,
}
impl Args {
    fn get(&self, k: &str) -> &str {
        self.map.get(k).unwrap_or_else(|| panic!("missing --{k}"))
    }
    fn opt(&self, k: &str, d: &str) -> String {
        self.map.get(k).cloned().unwrap_or_else(|| d.to_string())
    }
    fn path(&self, k: &str) -> PathBuf {
        std::path::absolute(self.get(k)).unwrap()
    }
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\t' => o.push_str("\\t"),
            '|' => o.push_str("\\p"),
            c => o.push(c),
        }
    }
    o
}

/// One line per key: everything visible to a frontend.
fn dump(e: &Engine, sid: SessionId, handled: bool, out: &mut String) {
    let api = e.api;
    write!(out, "{}", handled as u8).unwrap();
    let mut c: Commit = init();
    if (api.get_commit)(sid, &mut c) != 0 {
        write!(out, "\tC={}", esc(&cstr(c.text))).unwrap();
        (api.free_commit)(&mut c);
    }
    let mut s: Status = init();
    if (api.get_status)(sid, &mut s) != 0 {
        write!(
            out,
            "\tS={}:{}{}{}{}{}{}{}",
            esc(&cstr(s.schema_id)),
            s.is_disabled,
            s.is_composing,
            s.is_ascii_mode,
            s.is_full_shape,
            s.is_simplified,
            s.is_traditional,
            s.is_ascii_punct
        )
        .unwrap();
        (api.free_status)(&mut s);
    }
    let input = (api.get_input)(sid);
    write!(out, "\tI={}@{}", esc(&cstr(input)), (api.get_caret_pos)(sid)).unwrap();
    let mut x: Context = init();
    if (api.get_context)(sid, &mut x) != 0 {
        let p = &x.composition;
        write!(
            out,
            "\tP={}|{},{},{},{}",
            esc(&cstr(p.preedit)),
            p.length,
            p.cursor_pos,
            p.sel_start,
            p.sel_end
        )
        .unwrap();
        write!(out, "\tV={}", esc(&cstr(x.commit_text_preview))).unwrap();
        let m = &x.menu;
        write!(
            out,
            "\tM={},{},{},{},{}|{}",
            m.page_size,
            m.page_no,
            m.is_last_page,
            m.highlighted_candidate_index,
            m.num_candidates,
            esc(&cstr(m.select_keys))
        )
        .unwrap();
        for i in 0..m.num_candidates as usize {
            let c = unsafe { &*m.candidates.add(i) };
            write!(out, "|{}", esc(&cstr(c.text))).unwrap();
            if !c.comment.is_null() {
                write!(out, "\\c{}", esc(&cstr(c.comment))).unwrap();
            }
        }
        if !x.select_labels.is_null() {
            write!(out, "\tL=").unwrap();
            for i in 0..m.page_size as usize {
                write!(out, "{}|", esc(&cstr(unsafe { *x.select_labels.add(i) }))).unwrap();
            }
        }
        (api.free_context)(&mut x);
    }
    out.push('\n');
}

/// The time stamp counter: reading the clock of the system costs as much as a part of what is measured.
fn ticks() -> u64 {
    unsafe { std::arch::x86_64::_rdtsc() }
}
/// Nanoseconds per tick.
fn tick_length() -> f64 {
    let (t, c) = (Instant::now(), ticks());
    while t.elapsed().as_millis() < 60 {}
    t.elapsed().as_nanos() as f64 / (ticks() - c) as f64
}

/// The exact set of calls WeaselServer makes for one key: process_key, then
/// commit/status/context for the reply, then status/context again for its own panel.
fn weasel_key(e: &Engine, sid: SessionId, code: i32, mask: i32) -> (u64, u64) {
    let api = e.api;
    let t0 = ticks();
    (api.process_key)(sid, code, mask);
    let t1 = ticks();
    let mut c: Commit = init();
    if (api.get_commit)(sid, &mut c) != 0 {
        (api.free_commit)(&mut c);
    }
    for _ in 0..2 {
        let mut s: Status = init();
        if (api.get_status)(sid, &mut s) != 0 {
            (api.free_status)(&mut s);
        }
        let mut x: Context = init();
        if (api.get_context)(sid, &mut x) != 0 {
            (api.free_context)(&mut x);
        }
    }
    let t2 = ticks();
    (t1 - t0, t2 - t0)
}

fn pct(v: &mut [u64], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_unstable();
    v[(((v.len() - 1) as f64) * p).round() as usize] as f64 / 1000.0
}

fn read_cases(path: &str) -> Vec<(String, String)> {
    // `group<TAB>keys` per line; `#` starts a comment line.
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| match l.split_once('\t') {
            Some((g, k)) => (g.to_string(), k.to_string()),
            None => ("all".to_string(), l.to_string()),
        })
        .collect()
}

fn main() {
    let mut it = std::env::args().skip(1);
    let cmd = it.next().expect("command: bench | record | deploy");
    let mut map = std::collections::HashMap::new();
    while let Some(k) = it.next() {
        let k = k.strip_prefix("--").expect("options look like --name value").to_string();
        map.insert(k, it.next().expect("option value"));
    }
    let a = Args { map };
    if cmd == "typist" {
        let keys = typist::Typist::new(a.get("seed").parse().unwrap()).write(a.opt("inputs", "300").parse().unwrap());
        return std::fs::write(a.get("out"), keys).unwrap();
    }
    let user = a.path("user");
    let log_dir = std::path::absolute(a.opt("log", &user.join("log").to_string_lossy())).unwrap();
    std::fs::create_dir_all(&log_dir).unwrap();
    let t = Instant::now();
    let e = Engine::load(&a.path("dll"), &a.path("shared"), &user, &log_dir);
    let load_ms = t.elapsed().as_secs_f64() * 1e3;
    let api = e.api;

    if cmd == "deploy" {
        // Full rebuild from source into an empty staging directory.
        let build = user.join("build");
        if build.exists() {
            std::fs::remove_dir_all(&build).unwrap();
        }
        let t = Instant::now();
        (api.initialize)(std::ptr::null_mut());
        let started = (api.start_maintenance)(1);
        (api.join_maintenance_thread)();
        println!(
            "librime {}  full deploy: started={started} {:.0} ms",
            e.version(),
            t.elapsed().as_secs_f64() * 1e3
        );
        for (_, ty, v) in NOTIFY.lock().unwrap().iter() {
            println!("  notify {ty}={v}");
        }
        (api.finalize)();
        return;
    }

    let t = Instant::now();
    (api.initialize)(std::ptr::null_mut());
    let started = (api.start_maintenance)(0);
    if started != 0 {
        (api.join_maintenance_thread)();
    }
    let init_ms = t.elapsed().as_secs_f64() * 1e3;
    let schema = std::ffi::CString::new(a.opt("schema", "luna_pinyin_simp")).unwrap();
    let t = Instant::now();
    let sid = (api.create_session)();
    let ok = (api.select_schema)(sid, schema.as_ptr());
    let session_ms = t.elapsed().as_secs_f64() * 1e3;
    eprintln!(
        "librime {}  load {load_ms:.1} ms, initialize+check {init_ms:.1} ms (maintenance={started}), first session {session_ms:.1} ms, schema ok={ok}",
        e.version()
    );
    let cases = read_cases(a.get("keys"));

    match cmd.as_str() {
        "bench" => {
            // an engine that is given nothing to do is fast as well: most keys must lead to candidates
            let (mut keys, mut answered) = (0, 0);
            for (_, k) in &cases {
                for (code, mask) in keys::parse(k) {
                    (api.process_key)(sid, code, mask);
                    let mut x: Context = init();
                    if (api.get_context)(sid, &mut x) != 0 {
                        answered += (x.menu.num_candidates > 0) as usize;
                        (api.free_context)(&mut x);
                    }
                    keys += 1;
                }
                (api.clear_composition)(sid);
            }
            println!("candidates after {answered} of {keys} keys");
            assert!(answered * 2 > keys, "nothing is measured here: is the schema there?");
            let repeat: usize = a.opt("repeat", "3").parse().unwrap();
            let ns = tick_length();
            // group -> (process_key ns, all calls ns)
            let mut groups: Vec<(String, Vec<u64>, Vec<u64>, Vec<u64>)> = Vec::new();
            let sampler = a.map.get("profile").map(|_| prof::Sampler::start(&a.path("dll").file_name().unwrap().to_string_lossy()));
            for r in 0..repeat {
                for (g, k) in &cases {
                    let gi = match groups.iter().position(|x| &x.0 == g) {
                        Some(i) => i,
                        None => {
                            groups.push((g.clone(), vec![], vec![], vec![]));
                            groups.len() - 1
                        }
                    };
                    let mut worst = 0;
                    for (code, mask) in keys::parse(k) {
                        let (p, all) = weasel_key(&e, sid, code, mask);
                        let (p, all) = ((p as f64 * ns) as u64, (all as f64 * ns) as u64);
                        worst = worst.max(all);
                        if r > 0 || repeat == 1 {
                            groups[gi].1.push(p);
                            groups[gi].2.push(all);
                        }
                    }
                    if r > 0 || repeat == 1 {
                        groups[gi].3.push(worst);
                    }
                    (api.clear_composition)(sid);
                }
            }
            if let Some(s) = sampler {
                s.finish(a.get("profile"));
            }
            println!("group\tkeys\tmean_us\tp50_us\tp90_us\tp99_us\tmax_us\t|process_key mean\tp50\t|worst key per input, mean");
            for (g, p, all, worst) in &mut groups {
                let mean = |v: &Vec<u64>| v.iter().sum::<u64>() as f64 / v.len().max(1) as f64 / 1e3;
                println!(
                    "{g}\t{}\t{:.1}\t{:.1}\t{:.1}\t{:.1}\t{:.1}\t|{:.1}\t{:.1}\t|{:.1}",
                    all.len(),
                    mean(all),
                    pct(all, 0.5),
                    pct(all, 0.9),
                    pct(all, 0.99),
                    pct(all, 1.0),
                    mean(p),
                    pct(p, 0.5),
                    mean(worst)
                );
            }
        }
        "record" => {
            let mut out = String::new();
            for (g, k) in &cases {
                writeln!(out, "## {g}\t{k}").unwrap();
                for (code, mask) in keys::parse(k) {
                    let h = (api.process_key)(sid, code, mask) != 0;
                    write!(out, "{code:x}/{mask:x}\t").unwrap();
                    dump(&e, sid, h, &mut out);
                }
                (api.clear_composition)(sid);
            }
            std::fs::write(a.get("out"), out).unwrap();
            println!("recorded {} inputs", cases.len());
        }
        _ => panic!("unknown command {cmd}"),
    }
    (api.destroy_session)(sid);
    (api.finalize)();
}
