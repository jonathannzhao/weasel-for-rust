// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Compares compiled files with the text dumps of `rime_deployer --compile`:
//!   dictcmp <mine/dict.table.bin> <official/dict.table.txt> <mine/prism.bin> <official/prism.txt>
use rime_dict::{prism::Prism, table::Table};
use std::collections::HashMap;
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let t = Table::open(a[0].as_ref()).expect("table opens");
    let dump = std::fs::read_to_string(&a[1]).expect("dump");
    let (mut syllables, mut entries) = (Vec::new(), 0);
    // (code, text) -> weights
    let mut want: HashMap<(String, String), Vec<f64>> = HashMap::new();
    for l in dump.lines() {
        if let Some(s) = l.strip_prefix("# - ") {
            syllables.push(s);
        } else if !l.starts_with('#') && !l.is_empty() {
            let f: Vec<&str> = l.split('\t').collect();
            entries += 1;
            want.entry((f[1].into(), f[0].into())).or_default().push(f[2].parse().unwrap_or(f64::NAN));
        }
    }
    println!("syllables: mine {} official {} equal {}", t.num_syllables(), syllables.len(), t.syllables().eq(syllables.iter().copied()));
    let (mut same, mut different, mut extra) = (0, 0, 0);
    let mut sorted = true;
    for n in 1..t.trie.len() as u32 {
        let mut code = Vec::new();
        t.trie.code_into(n, &mut code);
        let code = code.iter().map(|&c| t.syllable(c as u32)).collect::<Vec<_>>().join(" ");
        let mut last = f32::INFINITY;
        for e in t.trie.entries(n) {
            let w = t.weight(e);
            sorted &= w <= last;
            last = w;
            match want.get_mut(&(code.clone(), t.text(e).to_string())) {
                Some(v) if !v.is_empty() => {
                    let near = |x: f64| ((if x > 0.0 { x } else { f64::EPSILON }).ln() - w as f64).abs() < 2e-5;
                    match v.iter().position(|&x| near(x)) {
                        Some(i) => {
                            v.swap_remove(i);
                            same += 1;
                        }
                        None => different += 1,
                    }
                }
                _ => {
                    extra += 1;
                    if extra <= 5 {
                        println!("  extra: {} [{code}] {w}", t.text(e));
                    }
                }
            }
        }
    }
    let missing: usize = want.values().map(|v| v.len()).sum();
    for ((c, x), v) in want.iter().filter(|w| !w.1.is_empty()).take(5) {
        println!("  missing: {x} [{c}] {v:?}");
    }
    println!("entries: mine {} official {entries}; identical {same}, other weight {different}, extra {extra}, missing {missing}; sorted by weight {sorted}", t.len());
    let p = Prism::open(a[2].as_ref()).expect("prism opens");
    let dump = std::fs::read_to_string(&a[3]).expect("dump");
    let (mut key, mut total, mut bad) = (String::new(), 0, 0);
    let mut rows: HashMap<String, usize> = HashMap::new();
    for l in dump.lines() {
        let f: Vec<&str> = l.split('\t').collect();
        if !f[0].is_empty() {
            key = f[0].into();
        }
        total += 1;
        *rows.entry(key.clone()).or_default() += 1;
        let ok = p.find(&key).is_some_and(|s| {
            let id = t.syllable_id(f[1]).unwrap_or(u32::MAX);
            p.syllables(s).iter().position(|&x| x == id).is_some_and(|i| {
                let q = p.props(s, i);
                b"-ac?!"[q.ty as usize] == f[2].as_bytes()[0] && (q.credibility - f[3].parse::<f64>().unwrap()).abs() < 1e-4
            })
        });
        bad += !ok as usize;
    }
    let sizes = rows.iter().filter(|(k, n)| p.find(k).is_some_and(|s| p.syllables(s).len() == **n)).count();
    println!("prism: spellings mine {} official {}, rows {total}, wrong {bad}, equal sizes {sizes}", p.num_spellings(), rows.len());
}
