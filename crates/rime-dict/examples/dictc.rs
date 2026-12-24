// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Compiles one dictionary and reports how long each part took:
//!   dictc <source dir> <dict> <target dir> [formula...]
use rime_dict::compile::*;
use rime_dict::source::DictHeader;
use std::path::PathBuf;
use std::time::Instant;

/// Enough YAML for the headers of the bundled dictionaries; the product uses rime-config.
fn header(text: &str) -> Option<(DictHeader, usize)> {
    let end = text.find("\n...").map(|i| i + 4)?;
    let at = text[end..].find('\n').map_or(text.len(), |i| end + i + 1);
    let mut h = DictHeader::default();
    let mut list = "";
    for l in text[..end].lines() {
        let l = l.split(" #").next().unwrap_or("").trim_end();
        if let Some(item) = l.trim_start().strip_prefix("- ") {
            let item = item.trim().trim_matches(['"', '\'']).to_string();
            match list {
                "import_tables" => h.import_tables.push(item),
                "columns" => h.columns.get_or_insert_default().push(item),
                _ => {}
            }
            continue;
        }
        let Some((k, v)) = l.split_once(':') else { continue };
        let v = v.trim().trim_matches(['"', '\'']);
        if v.is_empty() {
            list = ["import_tables", "columns"].into_iter().find(|x| *x == k).unwrap_or("");
        }
        match k {
            "name" => h.name = v.into(),
            "version" => h.version = v.into(),
            "sort" => h.sort = v.into(),
            "use_preset_vocabulary" => h.use_preset_vocabulary = v == "true",
            "vocabulary" => (h.vocabulary, h.use_preset_vocabulary) = (v.into(), true),
            "max_phrase_length" => h.max_phrase_length = v.parse().unwrap_or(0),
            "min_phrase_weight" => h.min_phrase_weight = v.parse().unwrap_or(0.0),
            _ => {}
        }
    }
    Some((h, at))
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (src, dict, target) = (PathBuf::from(&a[0]), &a[1], PathBuf::from(&a[2]));
    let exists = |p: PathBuf| p.exists().then_some(p);
    for round in 0..5 {
        let t = Instant::now();
        let env = CompileEnv {
            source: &|n| exists(src.join(n)),
            deployed: &|n| exists(target.join(n)),
            target_dir: &target,
            parse_header: &header,
            log: &|m| eprintln!("{m}"),
        };
        let req = CompileRequest { dict, prism: dict, packs: &[], algebra: &a[3..], force: round < 4 };
        let r = compile(&env, &req);
        println!("round {round}: {r:?} {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
    }
    let t = rime_dict::table::Table::open(&target.join(format!("{dict}.table.bin"))).expect("opens");
    println!("entries {} nodes {} syllables {}", t.len(), t.trie.len(), t.num_syllables());
}
