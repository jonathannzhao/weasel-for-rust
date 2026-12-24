// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The per-character table and the flattened file must give exactly what the dictionaries give.
use rime_opencc::Opencc;
use std::collections::BTreeSet;
use std::path::Path;

const RANDOM: usize = 1_000_000;

#[test]
fn table_agrees_with_dictionaries_on_all_configs() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/shared19/opencc");
    let mut keys = BTreeSet::new();
    let mut chars = BTreeSet::new();
    let mut configs = Vec::new();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        match path.extension().and_then(|e| e.to_str()) {
            Some("json") => configs.push(path),
            Some("ocd2") => {
                for (k, v) in rime_opencc::dictionary_entries("ocd2", &path).unwrap() {
                    chars.extend(k.chars().chain(v.iter().flat_map(|v| v.chars())));
                    keys.insert(k);
                }
            }
            _ => {}
        }
    }
    configs.sort();
    assert_eq!(configs.len(), 16);
    let mut pool: Vec<char> = chars.into_iter().collect();
    pool.extend(['a', ' ', '，', '⿰', '⿲', '⿾', '😀', '\u{F900}', '\u{2F804}', '\u{10FFFF}', '\0']);

    std::thread::scope(|scope| {
        for group in configs.chunks(4) {
            let (keys, pool) = (&keys, &pool);
            scope.spawn(move || group.iter().for_each(|c| check(c, keys, pool)));
        }
    });
}

fn check(config: &Path, keys: &BTreeSet<String>, pool: &[char]) {
    let built = Opencc::load(config).unwrap();
    let name = config.file_stem().unwrap().to_str().unwrap();
    let file = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.flat"));
    built.save_flat(&file).unwrap();
    let mapped = Opencc::load_flat(&file).unwrap();
    let mut state = 0x9E37_79B9_7F4A_7C15u64 ^ name.len() as u64;
    let mut below = |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    let compare = |o: &Opencc, s: &str| {
        assert_eq!(o.convert_word(s), built.word_uncached(s), "{name} word {s:?}");
        assert_eq!(o.convert_text(s), built.text_uncached(s), "{name} text {s:?}");
    };
    for key in keys {
        compare(&built, key);
        compare(&mapped, key);
    }
    let mut word = String::new();
    for i in 0..RANDOM {
        word.clear();
        for _ in 0..1 + below(4) {
            // Half from a narrow range, so that phrases and repeats actually occur.
            let n = if below(2) == 0 { pool.len() } else { 600 };
            word.push(pool[(below(n) + if n == 600 { name.len() * 97 } else { 0 }) % pool.len()]);
        }
        compare(if i % 8 == 0 { &mapped } else { &built }, &word);
    }
    // Key fragments joined to random characters exercise the phrase boundaries.
    for key in keys.iter().step_by(3) {
        let mut s = String::new();
        s.push(pool[below(pool.len())]);
        s.push_str(key);
        s.push(pool[below(pool.len())]);
        compare(&built, &s);
    }
}

#[test]
fn damaged_flat_files_are_refused() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/shared19/opencc");
    let file = Path::new(env!("CARGO_TARGET_TMPDIR")).join("damaged.flat");
    Opencc::load(&dir.join("t2s.json")).unwrap().save_flat(&file).unwrap();
    let good = std::fs::read(&file).unwrap();
    for cut in [0, 5, 19, 1000, good.len() / 2, good.len() - 1] {
        std::fs::write(&file, &good[..cut]).unwrap();
        assert!(Opencc::load_flat(&file).is_err(), "cut at {cut}");
    }
    // Flipped bytes may still load, but must never panic or hang.
    for at in (19..good.len()).step_by(good.len() / 200) {
        let mut bad = good.clone();
        bad[at] ^= 0xFF;
        std::fs::write(&file, &bad).unwrap();
        if let Ok(o) = Opencc::load_flat(&file) {
            for s in ["發", "乾燥", "頭髮乾燥", "a"] {
                let _ = (o.convert_word(s), o.convert_text(s), o.random_convert_text(s, &mut |_| 0));
            }
        }
    }
}
