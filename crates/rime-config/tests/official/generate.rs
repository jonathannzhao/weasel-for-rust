// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Generates YAML files, sensible and otherwise, and compiles them with both engines.

use super::{Official, fresh_dir, project_dir, without_timestamps};
use rime_config::{DataDirs, Item, build_config, compile_config};
use std::path::Path;

pub struct Rng(pub u64);

impl Rng {
    pub fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % n.max(1)
    }

    pub fn pick<'a, T: ?Sized>(&mut self, options: &[&'a T]) -> &'a T {
        options[self.below(options.len())]
    }

    pub fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
}

const SNIPPETS: &[&str] = &[
    ":",
    ": ",
    "- ",
    "-",
    "? ",
    "?",
    ",",
    "[",
    "]",
    "{",
    "}",
    "#",
    " #",
    "&a ",
    "*a",
    "!",
    "!!str ",
    "|",
    "|\n",
    ">",
    ">-\n",
    "|+\n",
    "|2\n",
    "'",
    "''",
    "\"",
    "\\",
    "\\\n",
    "\\x41",
    "\\u4e2d",
    "\\n",
    "\\q",
    "%",
    "@",
    "`",
    "~",
    "null",
    "...",
    "...\n",
    "---",
    "---\n",
    "\n",
    "\n\n",
    "\r",
    "\r\n",
    "\r\r\n",
    "\t",
    " ",
    "  ",
    "    ",
    "\u{FEFF}",
    "\u{A0}",
    "\u{85}",
    "中",
    "é",
    "\u{1}",
    "\u{4}",
    "\u{1A}",
    "\u{7F}",
    "<<: ",
    "0x1F",
    "=",
    "/+",
    "a",
    "a: b",
    "a: b\n",
    "- a\n",
    "[a, b]",
    "{a: b}",
    "{a, b: }",
    "[a: b, c]",
    "\"a\":1",
    "'a':1",
    "%YAML 1.2\n",
    "%TAG ! x\n",
    "!<tag> ",
    "\u{1F600}",
    "$",
    "+",
    "_",
    ".",
    "a b",
    "  - ",
    "\n  ",
    "\n    ",
    "\n- ",
    "\n  - ",
    ">\n  a\n\n   b\n  c\n",
];

/// Lines of a real file with a few characters changed.
fn mutate(rng: &mut Rng, files: &[String]) -> String {
    let file = &files[rng.below(files.len())];
    let lines: Vec<&str> = file.split_inclusive('\n').collect();
    let from = rng.below(lines.len());
    let most = *[8, 8, 8, 60, 2000].get(rng.below(5)).unwrap_or(&8);
    let count = 1 + rng.below(most);
    let mut text: String = lines[from..(from + count).min(lines.len())].concat();
    if rng.chance(50) {
        text = text.replace("\r\n", "\n");
    }
    for _ in 0..rng.below(6) {
        let mut at = rng.below(text.len() + 1);
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        match rng.below(10) {
            0..=5 => text.insert_str(at, rng.pick(SNIPPETS)),
            6 => {
                if let Some(c) = text[at..].chars().next() {
                    text.replace_range(at..at + c.len_utf8(), "");
                }
            }
            7 => text.truncate(at),
            8 => {
                let end = text[at..].find('\n').map_or(text.len(), |i| at + i + 1);
                let line = text[at..end].to_string();
                text.insert_str(at, &line);
            }
            _ => {
                if let Some(c) = text[at..].chars().next() {
                    text.replace_range(at..at + c.len_utf8(), rng.pick(SNIPPETS));
                }
            }
        }
    }
    text
}

/// Nothing but snippets.
fn soup(rng: &mut Rng) -> String {
    (0..1 + rng.below(12)).map(|_| rng.pick(SNIPPETS)).collect()
}

/// A random tree in random notation, with directives and references that mostly make sense.
struct Generator<'a> {
    rng: &'a mut Rng,
    /// Avoids what makes a whole file fail, so that more of the result can be compared.
    tame: bool,
}

impl Generator<'_> {
    fn key(&mut self) -> &'static str {
        self.rng.pick(&["a", "b", "c", "d"])
    }

    fn path(&mut self) -> String {
        let mut path = String::new();
        if self.rng.chance(30) {
            path.push('/');
        }
        for i in 0..1 + self.rng.below(if self.tame { 2 } else { 3 }) {
            if i > 0 {
                path.push('/');
            }
            path += if i > 0 && !self.tame && self.rng.chance(30) { self.list_index() } else { self.key() };
        }
        path
    }

    fn list_index(&mut self) -> &'static str {
        self.rng.pick(&[
            "@0",
            "@1",
            "@2",
            "@last",
            "@next",
            "@before 0",
            "@after 0",
            "@before last",
            "@after last",
            "@before 1",
            "@5",
            "@",
            "@after",
            "@next 1",
            "@x",
        ])
    }

    fn reference(&mut self) -> String {
        let file = match self.rng.below(10) {
            0..=5 => "",
            6 => ":",
            7 => "dep1:",
            8 => "dep2.yaml:",
            _ => "missing:",
        };
        let path = if self.rng.chance(8) { "/".to_string() } else { self.path() };
        let optional =
            if self.tame || self.rng.chance(35) || file == "missing:" && self.rng.chance(80) { "?" } else { "" };
        format!("{file}{path}{optional}")
    }

    fn scalar(&mut self) -> String {
        self.rng.pick(&["1", "x", "yes", "'q r'", "\"m\\nn\"", "~", "''", "0x10", "true", "中文", "1.5"]).to_string()
    }

    /// Everything in flow style, which needs no indentation.
    fn node(&mut self, depth: usize) -> String {
        if depth == 0 || self.rng.chance(35) {
            return self.scalar();
        }
        if self.rng.chance(35) {
            let n = self.rng.below(4);
            let items: Vec<String> = (0..n).map(|_| self.node(depth - 1)).collect();
            return format!("[{}]", items.join(", "));
        }
        self.map(depth)
    }

    fn map(&mut self, depth: usize) -> String {
        let entries = self.entries(depth);
        format!("{{{}}}", entries.join(", "))
    }

    fn entries(&mut self, depth: usize) -> Vec<String> {
        let mut entries = Vec::new();
        for _ in 0..self.rng.below(4) + usize::from(depth > 2) {
            let entry = match self.rng.below(20) {
                0..=2 => format!("__include: '{}'", self.reference()),
                3 | 4 => format!("__patch: '{}'", self.reference()),
                5..=7 => format!("__patch: {}", self.patch(depth.saturating_sub(1))),
                8 => {
                    let patches: Vec<String> = (0..1 + self.rng.below(3))
                        .map(|_| {
                            if self.rng.chance(30) {
                                format!("'{}'", self.reference())
                            } else {
                                self.patch(depth.saturating_sub(1))
                            }
                        })
                        .collect();
                    format!("__patch: [{}]", patches.join(", "))
                }
                9 => format!("{}: {}", self.rng.pick(&["__append", "__merge"]), self.node(depth.saturating_sub(1))),
                10 => {
                    let operator = self.rng.pick(&["/+", "/=", "/0+", "/1+", "/02+", "/9+", "+", "/+x"]);
                    format!("'{}{operator}': {}", self.key(), self.node(depth.saturating_sub(1)))
                }
                11 if !self.tame => format!("'{}': {}", self.list_index(), self.node(depth.saturating_sub(1))),
                _ => format!("{}: {}", self.key(), self.node(depth.saturating_sub(1))),
            };
            entries.push(entry);
        }
        entries
    }

    fn patch(&mut self, depth: usize) -> String {
        let entries: Vec<String> = (0..1 + self.rng.below(3))
            .map(|_| {
                let operator = if self.rng.chance(45) {
                    self.rng.pick(&["/+", "/=", "/0+", "/1+", "/9+", "/", "/+/a"])
                } else {
                    ""
                };
                let key = if !self.tame && self.rng.chance(6) {
                    self.rng.pick(&["__append", "__merge", "", "/", "0+"]).to_string()
                } else {
                    self.path()
                };
                format!("'{key}{operator}': {}", self.node(depth))
            })
            .collect();
        format!("{{{}}}", entries.join(", "))
    }
}

/// Outcome of `run`.
#[derive(Debug, Default, PartialEq)]
pub struct Tally {
    pub identical: usize,
    pub refused_by_both: usize,
    /// Would overflow the stack of the official engine.
    pub skipped: usize,
    pub mismatches: usize,
}

/// Every file is compiled by both; the outputs have to be identical, and both have to refuse the same files.
/// Mode "yaml" is about syntax, "patch" about directives. Call it once per process.
pub fn run(modes: &[(&str, usize)], seed: u64) -> Option<Vec<Tally>> {
    let dir = fresh_dir(&format!("fuzz-{}-{seed}", modes.iter().map(|m| m.0).collect::<Vec<_>>().join("-")));
    let [shared, user, theirs, ours] = ["shared", "user", "theirs", "ours"].map(|d| dir.join(d));
    for d in [&shared, &user, &theirs, &ours] {
        std::fs::create_dir_all(d).unwrap();
    }
    let official = Official::load(&shared, &user, &theirs)?;
    let dirs = DataDirs {
        shared: shared.clone(),
        user: user.clone(),
        prebuilt: dir.join("no-prebuilt"),
        staging: ours.clone(),
    };
    let run_mode = |&(mode, count): &(&str, usize)| compare(&official, &dirs, mode, seed, count);
    Some(modes.iter().map(run_mode).collect())
}

fn compare(official: &Official, dirs: &DataDirs, mode: &str, seed: u64, count: usize) -> Tally {
    let theirs = dirs.staging.with_file_name("theirs");
    let (shared, user, ours) = (&dirs.shared, &dirs.user, &dirs.staging);
    let sources = source_files();
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut tally = Tally::default();
    for i in 0..count {
        let id = if mode == "patch" && rng.chance(30) { format!("case{i}.schema") } else { format!("case{i}") };
        let text = match mode {
            "yaml" if rng.chance(25) => soup(&mut rng),
            "yaml" => mutate(&mut rng, &sources),
            _ => {
                let tame = rng.chance(75);
                for dep in ["dep1", "dep2", "default"] {
                    let text = Generator { rng: &mut rng, tame }.map(3);
                    std::fs::write(shared.join(format!("{dep}.yaml")), text).unwrap();
                }
                let mut entries = Generator { rng: &mut rng, tame }.entries(4);
                if id.ends_with(".schema") && rng.chance(60) {
                    entries.push("key_binder: {import_preset: dep1, bindings: [1]}".to_string());
                }
                entries.join("\n")
            }
        };
        let utf16 = |to_bytes: fn(u16) -> [u8; 2]| {
            let bytes: Vec<u8> = std::iter::once(0xFEFF).chain(text.encode_utf16()).flat_map(to_bytes).collect();
            // The official engine reads files in text mode, where a byte 1A, such as half of "：", ends the file.
            // We read all of it.
            (!bytes.contains(&0x1A)).then_some(bytes)
        };
        let bytes = match rng.below(if mode == "yaml" { 40 } else { 1 }) {
            1 => utf16(u16::to_le_bytes),
            2 => utf16(u16::to_be_bytes),
            _ => None,
        };
        let bytes = bytes.unwrap_or_else(|| text.clone().into_bytes());
        let file = format!("{id}.yaml");
        std::fs::write(user.join(&file), bytes).unwrap();
        if tally.compare(official, dirs, &theirs, &id, &text) {
            for d in [user, &theirs, ours] {
                let _ = std::fs::remove_file(d.join(&file));
            }
        }
    }
    tally
}

impl Tally {
    /// Compiles `<id>.yaml` with both engines. Reports what is different.
    fn compare(&mut self, official: &Official, dirs: &DataDirs, theirs: &Path, id: &str, text: &str) -> bool {
        let file = format!("{id}.yaml");
        let result = build_config(dirs, id);
        if let Err(e) = &result
            && e.to_string().contains("alias inside the node")
        {
            self.skipped += 1;
            return true;
        }
        official.deploy_config_file(&file, "version");
        let read = |d: &Path| {
            let bytes = std::fs::read(d.join(&file)).ok()?;
            Some(without_timestamps(&String::from_utf8_lossy(&bytes)))
        };
        let (a, b) = (read(theirs), read(&dirs.staging));
        if a == b {
            if a.is_some() {
                self.identical += 1;
            } else {
                self.refused_by_both += 1;
            }
            return true;
        }
        self.mismatches += 1;
        if self.mismatches <= 5 {
            let describe = |text: Option<String>| text.map_or("refused".to_string(), |t| format!("wrote\n{t}\n"));
            println!("--- {id}: official {}, ours {}\n{text}", describe(a), describe(b));
            if let Err(e) = &result {
                println!("ours says: {e}");
            }
        }
        false
    }
}

/// Every path in a tree.
fn paths(item: &Item, prefix: &str, out: &mut Vec<String>) {
    for (i, element) in item.as_list().unwrap_or_default().iter().enumerate() {
        out.push(format!("{prefix}@{i}"));
        paths(element, &format!("{prefix}@{i}/"), out);
    }
    for (key, value) in item.as_map().into_iter().flatten().filter(|(key, _)| !key.starts_with("__build")) {
        out.push(format!("{prefix}{key}"));
        paths(value, &format!("{prefix}{key}/"), out);
    }
}

/// The real schemas with random customizations of things that are in them. Call it once per process.
pub fn run_customized(seed: u64, count: usize) -> Option<Tally> {
    let dir = fresh_dir(&format!("fuzz-customized-{seed}"));
    let [user, theirs, ours] = ["user", "theirs", "ours"].map(|d| dir.join(d));
    for d in [&user, &theirs, &ours] {
        std::fs::create_dir_all(d).unwrap();
    }
    let shared = project_dir().join("testdata/shared19");
    let official = Official::load(&shared, &user, &theirs)?;
    let dirs = DataDirs {
        shared: shared.clone(),
        user: user.clone(),
        prebuilt: dir.join("no-prebuilt"),
        staging: ours.clone(),
    };
    let targets: Vec<(String, Vec<String>)> = std::fs::read_dir(&shared)
        .unwrap()
        .filter_map(|entry| entry.unwrap().file_name().to_str()?.strip_suffix(".yaml").map(str::to_string))
        .filter(|id| !id.ends_with(".dict"))
        .map(|id| {
            let mut found = Vec::new();
            paths(&compile_config(&dirs, &id, true).config.root(), "", &mut found);
            (id, found)
        })
        .collect();
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut tally = Tally::default();
    for _ in 0..count {
        let (id, found) = &targets[rng.below(targets.len())];
        let mut patch = String::from("patch:\n");
        for _ in 0..1 + rng.below(5) {
            let mut path = found[rng.below(found.len())].clone();
            // Another element of the same list, or something new.
            if rng.chance(20)
                && let Some(i) = path.rfind('@')
            {
                path.truncate(i);
                path += rng.pick(&["@next", "@last", "@before 0", "@before last", "@after 1", "@after last"]);
            }
            path += rng.pick(&[
                "",
                "",
                "",
                "/+",
                "/+",
                "/=",
                "/1+",
                "/@next",
                "/@before 0",
                "/__append",
                "/new",
                "/__merge",
            ]);
            let value = Generator { rng: &mut rng, tame: true }.node(2);
            patch += &format!("  \"{}\": {value}\n", path.replace('\\', "\\\\").replace('"', "\\\""));
        }
        let custom = user.join(format!("{}.custom.yaml", id.strip_suffix(".schema").unwrap_or(id)));
        std::fs::write(&custom, &patch).unwrap();
        for d in [&theirs, &ours] {
            let _ = std::fs::remove_file(d.join(format!("{id}.yaml")));
        }
        tally.compare(&official, &dirs, &theirs, id, &patch);
        std::fs::remove_file(&custom).unwrap();
    }
    Some(tally)
}

/// The shared configs and librime's own test files.
pub fn source_files() -> Vec<String> {
    let mut sources = Vec::new();
    for folder in ["testdata/shared19", "crates/rime-config/tests/data"] {
        for entry in std::fs::read_dir(project_dir().join(folder)).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".yaml") && !name.ends_with(".dict.yaml") {
                sources.push(String::from_utf8_lossy(&std::fs::read(entry.path()).unwrap()).into_owned());
            }
        }
    }
    sources
}
