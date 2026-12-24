// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Damaged files must give an error or a tree, never a panic, a hang or a stack overflow.

mod common;

use common::fresh_dir;
use rime_config::{Config, DataDirs, Item, compile_config, parse_header};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn source_files() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for dir in ["../../testdata/shared19", "../../testdata/user19/build", "tests/data"] {
        for entry in std::fs::read_dir(root.join(dir)).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "yaml") {
                files.push(path);
            }
        }
    }
    assert!(!files.is_empty());
    files
}

/// Head of a file; the tables of dictionaries are long and all alike.
fn head(path: &Path) -> Vec<u8> {
    let mut bytes = std::fs::read(path).unwrap();
    bytes.truncate(60_000);
    bytes
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % n.max(1)
    }
}

/// Reads, writes, and reads again what was written.
fn exercise(text: &str) {
    let start = Instant::now();
    if let Ok(config) = Config::from_yaml(text) {
        let written = config.to_yaml();
        // Keys that yaml-cpp's emitter does not protect can make its own output unreadable; ours is the same.
        if let Ok(again) = Config::from_yaml(&written) {
            let _ = again.to_yaml();
        }
    }
    let _ = parse_header(text);
    assert!(start.elapsed() < Duration::from_secs(5), "too slow on {} bytes", text.len());
}

#[test]
fn truncated_files() {
    for path in source_files() {
        let bytes = head(&path);
        let step = (bytes.len() / 150).max(1);
        for end in (0..bytes.len()).step_by(step) {
            exercise(&String::from_utf8_lossy(&bytes[..end]));
        }
    }
}

#[test]
fn mutated_files() {
    const BYTES: &[u8] = b"\0\x01\x04\t\n\r\x1a !\"#%&'*,-.:<>?@[\\]`{|}~aZ09\x7f\x80\xc2\xe4\xf0\xff";
    let mut rng = Rng(0x1234_5678_9ABC_DEF1);
    for path in source_files() {
        let original = head(&path);
        for _ in 0..60 {
            let mut bytes = original.clone();
            for _ in 0..1 + rng.below(12) {
                if bytes.is_empty() {
                    break;
                }
                let at = rng.below(bytes.len());
                let new = BYTES[rng.below(BYTES.len())];
                match rng.below(4) {
                    0 => bytes[at] = new,
                    1 => bytes.insert(at, new),
                    2 => {
                        bytes.remove(at);
                    }
                    _ => {
                        let end = (at + rng.below(200)).min(bytes.len());
                        bytes.drain(at..end);
                    }
                }
            }
            exercise(&String::from_utf8_lossy(&bytes));
        }
    }
}

#[test]
fn random_punctuation() {
    const PIECES: &[&str] = &[
        "a", " ", "\n", "  ", ":", ": ", "- ", "? ", ",", "[", "]", "{", "}", "&x ", "*x", "!", "!!s ", "|\n", ">\n",
        "'", "\"", "\\", "#", "%", "\t", "\r", "---", "...", "中", "\u{FEFF}", "\u{0}", "\u{4}", "<<", "~", "|2-\n",
    ];
    let mut rng = Rng(99);
    for _ in 0..200_000 {
        let text: String = (0..1 + rng.below(24)).map(|_| PIECES[rng.below(PIECES.len())]).collect();
        exercise(&text);
    }
}

/// With the 1 MB stack that Windows gives a thread, and more nesting than any stack could take.
#[test]
fn deep_nesting() {
    std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(|| {
            for (open, close) in [("[", "]"), ("{a: ", "}"), ("- ", ""), ("[[a], ", "]")] {
                // The inner "[a]" is one level deeper.
                let deepest = if open.contains("[a]") { 497 } else { 498 };
                let text = format!("{}x{}", open.repeat(deepest), close.repeat(deepest));
                let config = Config::from_yaml(&text).unwrap();
                let written = config.to_yaml();
                assert!(written.contains('x'));
                exercise(&text);
                for depth in [499, 500, 5_000, 200_000] {
                    let text = format!("{}x{}", open.repeat(depth), close.repeat(depth));
                    assert!(Config::from_yaml(&text).is_err(), "{open:?} * {depth}");
                    // An empty innermost element does not count as a level.
                    assert!(Config::from_yaml(&open.repeat(depth + 1)).is_err());
                }
            }
            // Maps as keys cannot be converted, however few there are.
            for depth in [2, 498, 200_000] {
                assert!(Config::from_yaml(&format!("{}x", "? ".repeat(depth))).is_err());
            }
            // Indentation instead of brackets.
            let text: String = (0..498).map(|i| format!("{}k:\n", " ".repeat(i))).collect();
            assert!(Config::from_yaml(&text).is_ok());
            let text: String = (0..3_000).map(|i| format!("{}k:\n", " ".repeat(i))).collect();
            assert!(Config::from_yaml(&text).is_err());
        })
        .unwrap()
        .join()
        .unwrap();
}

/// Work must not explode: every one of these is linear, or cut off.
#[test]
fn hostile_sizes() {
    let start = Instant::now();
    // Aliases that double at every step.
    let doubling = |steps: usize| -> String {
        let step = |i: usize| format!("a{}: &a{0} [*a{i}, *a{i}]\n", i + 1);
        "a0: &a0 [x, x]\n".to_string() + &(0..steps).map(step).collect::<String>()
    };
    assert_eq!(Config::from_yaml(&doubling(10)).unwrap().list_size("a10/@0/@1/@0/@1"), 2);
    assert!(Config::from_yaml(&doubling(60)).is_err());

    for text in [
        "a".repeat(3_000_000),
        "a ".repeat(1_500_000),
        "\n".repeat(3_000_000),
        "a: b\n".repeat(400_000),
        "- a\n".repeat(400_000),
        "[a, b],".repeat(200_000),
        format!("[{}]", "a, ".repeat(700_000)),
        format!("{{{}}}", "a: b, ".repeat(400_000)),
        format!("\"{}\"", "\\n".repeat(700_000)),
        format!("\"{}\"", "x\n\n".repeat(700_000)),
        format!("|\n{}", "  x\n\n".repeat(400_000)),
        format!(">\n{}", "  x\n\n   y\n".repeat(200_000)),
        "&a ".repeat(500_000),
        "!a ".repeat(500_000),
        "%A b\n".repeat(400_000),
        "# c\n".repeat(400_000),
        "? ".repeat(400_000),
        ": ".repeat(400_000),
        "'".repeat(1_000_000),
        "...\n".repeat(400_000),
        "---\n".repeat(400_000),
        "\r".repeat(1_000_000),
    ] {
        let start = Instant::now();
        let _ = Config::from_yaml(&text);
        let _ = parse_header(&text);
        println!("{:?}... {} bytes: {:?}", &text[..8], text.len(), start.elapsed());
        assert!(start.elapsed() < Duration::from_secs(3), "{:?}... is too slow", &text[..8]);
    }
    println!("{:?}", start.elapsed());
}

/// The same for includes, again with a 1 MB stack.
#[test]
fn hostile_dependencies() {
    let compile = |name: &str, text: String| {
        let dir = fresh_dir(&format!("hostile_{name}"));
        std::fs::write(dir.join("test.yaml"), text).unwrap();
        let dirs = DataDirs {
            shared: dir.clone(),
            user: dir.clone(),
            prebuilt: dir.join("none"),
            staging: dir.join("build"),
        };
        let start = Instant::now();
        let report = compile_config(&dirs, "test", true);
        println!(
            "{name}: linked {}, {:?}, {:?}",
            report.linked,
            start.elapsed(),
            report.errors.first().map(|e| e.chars().take(80).collect::<String>())
        );
        assert!(start.elapsed() < Duration::from_secs(10), "{name}");
        assert!(report.loaded, "{name}");
        report
    };
    let work = move || {
        // Every node includes the next, so that resolving the first resolves all of them.
        let chain = |n: usize| (0..n).map(|i| format!("a{i}: {{__include: /a{}}}\n", i + 1)).collect::<String>();
        let report = compile("short_chain", format!("{}a100: {{x: 1}}\n", chain(100)));
        assert!(report.linked);
        assert_eq!(report.config.get_int("a0/x"), Some(1));
        assert!(!compile("long_chain", format!("{}a20000: 1\n", chain(20_000))).linked);
        // The other way round every step adds a level.
        let tower =
            |n: usize| (0..n).map(|i| format!("a{}: {{x: {{__include: /a{i}}}}}\n", i + 1)).collect::<String>();
        assert!(compile("low_tower", format!("a0: 1\n{}", tower(100))).linked);
        assert!(!compile("high_tower", format!("a0: 1\n{}", tower(20_000))).linked);
        // Doubling.
        let double = |n: usize| {
            let step = |i: usize| format!("a{}: {{x: {{__include: /a{i}}}, y: {{__include: /a{i}}}}}\n", i + 1);
            (0..n).map(step).collect::<String>()
        };
        assert!(compile("few_doublings", format!("a0: 1\n{}", double(10))).linked);
        assert!(!compile("many_doublings", format!("a0: 1\n{}", double(100))).linked);
        for (name, start) in [("list", "[x, y]"), ("string", "xy")] {
            let double = |n: usize| {
                let step =
                    |i: usize| format!("a{}: {{__include: /a{i}, __append: {{__include: /a{i}}}}}\n", i + 1);
                format!("a0: {start}\n{}", (0..n).map(step).collect::<String>())
            };
            let report = compile(&format!("long_{name}"), double(10));
            assert!(report.linked);
            let length = report.config.get_string("a10").map_or(report.config.list_size("a10"), |s| s.len());
            assert_eq!(length, 2048);
            assert!(!compile(&format!("endless_{name}"), double(60)).linked);
        }
        // A tower that is not in the result, but has to be freed.
        let all = (0..=6_000).map(|i| format!("  a{i}: 1\n")).collect::<String>();
        let report = compile("hidden_tower", format!("a0: 1\n{}__patch:\n{all}", tower(6_000)));
        assert!(report.linked);
        assert_eq!(report.config.get_int("a6000"), Some(1));
        // A patch with an endless path, and one with an endless list.
        assert!(!compile("long_path", format!("__patch:\n  ? {}\n  : 1\n", "a/".repeat(100_000))).linked);
        compile("long_list", "__patch: {a/@999999999: 1, b/@4000000000/c: 1}\n".to_string());
        // Merging two deep trees.
        let deep = |n: usize, value: i32| format!("{}{value}{}", "{a: ".repeat(n), "}".repeat(n));
        let report =
            compile("deep_merge", format!("x: {}\ny: {{__include: /x, a: {}}}\n", deep(480, 1), deep(479, 2)));
        assert!(report.linked);
        assert_eq!(report.config.get_int(&format!("y{}", "/a".repeat(480))), Some(2));
    };
    std::thread::Builder::new().stack_size(1 << 20).spawn(work).unwrap().join().unwrap();
}

#[test]
fn alias_loops_are_errors() {
    for text in ["&a [*a]", "&a {b: *a}", "a: &a\n  b:\n    - *a\n", "&a {*a : b}"] {
        assert!(Config::from_yaml(text).is_err(), "{text}");
    }
    let config = Config::from_yaml("a: &x {b: 1}\nc: *x\n&k d: *k\n").unwrap();
    assert_eq!(config.get_int("c/b"), Some(1));
    assert_eq!(config.get_string("d").as_deref(), Some("d"));
}

/// Every alias adds the levels of what it stands for, so a tree can be much deeper than the text.
#[test]
fn deep_aliases() {
    let tower = |steps: usize, levels: usize| {
        let step = |i: usize| {
            format!("a{0}: &a{0} {1}*a{i}{2}\n", i + 1, "[".repeat(levels), "]".repeat(levels))
        };
        format!("a0: &a0 x\n{}", (0..steps).map(step).collect::<String>())
    };
    let work = move || {
        let config = Config::from_yaml(&tower(50, 5)).unwrap();
        assert_eq!(config.get_string(&format!("a50{}", "/@0".repeat(250))).as_deref(), Some("x"));
        assert!(!config.to_yaml().is_empty());
        for (steps, levels) in [(2, 400), (30, 400), (600, 1), (50, 10)] {
            assert!(Config::from_yaml(&tower(steps, levels)).is_err(), "{steps} {levels}");
        }
    };
    std::thread::Builder::new().stack_size(1 << 20).spawn(work).unwrap().join().unwrap();
}

#[test]
fn encodings() {
    let dir = fresh_dir("encodings");
    let text = "a: '中 \u{1F600}'\r\nb: [1, 2]\r\n";
    let utf16: Vec<u16> = text.encode_utf16().collect();
    let le: Vec<u8> = utf16.iter().flat_map(|u| u.to_le_bytes()).collect();
    let be: Vec<u8> = utf16.iter().flat_map(|u| u.to_be_bytes()).collect();
    let utf32: Vec<u8> = text.chars().flat_map(|c| (c as u32).to_le_bytes()).collect();
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("utf8", text.into()),
        ("utf8-bom", [&[0xEF, 0xBB, 0xBF], text.as_bytes()].concat()),
        ("utf16le", le.clone()),
        ("utf16le-bom", [&[0xFF, 0xFE][..], &le].concat()),
        ("utf16be", be.clone()),
        ("utf16be-bom", [&[0xFE, 0xFF][..], &be].concat()),
        ("utf32le", utf32.clone()),
        ("utf32le-bom", [&[0xFF, 0xFE, 0, 0][..], &utf32].concat()),
    ];
    for (name, bytes) in cases {
        let path = dir.join(format!("{name}.yaml"));
        std::fs::write(&path, bytes).unwrap();
        let config = Config::load(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(config.get_string("a").as_deref(), Some("中 \u{1F600}"), "{name}");
        assert_eq!(config.list_size("b"), 2, "{name}");
    }
    std::fs::write(dir.join("broken.yaml"), b"a: \xFF\xFEb\nc: \xE4\xB8").unwrap();
    let config = Config::load(&dir.join("broken.yaml")).unwrap();
    assert!(config.get_string("a").is_some_and(|s| s.ends_with('b')));
}

#[test]
fn dictionary_headers() {
    let (header, offset) =
        parse_header("\u{FEFF}# comment\r\n---\r\nname: x  \r\nsort: by_weight\r\n...  \r\n啊\ta\r\n").unwrap();
    assert_eq!(header.get("name").as_str(), Some("x"));
    assert_eq!(header.get("sort").as_str(), Some("by_weight"));
    assert_eq!(
        &"\u{FEFF}# comment\r\n---\r\nname: x  \r\nsort: by_weight\r\n...  \r\n啊\ta\r\n"[offset..],
        "啊\ta\r\n"
    );
    assert_eq!(parse_header("name: x").unwrap(), (Config::from_yaml("name: x").unwrap().root(), 7));
    assert_eq!(parse_header("").unwrap(), (Item::NULL, 0));
    for path in source_files() {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if name.ends_with(".dict.yaml") {
            let text = std::fs::read_to_string(&path).unwrap();
            let start = Instant::now();
            let (header, offset) = parse_header(&text).unwrap();
            assert!(start.elapsed() < Duration::from_millis(50), "{name}");
            assert!(header.get("name").as_str().is_some() && !header.get("version").is_null(), "{name}");
            assert!(text[..offset].trim_end().ends_with("..."), "{name}");
        }
    }
}
