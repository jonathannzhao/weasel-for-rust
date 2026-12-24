// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Types random phonetic input into the official engine and compares what the script translator
//! of this crate finds for the same input, key by key.
//!   parity <rime.dll> <shared dir> <official user dir> <my user dir> <schema> <seed> <seconds> [private]
//! The official user dir must have been deployed; the other one is prepared here.
#[path = "../../../tools/oracle/src/api.rs"]
mod api;
use rime_core::composition::Segment;
use rime_core::engine::{Engine, Sink, Ticket};
use rime_core::env::Env;
use rime_core::sym::Sym;
use rime_dict::compile::*;
use rime_dict::source::DictHeader;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

struct Quiet;
impl Sink for Quiet {
    fn commit(&self, _: &str) {}
    fn message(&self, _: &str, _: &str) {}
}

fn header(text: &str) -> Option<(DictHeader, usize)> {
    let (item, at) = rime_config::parse_header(text).ok()?;
    let s = |k: &str| item.get(k).as_str().unwrap_or("").to_string();
    let list = |k: &str| item.get(k).as_list().map(|l| l.iter().map(|i| i.as_str().unwrap_or("").to_string()).collect::<Vec<_>>());
    Some((
        DictHeader {
            name: s("name"),
            version: s("version"),
            sort: s("sort"),
            use_preset_vocabulary: item.get("use_preset_vocabulary").as_bool() == Some(true) || item.get("vocabulary").is_value(),
            vocabulary: s("vocabulary"),
            max_phrase_length: item.get("max_phrase_length").as_int().unwrap_or(0),
            min_phrase_weight: item.get("min_phrase_weight").as_double().unwrap_or(0.0),
            import_tables: list("import_tables").unwrap_or_default(),
            columns: list("columns"),
            encoder: None,
        },
        at,
    ))
}

fn prepare(shared: &Path, official: &Path, mine: &Path, schema: &str) {
    let build = mine.join("build");
    std::fs::create_dir_all(&build).unwrap();
    let mut default = rime_config::Config::load(&official.join("build/default.yaml")).expect("official build/default.yaml");
    default.set_bool("user_dict/discard_aged", true);
    default.save_to(&build.join("default.yaml"));
    let file = format!("{schema}.schema.yaml");
    std::fs::copy(official.join("build").join(&file), build.join(&file)).expect("the schema has been deployed");
    let c = rime_config::Config::load(&build.join(&file)).unwrap();
    let algebra = rime_core::gear::commons::strings(c.get_list("speller/algebra"));
    let exists = |p: PathBuf| p.exists().then_some(p);
    let env = CompileEnv {
        source: &|n| exists(shared.join(n)),
        deployed: &|n| exists(build.join(n)),
        target_dir: &build,
        parse_header: &header,
        log: &|m| eprintln!("{m}"),
    };
    let dict = c.get_string("translator/dictionary").unwrap();
    let prism = c.get_string("translator/prism").unwrap_or(dict.clone());
    compile(&env, &CompileRequest { dict: &dict, prism: &prism, packs: &[], algebra: &algebra, force: false }).unwrap();
}

struct Random(u64);
impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % n
    }
    /// Pinyin as people type it: whole syllables, abbreviations, delimiters, some typos.
    fn input(&mut self, syllables: &[String]) -> String {
        let mut s = String::new();
        let style = self.below(6);
        for i in 0..1 + self.below(if style == 5 { 14 } else { 7 }) {
            let x = &syllables[self.below(syllables.len())];
            let n = match style {
                0 | 5 => x.len(),
                1 => 1,
                2 => 1 + self.below(x.len()),
                _ if self.below(4) == 0 => 1,
                _ => x.len(),
            };
            s.push_str(&x[..n]);
            if self.below(25) == 0 {
                s.push(if self.below(2) == 0 { '\'' } else { ' ' });
            }
            if self.below(30) == 0 {
                s.insert(self.below(s.len()).max(1).min(s.len()), (b'a' + self.below(26) as u8) as char);
            }
            if i > 0 && s.len() > 60 {
                break;
            }
        }
        s.replace(' ', "'")
    }
}

type Listing = (String, Vec<(String, String)>, bool);

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let abs = |s: &str| PathBuf::from(std::path::absolute(s).unwrap());
    let (dll, shared, official, mine, schema) = (abs(&a[0]), abs(&a[1]), abs(&a[2]), abs(&a[3]), a[4].clone());
    let (seed, seconds): (u64, u64) = (a[5].parse().unwrap_or(0), a[6].parse().unwrap());
    // instead of a seed: a file with one input per line; every one is shown
    let mut given: Vec<String> = std::fs::read_to_string(&a[5]).map(|t| t.lines().rev().map(str::to_string).collect()).unwrap_or_default();
    let show_all = !given.is_empty();
    let private = a.get(7).is_some_and(|x| x == "private");
    prepare(&shared, &official, &mine, &schema);

    let dirs = rime_config::DataDirs { shared: shared.clone(), user: mine.clone(), prebuilt: shared.join("build"), staging: mine.join("build") };
    let env = Env::new(dirs, |m| eprintln!("[mine] {m}"));
    let engine: Rc<Engine> = Engine::new_passive(env.clone(), Rc::new(Quiet));
    engine.apply_schema(env.schema(&schema));
    let ticket = Ticket::new(&engine, "translator", "script_translator");
    let translator = rime_core::gear::create_translator(&ticket).unwrap();
    let dict = env.dictionary(&ticket).expect("dictionary");
    let syllables: Vec<String> = dict.primary().syllables().filter(|s| s.is_ascii()).map(str::to_string).collect();

    let log = official.join("log");
    let _ = std::fs::create_dir_all(&log);
    let rime = api::Engine::load(&dll, &shared, &official, &log);
    let mut t: api::Traits = api::init();
    let _ = &mut t;
    (rime.api.initialize)(std::ptr::null_mut());
    let id = (rime.api.create_session)();
    let name = std::ffi::CString::new(schema.clone()).unwrap();
    assert!((rime.api.select_schema)(id, name.as_ptr()) != 0, "schema");

    let theirs = || -> Listing {
        let mut c: api::Context = api::init();
        (rime.api.get_context)(id, &mut c);
        let preedit = api::cstr(c.composition.preedit);
        let n = c.menu.num_candidates as usize;
        let list = if n == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(c.menu.candidates, n) } };
        let list = list.iter().map(|x| (api::cstr(x.text), api::cstr(x.comment))).collect();
        let r = (preedit, list, c.menu.is_last_page != 0);
        (rime.api.free_context)(&mut c);
        r
    };
    let ours = |input: &str| -> Listing {
        engine.set_input(input);
        let mut seg = Segment::new(0, input.len());
        seg.tags.insert(Sym::new("abc"));
        let Some(mut t) = translator.query(&engine, input, &seg) else { return (input.into(), vec![], false) };
        let mut list = Vec::new();
        let mut preedit = String::new();
        while list.len() < 60 && !t.exhausted() {
            let c = t.peek().unwrap();
            if list.is_empty() {
                preedit = c.preedit().to_string();
                preedit.push_str(&input[c.end.get()..]);
                if c.preedit().is_empty() {
                    preedit = input.into();
                }
            }
            list.push((c.text().to_string(), c.comment().to_string()));
            t.next();
        }
        let last = t.exhausted();
        (preedit, list, last)
    };

    let mut r = Random(seed.wrapping_mul(0x9e3779b97f4a7c15) | 1);
    let begin = Instant::now();
    let (mut keys, mut inputs, mut bad, mut first_bad, mut preedit_bad) = (0u64, 0u64, 0u64, 0u64, 0u64);
    let (mut time_theirs, mut time_ours) = (Duration::ZERO, Duration::ZERO);
    let mut shown = 0;
    let mut history: Vec<String> = Vec::new();
    while begin.elapsed() < Duration::from_secs(seconds) {
        let input = if show_all {
            let Some(i) = given.pop() else { break };
            i
        } else {
            r.input(&syllables)
        };
        inputs += 1;
        history.push(input.clone());
        (rime.api.clear_composition)(id);
        for i in 1..=input.len() {
            let t0 = Instant::now();
            (rime.api.process_key)(id, input.as_bytes()[i - 1] as i32, 0);
            let b = theirs();
            let t1 = Instant::now();
            let m = ours(&input[..i]);
            time_ours += t1.elapsed();
            time_theirs += t1 - t0;
            let typed = api::cstr((rime.api.get_input)(id));
            if typed != input[..i] {
                break; // the speller did not take this key
            }
            keys += 1;
            let same = b.1 == m.1 && (b.2 == m.2 || b.1.is_empty());
            let same_first = b.1.first() == m.1.first();
            let same_preedit = b.0 == m.0;
            bad += !same as u64;
            first_bad += !same_first as u64;
            preedit_bad += !same_preedit as u64;
            if show_all && i == input.len() {
                if private {
                    let same: Vec<Vec<bool>> = b.1.iter().zip(&m.1).take(3).map(|(x, y)| x.0.chars().zip(y.0.chars()).map(|(p, q)| p == q).collect()).collect();
                    println!("{} {:24} {:?} | {:?} {:?}", if same.iter().flatten().all(|x| *x) { "  " } else { "!!" }, &input[..i], b.0, m.0, same);
                } else {
                    println!("{} {:24} {:?} {:?} | {:?} {:?}", if same { "  " } else { "!!" }, &input[..i], b.0, b.1.first(), m.0, m.1.first());
                }
            }
            if !show_all && (!same || !same_preedit) && shown < 6 {
                shown += 1;
                println!("after {:?}", &history[history.len().saturating_sub(6)..]);
                let at = b.1.iter().zip(&m.1).position(|(x, y)| x != y).unwrap_or(b.1.len().min(m.1.len()));
                println!("'{}': preedit '{}' vs '{}'; {} vs {} candidates, last {} {}; first difference at {at}", &input[..i], b.0, m.0, b.1.len(), m.1.len(), b.2, m.2);
                if !private {
                    let from = at.saturating_sub(1);
                    println!("   official {:?}", &b.1[from.min(b.1.len())..(at + 5).min(b.1.len())]);
                    println!("   mine     {:?}", &m.1[from.min(m.1.len())..(at + 5).min(m.1.len())]);
                }
            }
        }
    }
    println!(
        "{schema} seed {seed}: {inputs} inputs, {keys} keys compared; lists differ {bad}, first candidate differs {first_bad}, preedit differs {preedit_bad}; per key official {:.1} us, mine (60 candidates) {:.2} us",
        time_theirs.as_secs_f64() * 1e6 / keys as f64,
        time_ours.as_secs_f64() * 1e6 / keys as f64
    );
}
