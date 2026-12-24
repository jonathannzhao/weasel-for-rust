// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Types made-up keys into table-based schemas (Cangjie, strokes and test schemas) with the
//! official engine and with this crate, and compares everything that a front end can see after
//! each key: commit, status, preedit, candidates with comments, paging.
//!
//!   table_compare [--schema id,id..] [--inputs n] [--seed n] [--keys file] [--show n] [--menu yes]
//!                 [--official run] [--bench rounds] [--root dir] [--work dir] [--oracle oracle.exe]
//!
//! Run it from the root of the workspace. `--official run` first lets the official engine type the keys
//! (through tools/oracle, `cargo build --release -p oracle`) and keeps the recording in the work
//! directory (<schema>-<seed>.keys.tsv and .official.txt); without it the last recording is used.
//! With `--menu yes` half of the lines work in the menu of schemas and switches.
//! `--bench n` types the keys n times instead of comparing them, and shows the time per key in us and
//! the number of memory allocations; `oracle bench` times the official engine with the same keys.
//! Nothing outside of the work directory is written.
#[path = "../../../tools/oracle/src/keys.rs"]
mod keys;
use rime_config::DataDirs;
use rime_core::candidate::Candidate;
use rime_core::env::Env;
use rime_core::gear::commons::strings;
use rime_core::key::KeyEvent;
use rime_core::session::Session;
use rime_dict::compile::{CompileEnv, CompileRequest, compile};
use rime_dict::encoder::{EncoderSettings, RuleSource, TableEncoder};
use rime_dict::source::DictHeader;
use rime_dict::table::{ReverseDb, Table};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Bundled schemas, and ones made for this test out of the bundled dictionaries.
const SCHEMAS: [&str; 8] = ["cangjie5", "cangjie5_express", "stroke", "t_over", "t_plain", "t_filters", "t_phrase", "t_weight"];

const TEST_SCHEMAS: &str = include_str!("table_compare/schemas.yaml");
/// custom_phrase.txt: words with a code and sometimes a weight.
const CUSTOM_PHRASES: &str = "# Rime table\n甲乙\thq\t3\n丙\thq\t10\n丁\thqi\n\u{81ea}\u{5b9a}\u{4e49}\u{77ed}\u{8bed}\tzdy\n戊\ta\t1\n";

const WEIGHT_LUA: &str = r#"
return function(input)
  for c in input:iter() do
    local p = c:to_phrase()
    c.comment = p and string.format("%016x", (string.unpack("<i8", string.pack("<d", p.weight)))) or "-"
    yield(c)
  end
end
"#;

/// The heap of the process, with a counter for `--bench`.
struct Counting;
thread_local!(static ALLOCATIONS: Cell<usize> = const { Cell::new(0) });
// SAFETY: everything is passed on to the allocator of the system.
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

struct Args(Vec<String>);
impl Args {
    fn get(&self, name: &str, default: &str) -> String {
        let at = self.0.iter().position(|a| a.strip_prefix("--") == Some(name));
        at.and_then(|i| self.0.get(i + 1)).cloned().unwrap_or_else(|| default.into())
    }
}

fn header(text: &str) -> Option<(DictHeader, usize)> {
    let (item, at) = rime_config::parse_header(text).ok()?;
    let s = |k: &str| item.get(k).as_str().unwrap_or("").to_string();
    let list = |i: rime_config::Item| i.as_list().map(|l| l.iter().map(|i| i.as_str().unwrap_or("").to_string()).collect::<Vec<_>>());
    let encoder = item.get("encoder");
    let rule = |r: &rime_config::Item| {
        let range = r.get("length_in_range");
        Some(RuleSource {
            formula: r.get("formula").as_str()?.to_string(),
            length_equal: r.get("length_equal").as_str().map(|_| r.get("length_equal").as_int()),
            length_in_range: range.as_list().map(|l| Some((l.first()?.as_int()?, l.get(1)?.as_int()?))),
        })
    };
    let h = DictHeader {
        name: s("name"),
        version: s("version"),
        sort: s("sort"),
        use_preset_vocabulary: item.get("use_preset_vocabulary").as_bool() == Some(true) || item.get("vocabulary").is_value(),
        vocabulary: s("vocabulary"),
        max_phrase_length: item.get("max_phrase_length").as_int().unwrap_or(0),
        min_phrase_weight: item.get("min_phrase_weight").as_double().unwrap_or(0.0),
        import_tables: list(item.get("import_tables")).unwrap_or_default(),
        columns: list(item.get("columns")),
        encoder: encoder.get("rules").as_list().map(|rules| EncoderSettings {
            rules: rules.iter().filter_map(rule).collect(),
            exclude_patterns: list(encoder.get("exclude_patterns")).unwrap_or_default(),
            tail_anchor: encoder.get("tail_anchor").as_str().unwrap_or("").to_string(),
        }),
    };
    Some((h, at))
}

/// Files of the user that both engines get: the list of schemas and the test schemas.
fn write_user_files(dir: &Path) {
    std::fs::create_dir_all(dir.join("log")).unwrap();
    // sorted by the time of last use, the list would depend on when a second begins
    let mut list = String::from("patch:\n  switcher/fix_schema_list_order: true\n  schema_list:\n");
    for s in SCHEMAS {
        let _ = writeln!(list, "    - schema: {s}");
    }
    std::fs::write(dir.join("default.custom.yaml"), list).unwrap();
    for part in TEST_SCHEMAS.split("\n--- # ").skip(1) {
        let (name, text) = part.split_once('\n').unwrap();
        std::fs::write(dir.join(format!("{}.schema.yaml", name.trim())), text).unwrap();
    }
    std::fs::write(dir.join("custom_phrase.txt"), CUSTOM_PHRASES).unwrap();
    std::fs::create_dir_all(dir.join("lua")).unwrap();
    std::fs::write(dir.join("lua/weight.lua"), WEIGHT_LUA).unwrap();
}

/// What the deployer does, as far as this test needs it.
fn deploy_mine(shared: &Path, user: &Path) -> DataDirs {
    let build = user.join("build");
    let _ = std::fs::remove_dir_all(&build);
    std::fs::create_dir_all(&build).unwrap();
    let dirs = DataDirs { shared: shared.into(), user: user.into(), prebuilt: shared.join("build"), staging: build.clone() };
    rime_config::build_config(&dirs, "default").unwrap();
    let mut wanted: Vec<String> = SCHEMAS.iter().rev().map(|s| s.to_string()).collect();
    let mut done = BTreeSet::new();
    let exists = |p: PathBuf| p.exists().then_some(p);
    while let Some(id) = wanted.pop() {
        if !done.insert(id.clone()) {
            continue;
        }
        let c = rime_config::build_config(&dirs, &format!("{id}.schema")).unwrap_or_else(|e| panic!("{id}: {e}"));
        wanted.extend(strings(c.get_list("schema/dependencies")));
        let Some(dict) = c.get_string("translator/dictionary") else { continue };
        let env = CompileEnv {
            source: &|n| exists(user.join(n)).or_else(|| exists(shared.join(n))),
            deployed: &|n| exists(build.join(n)),
            target_dir: &build,
            parse_header: &header,
            log: &|m| eprintln!("[compile] {m}"),
        };
        let request = CompileRequest {
            dict: &dict,
            prism: &c.get_string("translator/prism").unwrap_or(dict.clone()),
            packs: &strings(c.get_list("translator/packs")),
            algebra: &strings(c.get_list("speller/algebra")),
            force: false,
        };
        compile(&env, &request).unwrap_or_else(|e| panic!("{id}: {e}"));
    }
    dirs
}

/// Removes what an engine has learned.
fn forget(user: &Path) {
    for e in std::fs::read_dir(user).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.ends_with(".userdb") {
            std::fs::remove_dir_all(e.path()).unwrap();
        }
        if name == "user.yaml" {
            std::fs::remove_file(e.path()).unwrap();
        }
    }
}

struct Place {
    root: PathBuf,
    shared: PathBuf,
    work: PathBuf,
    oracle: PathBuf,
}

// ---- keys ----
struct Random(u64);
impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % n.max(1)
    }
    fn of<'a, T>(&mut self, list: &'a [T]) -> &'a T {
        &list[self.below(list.len())]
    }
    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
}
struct Material {
    /// Codes, common words more often than rare ones.
    table: Table,
    letters: Vec<char>,
    pinyin: Vec<String>,
    encoder: Option<(ReverseDb, TableEncoder)>,
}
impl Material {
    fn load(dirs: &DataDirs, schema: &str) -> Material {
        let c = rime_config::load_deployed(dirs, &format!("{schema}.schema")).unwrap();
        let dict = c.get_string("translator/dictionary").unwrap();
        let open = |n: &str| Table::open(&dirs.staging.join(format!("{n}.table.bin"))).unwrap();
        let table = open(&dict);
        let letters: BTreeSet<char> = table.syllables().flat_map(|s| s.chars()).filter(|c| c.is_ascii_lowercase()).collect();
        let reverse = ReverseDb::open(&dirs.staging.join(format!("{dict}.reverse.bin"))).unwrap();
        let encoder = reverse.encoder_settings().and_then(|s| TableEncoder::new(&s)).map(|e| (reverse, e));
        let pinyin = open("luna_pinyin").syllables().filter(|s| s.is_ascii()).map(str::to_string).collect();
        Material { letters: letters.into_iter().collect(), table, pinyin, encoder }
    }
    fn word(&self, r: &mut Random) -> u32 {
        let some: Vec<u32> = (0..1 + r.below(12)).map(|_| r.below(self.table.len()) as u32).collect();
        some.into_iter().max_by(|a, b| self.table.weight(*a).total_cmp(&self.table.weight(*b))).unwrap()
    }
    fn code_of(&self, word: u32) -> &str {
        self.table.syllable(self.table.trie.label(self.table.trie.node_of_entry(word)))
    }
    fn code(&self, r: &mut Random) -> String {
        self.code_of(self.word(r)).to_string()
    }
    /// One line of input. Every letter is typed as a key of its own.
    fn input(&self, r: &mut Random) -> (&'static str, String) {
        let mut s = String::new();
        let group = match r.below(17) {
            0 | 1 => {
                s = self.code(r);
                "code"
            }
            2 => {
                let c = self.code(r);
                s.push_str(&c[..1 + r.below(c.len())]);
                "beginning"
            }
            3..=5 => {
                for _ in 0..2 + r.below(4) {
                    s.push_str(&self.code(r));
                }
                "sentence"
            }
            6 => {
                for _ in 0..2 + r.below(3) {
                    s.push_str(&self.code(r));
                    s.push_str(r.of(&["'", ";", "", "'"]));
                }
                "delimiters"
            }
            7 => {
                (0..1 + r.below(9)).for_each(|_| s.push(*r.of(&self.letters)));
                "random"
            }
            8 => {
                s = self.code(r) + &self.code(r);
                for _ in 0..1 + r.below(6) {
                    s.push_str(r.of(&[
                        "{BackSpace}", "{Left}", "{Right}", "{Home}", "{End}", "{Delete}", "{Up}", "{Down}", "{Shift+BackSpace}",
                        "{Control+BackSpace}", "{Shift+Left}", "{Shift+Right}", "{Control+Left}", "{Shift+Delete}",
                    ]));
                    if r.one_in(3) {
                        s.push(*r.of(&self.letters));
                    }
                }
                "edit"
            }
            9 => {
                let c = self.code(r);
                s.push_str(&c[..1 + r.below(c.len().min(2))]);
                for _ in 0..1 + r.below(7) {
                    s.push_str(r.of(&["{Page_Down}", "{Page_Down}", "{Page_Up}", "{Down}", "{Up}", "{Tab}", "=", "-"]));
                }
                "paging"
            }
            10 | 11 => {
                s.push('`');
                (0..1 + r.below(3)).for_each(|_| s.push_str(r.of(&self.pinyin)));
                if r.one_in(4) {
                    s.pop();
                }
                if r.one_in(3) {
                    s.push('\'');
                    if r.one_in(2) {
                        s.push_str(r.of(&self.pinyin));
                    }
                }
                "reverse"
            }
            12 => {
                s = self.code(r);
                s.push_str(r.of(&[",", ".", "/", "A", "1", "{Return}", "{Escape}", "?", "{Shift+space}"]));
                "symbols"
            }
            13 => {
                // characters one after another make the encoder guess phrases
                let mut chars = Vec::new();
                for _ in 0..2 + r.below(3) {
                    let w = self.word(r);
                    if self.table.text(w).chars().count() == 1 {
                        chars.push(self.code_of(w).to_string());
                        let _ = write!(s, "{}{{space}}", self.code_of(w));
                    }
                }
                if let Some((_, e)) = &self.encoder
                    && let Some(code) = e.encode(&chars.iter().map(|c| c.as_str()).collect::<Vec<_>>())
                {
                    s.push_str(&code);
                    if r.one_in(2) {
                        s.push_str("{space}");
                        s.push_str(&code);
                    }
                }
                "phrases"
            }
            14 => {
                // history and phrases of the user in the test schemas, punctuation with a name
                let c = self.code(r);
                s.push_str(r.of(&["", "", c.as_str()]));
                if !s.is_empty() {
                    s.push_str("{space}");
                }
                s.push_str(r.of(&["hq", "hq", "hqi", "zdy", "a", "h", "hqa", "/1", "/fh", "/py"]));
                "special"
            }
            15 => {
                // some of the sentence is chosen, then more is typed
                s = self.code(r) + &self.code(r) + &self.code(r);
                for _ in 0..1 + r.below(3) {
                    s.push_str(r.of(&["2", "3", "4", "{Down}{space}", "{Left}{space}", "{Page_Down}2", "{Shift+Left}2"]));
                    s.push_str(&self.code(r));
                    if r.one_in(3) {
                        s.push_str("{BackSpace}");
                    }
                }
                "piecewise"
            }
            _ => {
                let toggle = *r.of(&["{Control+Shift+4}", "{Control+Shift+5}", "{Control+Shift+3}"]);
                let _ = write!(s, "{}{toggle}{{space}}{}{toggle}", self.code(r), self.code(r));
                "options"
            }
        };
        s.push_str(r.of(&["", "{space}", "{space}", "2", "3", "{space}{space}", "{Return}", "{Down}{space}", "{BackSpace}"]));
        (group, s)
    }
}

/// Keys for the menu of schemas and switches; what is typed next goes to whatever schema is chosen.
fn menu_keys(r: &mut Random) -> String {
    let mut s = String::from(*r.of(&["{F4}", "{F4}", "{Control+grave}", "{Control+Shift+1}"]));
    for _ in 0..1 + r.below(6) {
        s.push_str(r.of(&[
            "{Down}", "{Down}", "{Up}", "{Page_Down}", "{Page_Up}", "{F4}", "{space}", "1", "2", "3", "4", "5", "{Return}", "{BackSpace}",
            "{Escape}", "a", "{Control+grave}", "{Right}", "{End}",
        ]));
    }
    s
}

// ---- what a front end sees ----
fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\n', "\\n").replace('\t', "\\t").replace('|', "\\p")
}
/// The same text as `dump` in tools/oracle.
fn dump(s: &Session, handled: bool, out: &mut String) {
    let _ = write!(out, "{}", handled as u8);
    if let Some(c) = s.take_commit() {
        let _ = write!(out, "\tC={}", escape(&c));
    }
    let t = s.status();
    let flags = [false, t.is_composing, t.is_ascii_mode, t.is_full_shape, t.is_simplified, t.is_traditional, t.is_ascii_punct];
    let _ = write!(out, "\tS={}:{}", escape(&t.schema_id), flags.map(|f| if f { '1' } else { '0' }).iter().collect::<String>());
    let e = s.active();
    let _ = write!(out, "\tI={}@{}", escape(&e.input()), e.caret_pos());
    let x = s.context();
    let p = x.preedit.unwrap_or_default();
    let _ = write!(out, "\tP={}|{},{},{},{}", escape(&p.text), p.text.len(), p.caret_pos, p.sel_start, p.sel_end);
    let _ = write!(out, "\tV={}", escape(&x.commit_text_preview));
    let Some(m) = &x.menu else {
        out.push_str("\tM=0,0,0,0,0|");
        return;
    };
    let (last, n) = (m.is_last_page as u8, m.candidates.len());
    let _ = write!(out, "\tM={},{},{last},{},{n}|{}", m.page_size, m.page_no, m.highlighted, escape(m.select_keys()));
    for c in &m.candidates {
        let comment = match t.schema_id.as_str() {
            "t_weight" => Candidate::genuine(c).as_phrase().map_or("-".into(), |p| format!("{:016x}", p.entry.weight.to_bits()).into()),
            _ => c.comment(),
        };
        let _ = write!(out, "|{}", escape(&c.text()));
        if !comment.is_empty() {
            let _ = write!(out, "\\c{}", escape(&comment));
        }
    }
    if !m.select_labels().is_empty() {
        out.push_str("\tL=");
        m.select_labels().iter().for_each(|l| _ = write!(out, "{}|", escape(l)));
    }
}

fn official(at: &Place, command: &str, user: &Path, more: &[&str]) {
    let mut c = Command::new(&at.oracle);
    c.arg(command).arg("--dll").arg(at.root.join("oracle/librime-1.19.0-x64/dist/lib/rime.dll"));
    let status = c.arg("--shared").arg(&at.shared).arg("--user").arg(user).args(more).stdout(std::process::Stdio::null()).status().unwrap();
    assert!(status.success(), "the official engine failed: {command}");
}

/// Lets the official engine type the keys and writes down what a front end sees.
fn record(at: &Place, schema: &str, keys: &Path, out: &Path) {
    let user = &at.work.join("official");
    let stamp = user.join("schemas.txt");
    let version = format!("{TEST_SCHEMAS}{CUSTOM_PHRASES}{WEIGHT_LUA}{SCHEMAS:?}");
    if std::fs::read_to_string(&stamp).ok().as_ref() != Some(&version) {
        let _ = std::fs::remove_dir_all(user);
        write_user_files(user);
        official(at, "deploy", user, &[]);
        std::fs::write(&stamp, version).unwrap();
    }
    forget(user);
    let (keys, out) = (keys.to_string_lossy().into_owned(), out.to_string_lossy().into_owned());
    official(at, "record", user, &["--schema", schema, "--keys", &keys, "--out", &out]);
}

/// What `oracle bench` measures: the key, and then all that Weasel asks for.
fn bench(session: &Session, cases: &[(&str, &str)], rounds: usize) {
    // by group: the time of the key alone, and of all calls; memory allocations for keys
    type Group<'a> = (&'a str, Vec<f64>, Vec<f64>, usize);
    let mut groups: Vec<Group> = Vec::new();
    for round in 0..rounds {
        for (group, line) in cases {
            let at = groups.iter().position(|g| g.0 == *group).unwrap_or_else(|| {
                groups.push((group, Vec::new(), Vec::new(), 0));
                groups.len() - 1
            });
            for (code, mask) in keys::parse(line) {
                let before = ALLOCATIONS.get();
                let t = Instant::now();
                session.process_key(KeyEvent::new(code as u32, mask as u32));
                let key = t.elapsed();
                let allocations = ALLOCATIONS.get() - before;
                std::hint::black_box((session.take_commit(), session.status(), session.context()));
                if round > 0 {
                    groups[at].1.push(key.as_secs_f64() * 1e6);
                    groups[at].3 += allocations;
                    groups[at].2.push(t.elapsed().as_secs_f64() * 1e6);
                }
            }
            session.clear_composition();
        }
    }
    println!("group\tkeys\tmean\tp50\tp90\tp99\tmax\t| key alone: mean\tp50\tallocations");
    for (group, key, all, allocations) in &mut groups {
        let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len().max(1) as f64;
        key.sort_by(f64::total_cmp);
        all.sort_by(f64::total_cmp);
        let p = |v: &[f64], q: f64| v[((v.len() - 1) as f64 * q) as usize];
        println!(
            "{group}\t{}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.1}\t| {:.2}\t{:.2}\t{:.0}",
            all.len(),
            mean(all),
            p(all, 0.5),
            p(all, 0.9),
            p(all, 0.99),
            p(all, 1.0),
            mean(key),
            p(key, 0.5),
            *allocations as f64 / key.len() as f64
        );
    }
}

fn main() {
    let a = Args(std::env::args().skip(1).collect());
    let root = std::path::absolute(a.get("root", ".")).unwrap();
    let at = Place {
        shared: root.join("testdata/shared19"),
        work: root.join(a.get("work", "work/table_compare")),
        oracle: root.join(a.get("oracle", "target/x86_64-pc-windows-msvc/release/oracle.exe")),
        root,
    };
    let mine = at.work.join("mine");
    write_user_files(&mine);
    let dirs = deploy_mine(&at.shared, &mine);

    let (seed, inputs): (u64, usize) = (a.get("seed", "1").parse().unwrap(), a.get("inputs", "300").parse().unwrap());
    let show: usize = a.get("show", "8").parse().unwrap();
    let given = a.get("keys", "");
    let run_official = a.get("official", "") == "run";
    let menu = a.get("menu", "") == "yes";
    let rounds: usize = a.get("bench", "0").parse().unwrap();
    let chosen = a.get("schema", &SCHEMAS.join(","));
    let mut failed = false;
    for schema in chosen.split(',') {
        let file = at.work.join(format!("{schema}-{seed}.keys.tsv"));
        let recorded = at.work.join(format!("{schema}-{seed}.official.txt"));
        if run_official {
            let cases: String = if given.is_empty() {
                let m = Material::load(&dirs, schema);
                let mut r = Random(seed.wrapping_mul(0x9e3779b97f4a7c15) | 1);
                let mut lines = String::new();
                for _ in 0..inputs {
                    let (group, keys) = if menu && r.one_in(2) { ("menu", menu_keys(&mut r)) } else { m.input(&mut r) };
                    let _ = writeln!(lines, "{group}\t{keys}");
                }
                lines
            } else {
                std::fs::read_to_string(&given).unwrap()
            };
            std::fs::write(&file, cases).unwrap();
            record(&at, schema, &file, &recorded);
        }
        let (Ok(cases), Ok(recorded)) = (std::fs::read_to_string(&file), std::fs::read_to_string(&recorded)) else {
            println!("{schema} seed {seed}: NOT COMPARED, there is no recording of the official engine");
            failed = true;
            continue;
        };
        let cases: Vec<(&str, &str)> = cases.lines().map(|l| l.split_once('\t').unwrap_or(("all", l))).collect();
        let mut expected = recorded.lines();

        forget(&mine);
        let env = Env::new(dirs.clone(), |m| eprintln!("[mine] {m}"));
        let session = Session::new(&env, Rc::new(|_, _| {}));
        session.select_schema(schema);
        if rounds > 0 {
            println!("{schema}");
            bench(&session, &cases, rounds);
            continue;
        }
        let (mut n, mut bad, mut bad_cases, mut shown, mut time) = (0, 0, 0, 0, Duration::ZERO);
        // differences in commit, input and preedit, candidates, comments
        let mut kinds = [0; 4];
        let mut all = String::new();
        for (group, line) in &cases {
            assert_eq!(expected.next(), Some(format!("## {group}\t{line}").as_str()), "the recording is of other keys");
            let mut good = true;
            let _ = writeln!(all, "## {group}\t{line}");
            for (code, mask) in keys::parse(line) {
                let t = Instant::now();
                let handled = session.process_key(KeyEvent::new(code as u32, mask as u32));
                time += t.elapsed();
                let mut got = format!("{code:x}/{mask:x}\t");
                dump(&session, handled, &mut got);
                let want = expected.next().expect("the recording has as many keys");
                n += 1;
                all.push_str(&got);
                all.push('\n');
                if got == want {
                    continue;
                }
                bad += 1;
                let field = |s: &str, name: &str| s.split('\t').find_map(|f| f.strip_prefix(name)).unwrap_or("").to_string();
                let texts = |s: &str| field(s, "M=").split('|').map(|c| c.split("\\c").next().unwrap_or("").to_string()).collect::<Vec<_>>();
                kinds[0] += (field(&got, "C=") != field(want, "C=")) as usize;
                kinds[1] += (["I=", "P=", "V="].iter().any(|f| field(&got, f) != field(want, f))) as usize;
                kinds[2] += (texts(&got) != texts(want)) as usize;
                kinds[3] += (texts(&got) == texts(want) && field(&got, "M=") != field(want, "M=")) as usize;
                if good && shown < show {
                    shown += 1;
                    println!("{schema} [{group}] {line}\n   official {want}\n   mine     {got}");
                }
                bad_cases += good as usize;
                good = false;
            }
            session.clear_composition();
        }
        assert_eq!(expected.next(), None, "the recording has more keys");
        std::fs::write(at.work.join(format!("{schema}-{seed}.mine.txt")), all).unwrap();
        failed |= bad > 0;
        println!(
            "{schema} seed {seed}: {} inputs, {n} keys compared, {bad} keys differ in {bad_cases} inputs \
             (commit {}, input/preedit {}, candidates {}, comments only {}); {:.1} us per key",
            cases.len(),
            kinds[0],
            kinds[1],
            kinds[2],
            kinds[3],
            time.as_secs_f64() * 1e6 / n.max(1) as f64
        );
    }
    std::process::exit(failed as i32);
}
