// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What a user dictionary consists of, in numbers only: not a single word of it is shown.
use crate::contestant::Base;
use crate::typist::choices;
use rime_core::candidate::CandRef;
use rime_core::key::KeyEvent;
use rime_core::session::Session;
use rime_userdb_io::{Snapshot, Value};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

/// What people mean by common: the first page of the system dictionary, four times.
const COMMON: usize = 20;
const DEEP: usize = 3000;

fn histogram(name: &str, values: &[Value]) {
    let count = |f: &dyn Fn(&Value) -> bool| values.iter().filter(|v| f(v)).count();
    println!("{name}: {}", values.len());
    println!("  chosen (c > 0) {}, never chosen (c = 0) {}, deleted (c < 0) {}", count(&|v| v.commits > 0), count(&|v| v.commits == 0), count(&|v| v.commits < 0));
    let ranges = [(1, 1), (2, 2), (3, 9), (10, 99), (100, i32::MAX)];
    let by: Vec<String> = ranges.iter().map(|&(lo, hi)| format!("{lo}..{}: {}", if hi == i32::MAX { "".into() } else { hi.to_string() }, count(&|v| (lo..=hi).contains(&v.commits)))).collect();
    println!("  by number of choices: {}", by.join(", "));
    println!("  tick 0: {}, dee 0: {}", count(&|v| v.tick == 0), count(&|v| v.dee == 0.0));
}

/// The records of a dictionary as they are stored.
pub fn records(dictionary: &Path) -> Result<(), String> {
    let s: Snapshot = if dictionary.is_dir() { rime_userdb_io::read_leveldb(dictionary) } else { rime_userdb_io::read_text(dictionary) }.map_err(|e| e.to_string())?;
    let (mut all, mut single) = (Vec::new(), Vec::new());
    let mut syllables = BTreeSet::new();
    for (key, v) in &s.entries {
        let key = String::from_utf8_lossy(key);
        let Some((code, text)) = key.split_once('\t') else { continue };
        all.push(v);
        if code.trim_end().split(' ').count() == 1 && text.chars().count() == 1 {
            single.push(v);
            syllables.insert(code.trim_end().to_string());
        }
    }
    println!("tick {}", s.tick());
    histogram("records", &all);
    histogram("single characters", &single);
    println!("  syllables with single characters: {}", syllables.len());
    // when they were last touched, in tenths of all commits so far
    let tick = s.tick().max(1);
    for (name, list) in [("never chosen", 0), ("chosen", 1)].map(|(n, c)| (n, single.iter().filter(|v| (v.commits > 0) as i32 == c).collect::<Vec<_>>())) {
        let mut tenths = [0; 10];
        list.iter().for_each(|v| tenths[(v.tick * 10 / tick).min(9) as usize] += 1);
        println!("  {name}, by the time of the last change in tenths of the tick count: {tenths:?}");
    }
    Ok(())
}

fn type_in(s: &Session, code: &str) -> Vec<CandRef> {
    s.clear_composition();
    code.bytes().for_each(|b| _ = s.process_key(KeyEvent::new(b as u32, 0)));
    let menu = s.active().menu();
    menu.map(|m| (0..DEEP).map_while(|i| m.get(i)).filter(|c| c.end.get() == code.len()).collect()).unwrap_or_default()
}

/// For each syllable: what stands in front of the characters that the system dictionary has first.
/// `plain` has the same system dictionary and an empty user dictionary.
pub fn in_front(base: &Base, plain: &Base, syllables: &[String], dir: &Path) -> Result<(), String> {
    let (his, system) = (base.start(&dir.join("his"))?.0, plain.start(&dir.join("system"))?.0);
    let mut n = 0usize;
    // sums over the syllables
    let (mut before_first, mut before_last, mut before_each, mut chosen_each, mut place, mut ideal) = (0usize, 0usize, 0.0, 0.0, 0.0, 0.0);
    let (mut unseen_pages, mut first_page) = (0usize, 0usize);
    let mut missing = 0usize;
    for code in syllables {
        let single = |list: Vec<CandRef>| list.into_iter().filter(|c| c.text_str().chars().count() == 1).collect::<Vec<_>>();
        let common: Vec<String> = single(type_in(&system, code)).iter().take(COMMON).map(|c| c.text_str().to_string()).collect();
        if common.len() < 5 {
            continue; // hardly a syllable
        }
        let list = type_in(&his, code);
        let wanted: HashSet<&str> = common.iter().map(String::as_str).collect();
        let at: HashMap<&str, usize> = list.iter().enumerate().rev().map(|(i, c)| (c.text_str(), i)).collect();
        // how many before each place were never chosen, and are not common either
        let (mut never, mut chosen) = (Vec::with_capacity(list.len() + 1), Vec::with_capacity(list.len() + 1));
        let (mut a, mut b) = (0usize, 0usize);
        for c in &list {
            never.push(a);
            chosen.push(b);
            match choices(c) {
                Some(0) if !wanted.contains(c.text_str()) => a += 1,
                Some(k) if k > 0 && !wanted.contains(c.text_str()) => b += 1,
                _ => {}
            }
        }
        let places: Vec<usize> = common.iter().filter_map(|t| at.get(t.as_str()).copied()).collect();
        missing += common.len() - places.len();
        let (Some(first), Some(last)) = (places.iter().min(), places.iter().max()) else { continue };
        n += 1;
        before_first += never[*first];
        before_last += never[*last];
        before_each += places.iter().map(|&p| never[p]).sum::<usize>() as f64 / places.len() as f64;
        chosen_each += places.iter().map(|&p| chosen[p]).sum::<usize>() as f64 / places.len() as f64;
        place += places.iter().map(|p| p + 1).sum::<usize>() as f64 / places.len() as f64;
        ideal += (places.len() + 1) as f64 / 2.0;
        unseen_pages += last / 5 + 1;
        first_page += list.iter().take(5).filter(|c| choices(c) == Some(0)).count();
    }
    let mean = |x: f64| x / n.max(1) as f64;
    println!("syllables: {n}; common characters that are not offered at all: {missing}");
    println!("never chosen, not common, in front of the first common character: {:.2} on average", mean(before_first as f64));
    println!("  in front of a common character: {:.2}; in front of the last of them: {:.2}", mean(before_each), mean(before_last as f64));
    println!("chosen before, not common, in front of a common character: {:.2}", mean(chosen_each));
    println!("place of a common character: {:.1} on average, {:.1} if the common ones came first", mean(place), mean(ideal));
    println!("pages until all common characters have been seen: {:.1}", mean(unseen_pages as f64));
    println!("never chosen among the first five: {:.2}", mean(first_page as f64));
    Ok(())
}
