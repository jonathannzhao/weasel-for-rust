// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Time per key for 'a'..'z' through all processors and segmentors of a deployed schema, without
//! translators and filters.
//!
//!   cargo run --release --example keys_bench -- <directory with deployed schemas> [schema] [rounds]
use rime_config::{Config, DataDirs, Item};
use rime_core::composition::Composition;
use rime_core::engine::{Engine, Sink, Ticket};
use rime_core::env::Env;
use rime_core::gear;
use rime_core::key::{KeyEvent, XK_Escape};
use rime_core::schema::Schema;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::hint::black_box;
use std::rc::Rc;
use std::time::Instant;

/// The heap of the process, with a counter.
struct Counting;
thread_local!(static ALLOCATIONS: Cell<usize> = const { Cell::new(0) });
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCATIONS.try_with(|n| n.set(n.get() + 1));
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        unsafe { System.dealloc(p, layout) }
    }
    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let _ = ALLOCATIONS.try_with(|n| n.set(n.get() + 1));
        unsafe { System.realloc(p, layout, size) }
    }
}
#[global_allocator]
static HEAP: Counting = Counting;

struct Quiet;
impl Sink for Quiet {
    fn commit(&self, _: &str) {}
    fn message(&self, _: &str, _: &str) {}
}

/// Nanoseconds and heap allocations per key, best of several runs.
fn time(rounds: usize, keys: usize, mut f: impl FnMut()) -> (f64, f64) {
    let mut best = (f64::MAX, f64::MAX);
    let keys = (rounds * keys) as f64;
    for _ in 0..9 {
        let before = ALLOCATIONS.get();
        let start = Instant::now();
        for _ in 0..rounds {
            f();
        }
        let ns = start.elapsed().as_nanos() as f64 / keys;
        best = (best.0.min(ns), best.1.min((ALLOCATIONS.get() - before) as f64 / keys));
    }
    best
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let build = std::path::absolute(args.first().expect("usage: <build dir> [schema] [rounds]")).unwrap();
    let id = args.get(1).map_or("luna_pinyin", String::as_str);
    let rounds = args.get(2).map_or(20000, |n| n.parse().expect("a number"));

    let mut config = Config::load(&build.join(format!("{id}.schema.yaml"))).expect("the schema has been deployed");
    config.set_item("engine/translators", Item::from(Vec::new()));
    config.set_item("engine/filters", Item::from(Vec::new()));
    let schema = Rc::new(Schema::new(id, Some(config)));
    // the engine keeps a user dictionary and its state; nothing else may be written
    let user = std::env::temp_dir().join(format!("keys_bench_{}", std::process::id()));
    let dirs = DataDirs { shared: user.clone(), user: user.clone(), prebuilt: user.clone(), staging: build };
    // there will be complaints about dictionaries, but none is needed here
    let engine = Engine::new(Env::new(dirs, |_| {}), Rc::new(Quiet));
    engine.apply_schema(schema.clone());

    let names = |key: &str| -> Vec<String> {
        schema.config.get_list(key).unwrap_or_default().iter().filter_map(|i| i.as_str().map(str::to_string)).collect()
    };

    let letters: Vec<KeyEvent> = ('a'..='z').map(|c| KeyEvent::new(c as u32, 0)).collect();
    let escape = KeyEvent::new(XK_Escape, 0);
    let (escape_ns, _) = time(rounds, 1, || {
        engine.process_key(&letters[0]);
        engine.process_key(&escape);
    });
    println!("{id}, best of 9 x {rounds} rounds:");
    println!("  one letter and Escape: {escape_ns:.0} ns");
    // the whole path: processors, input, segmentors, one empty menu per key
    let show = |name: &str, (ns, allocations): (f64, f64)| println!("  {name}: {ns:.0} ns per key, {allocations:.1} heap allocations");
    let whole = time(rounds, 27, || {
        for k in &letters {
            black_box(engine.process_key(k));
        }
        engine.process_key(&escape);
    });
    show("WHOLE PATH, a..z in one composition, then Escape", whole);
    let words = time(rounds, 26 + 6, || {
        for word in letters.chunks(5) {
            for k in word {
                black_box(engine.process_key(k));
            }
            engine.process_key(&escape);
        }
    });
    show("WHOLE PATH, words of 5 letters, each with Escape", words);

    // every processor on its own, with 13 letters composed; keys that change the input are left out
    for name in names("engine/processors") {
        if name.starts_with("speller") || name.ends_with("editor") {
            continue;
        }
        let p = gear::create_processor(&Ticket::new(&engine, "processor", &name)).expect(&name);
        engine.set_input("zhongguorenmi");
        let (ns, _) = time(rounds, 26, || {
            for k in &letters {
                black_box(p.process_key_event(&engine, black_box(k)));
            }
        });
        println!("  {name}: {ns:.1} ns");
        engine.clear();
    }
    // the segmentors in their order while a text grows letter by letter; each line adds one of them
    let segmentors: Vec<_> = names("engine/segmentors")
        .into_iter()
        .map(|n| (gear::create_segmentor(&Ticket::new(&engine, "segmentor", &n)).expect(&n), n))
        .collect();
    for text in ["zhongguo", "womenxuyaobazhegewentijiejuediao"] {
        let mut previous = 0.0;
        for count in 0..=segmentors.len() {
            let mut comp = Composition::default();
            let (ns, _) = time(rounds, text.len(), || {
                for n in 1..=text.len() {
                    comp.reset(&text[..n]);
                    for (s, _) in &segmentors[..count] {
                        if !s.proceed(&engine, &mut comp) {
                            break;
                        }
                    }
                }
                comp.clear();
                comp.reset("");
            });
            let name = count.checked_sub(1).map_or("Composition::reset", |i| &segmentors[i].1);
            println!("  up to {} letters, {name}: +{:.1} ns", text.len(), ns - previous);
            previous = ns;
        }
    }
    // What a schema costs before the first key: every window of an application has a session of its
    // own. Measured last and in an engine of its own, because an engine forgets the listeners of
    // dropped components only when it changes schemas, and calls them all until then.
    let spare = Engine::new(engine.env.clone(), Rc::new(Quiet));
    spare.apply_schema(schema.clone());
    let (creation, _) = time((rounds / 100).max(1), 1, || {
        for n in names("engine/processors") {
            black_box(gear::create_processor(&Ticket::new(&spare, "processor", &n)));
        }
        for n in names("engine/segmentors") {
            black_box(gear::create_segmentor(&Ticket::new(&spare, "segmentor", &n)));
        }
    });
    println!("  creating all processors and segmentors: {:.1} us", creation / 1000.0);
    drop((segmentors, spare, engine));
    let _ = std::fs::remove_dir_all(&user);
}
