// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Differential tests against the official librime 1.19.0 `rime_dict_manager`,
//! on synthetic data. Skipped when the oracle binaries are not there.

#![cfg(windows)]

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use rime_userdb_io::*;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

struct Oracle {
    exe: PathBuf,
    lib: PathBuf,
    dir: PathBuf,
}

impl Oracle {
    fn new(name: &str) -> Option<Oracle> {
        let dist = [env!("CARGO_MANIFEST_DIR"), env!("CARGO_TARGET_TMPDIR")]
            .iter()
            .flat_map(|p| Path::new(p).ancestors())
            .map(|p| p.join("oracle/librime-1.19.0-x64/dist"))
            .find(|p| p.is_dir());
        let Some(dist) = dist else {
            eprintln!("oracle not found; skipped");
            return None;
        };
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("installation.yaml"),
            "installation_id: test-device\n",
        )
        .unwrap();
        Some(Oracle {
            exe: dist.join("bin/rime_dict_manager.exe"),
            lib: dist.join("lib"),
            dir,
        })
    }

    fn run(&self, args: &[&str]) {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let mut paths = vec![self.lib.clone()];
        paths.extend(std::env::split_paths(&path));
        let out = Command::new(&self.exe)
            .args(args)
            .current_dir(&self.dir)
            .env("PATH", std::env::join_paths(paths).unwrap())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?} failed: {:?}", out.status);
    }

    /// The official backup of dictionary `t`: its bytes and parsed form.
    fn backup(&self) -> (Vec<u8>, Snapshot) {
        self.run(&["-b", "t"]);
        let path = self.dir.join("sync/test-device/t.userdb.txt");
        (fs::read(&path).unwrap(), read_text(&path).unwrap())
    }

    /// Official export and backup must both agree with our LevelDB reader.
    fn check_leveldb(&self) -> Snapshot {
        let db = self.dir.join("t.userdb");
        let before = listing(&db);
        let (snap, report) = read_leveldb_with_report(&db).unwrap();
        assert_eq!(listing(&db), before, "reading changed the directory");
        assert_eq!((report.salvaged, report.damaged), (false, 0));
        self.run(&["-e", "t", "official.export.txt"]);
        let mine = self.dir.join("mine.export.txt");
        write_table_export(&mine, &snap.meta, snap.entries.iter()).unwrap();
        assert_same(
            &fs::read(mine).unwrap(),
            &fs::read(self.dir.join("official.export.txt")).unwrap(),
        );
        snap
    }
}

fn listing(dir: &Path) -> Vec<(String, u64, std::time::SystemTime)> {
    let mut v: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            let m = e.metadata().unwrap();
            (
                e.file_name().to_string_lossy().into_owned(),
                m.len(),
                m.modified().unwrap(),
            )
        })
        .collect();
    v.sort();
    v
}

fn assert_same(mine: &[u8], official: &[u8]) {
    let lines = |d: &[u8]| {
        d.split(|&b| b == b'\n')
            .map(|l| String::from_utf8_lossy(l).into_owned())
            .collect::<Vec<_>>()
    };
    let (a, b) = (lines(mine), lines(official));
    for (i, (x, y)) in a.iter().zip(&b).enumerate() {
        assert_eq!(x, y, "line {i}");
    }
    assert_eq!(a.len(), b.len());
    assert!(mine == official);
}

type Model = BTreeMap<Vec<u8>, Value>;
/// Keys with the value to put, or `None` to delete.
type Ops = Vec<(Vec<u8>, Option<Vec<u8>>)>;

fn model(s: &Snapshot) -> Model {
    s.entries.iter().map(|(k, v)| (k.to_vec(), v)).collect()
}

/// `write_text` of the expected records must equal the official backup.
fn check_backup(o: &Oracle, official: &[u8], meta: &[(String, String)], expected: &Model) {
    let mine = o.dir.join("mine.userdb.txt");
    write_text(&mine, meta, expected.iter().map(|(k, v)| (&k[..], *v))).unwrap();
    assert_same(&fs::read(mine).unwrap(), official);
}

fn apply_merge(state: &mut Model, our_tick: u64, theirs: &Snapshot) {
    let their_tick = theirs.meta_value("/tick").map_or(0, |t| t.parse().unwrap());
    for (k, v) in &theirs.entries {
        let merged = merge_value(state.get(k).copied(), v, our_tick, their_tick);
        state.insert(k.to_vec(), merged);
    }
}

const HEAD: &str = "# Rime user dictionary\r\n#@/db_name\tt.userdb\r\n#@/db_type\tuserdb\r\n";

#[test]
fn parsing_merging_importing_match_official() {
    let Some(o) = Oracle::new("rules") else {
        return;
    };
    let odd = [
        "c=1 d=0.5 t=9",
        "c=2x d=1.5y t=8z",
        "c=3 d=1e-320 t=4",
        "c=3 d=1e-400 t=4",
        "c=3 d=1e400 t=4",
        "c=4 d=1e308 t=4",
        "c=5 d=0x1.8p3 t=4",
        "c=6 d=nan t=4",
        "c=7 d=-inf t=4",
        "c=8 d=inf t=4",
        "c=9 d=123456.7 t=4",
        "c=10 d=0.000123456789 t=4",
        "c=11 d=0.0000123456789 t=4",
        "c=12 d=999999.5 t=4",
        "c=13 d=9999.996 t=4",
        "c=14 d=-0 t=4",
        "c=15 d=.5 t=4",
        "c=16 d=5. t=4",
        "c=x d=1 t=4",
        "c=1 d=x t=4",
        "c=1 d=1 t=5000000000",
        "c=1 d=1 t=-1",
        "c=99999999999 d=1 t=1",
        "c=+7 d=+2.5e+1 t=+3",
        "  c=2   d=3  t=1  junk",
        "d=7",
        "",
        "c=-4 d=2 t=2",
        "c=1 d=2.2250738585072e-308 t=4",
    ];
    let mut a = format!("{HEAD}#@/tick\t4\r\n#@bad line\r\n# a comment\r\n\r\n");
    for (i, v) in odd.iter().enumerate() {
        write!(a, "k{i:02} \tw\t{v}\r\n").unwrap();
    }
    a.push_str("nospace\tw\tc=1 d=1 t=1\textra column\r\ndup \tw\tc=9 d=9 t=1\r\ndup \tw\tc=2 d=2 t=2  \r\n");
    a.push_str("\tempty code\tc=1\r\nnovalue \tw\r\n# no comment\r\n#hash \tw\tc=1 d=1 t=1\r\n");
    a.push_str("last \tw\tc=1 d=1 t=1\n\u{1a}\r\nafter \tw\tc=1 d=1 t=1\r\n");
    fs::write(o.dir.join("a.userdb.txt"), a).unwrap();

    o.run(&["-r", "a.userdb.txt"]);
    let (bytes, s1) = o.backup();
    let theirs = read_text(&o.dir.join("a.userdb.txt")).unwrap();
    let mut state = Model::new();
    apply_merge(&mut state, 1, &theirs);
    assert_eq!(s1.meta_value("/tick"), Some("4"));
    check_backup(&o, &bytes, &s1.meta, &state);

    // second device: decay on both sides, commit and dee comparisons
    let mut b = format!("{HEAD}#@/tick\t1000\r\n");
    for i in 0..odd.len() {
        let c = (i as i32 % 7) * 3 - 9;
        write!(
            b,
            "k{i:02} \tw\tc={c} d={} t={}\r\n",
            i as f64 * 0.37,
            i * 40
        )
        .unwrap();
        write!(
            b,
            "n{i:02} \tw\tc={c} d={} t={}\r\n",
            i as f64 * 13.1,
            i * 40
        )
        .unwrap();
    }
    fs::write(o.dir.join("b.userdb.txt"), b).unwrap();
    o.run(&["-r", "b.userdb.txt"]);
    let (bytes, s2) = o.backup();
    apply_merge(
        &mut state,
        s1.tick(),
        &read_text(&o.dir.join("b.userdb.txt")).unwrap(),
    );
    check_backup(&o, &bytes, &s2.meta, &state);

    // import: maxima, deletion marks, repeats within one table
    let mut table = String::from("# Rime user dictionary export\n#@/tick\t5\n");
    for i in 0..odd.len() {
        let c = [0, 3, -2, 50, -7][i % 5];
        writeln!(table, "w\t k{i:02} \t{c}").unwrap();
    }
    table.push_str("w\tfresh one\t12abc\nw\tfresh two\nw\tfresh three\tx\nw\tdup\t-1\nw\tdup\t5\nw\tdup2\t5\nw\tdup2\t3\n\tbad\t1\n");
    fs::write(o.dir.join("table.txt"), table).unwrap();
    o.run(&["-i", "t", "table.txt"]);
    let (bytes, s3) = o.backup();
    for (k, v) in read_table_export(&o.dir.join("table.txt")).unwrap() {
        let new = import_value(state.get(&k).copied(), v);
        state.insert(k, new);
    }
    check_backup(&o, &bytes, &s3.meta, &state);

    let db = o.check_leveldb();
    assert_eq!(db.meta, s3.meta);
    // "#hash" is in the database but reads back from a snapshot as a comment,
    // here as in librime
    assert_eq!(model(&db), state);
    assert_eq!(s3.entries.len() + 1, state.len());
}

/// Deterministic pseudo-random snapshot, large enough to force LevelDB flushes.
fn big_snapshot(tick: u64, offset: usize, n: usize) -> String {
    let mut s = format!("{HEAD}#@/tick\t{tick}\r\n");
    let mut seed = tick;
    for i in offset..offset + n {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        let d = (seed >> 40) as f64 * 10f64.powi((seed % 17) as i32 - 14);
        let c = (seed >> 8) as i32 % 1000;
        write!(
            s,
            "ab cd{:x} \t\u{8bcd}{i}\tc={c} d={d} t={}\r\n",
            i.wrapping_mul(2654435761) % 1_000_003,
            seed % tick
        )
        .unwrap();
    }
    s
}

fn encode_varint(out: &mut Vec<u8>, mut n: usize) {
    while n >= 128 {
        out.push(n as u8 | 128);
        n >>= 7;
    }
    out.push(n as u8);
}

fn crc32c(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = (c >> 1) ^ (0x82f6_3b78 & (c & 1).wrapping_neg());
        }
    }
    !c
}

/// Appends write batches to a LevelDB log, fragmenting across 32 KiB blocks.
fn append_log(path: &Path, batches: &[(u64, Ops)]) {
    let mut log = fs::read(path).unwrap();
    for (seq, ops) in batches {
        let mut batch = seq.to_le_bytes().to_vec();
        batch.extend((ops.len() as u32).to_le_bytes());
        for (k, v) in ops {
            batch.push(u8::from(v.is_some()));
            encode_varint(&mut batch, k.len());
            batch.extend(k);
            if let Some(v) = v {
                encode_varint(&mut batch, v.len());
                batch.extend(v);
            }
        }
        let mut rest = &batch[..];
        let mut first = true;
        loop {
            let room = 32768 - log.len() % 32768;
            if room < 7 {
                log.resize(log.len() + room, 0);
                continue;
            }
            let n = rest.len().min(room - 7);
            let (part, tail) = rest.split_at(n);
            rest = tail;
            let kind: u8 = match (first, rest.is_empty()) {
                (true, true) => 1,
                (true, false) => 2,
                (false, false) => 3,
                (false, true) => 4,
            };
            let mut typed = vec![kind];
            typed.extend(part);
            let crc = crc32c(&typed).rotate_right(15).wrapping_add(0xa282_ead8);
            log.extend(crc.to_le_bytes());
            log.extend((n as u16).to_le_bytes());
            log.extend(typed);
            first = false;
            if rest.is_empty() {
                break;
            }
        }
    }
    fs::write(path, log).unwrap();
}

#[test]
fn leveldb_tables_logs_deletions_and_salvage() {
    let Some(o) = Oracle::new("leveldb") else {
        return;
    };
    fs::write(o.dir.join("a.userdb.txt"), big_snapshot(500, 0, 150_000)).unwrap();
    fs::write(
        o.dir.join("b.userdb.txt"),
        big_snapshot(900, 60_000, 150_000),
    )
    .unwrap();
    o.run(&["-r", "a.userdb.txt"]);
    o.run(&["-r", "b.userdb.txt"]);
    let first = o.check_leveldb();
    let (bytes, backup) = o.backup();
    assert_eq!(model(&backup), model(&first));
    assert_eq!(
        bytes.iter().filter(|&&b| b == b'\n').count(),
        first.entries.len() + 1 + first.meta.len()
    );

    // the oracle's own recovery of a log we appended to is the reference for
    // deletions, overwrites and fragmented records
    let db = o.dir.join("t.userdb");
    let log = fs::read_dir(&db)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "log"))
        .max()
        .unwrap();
    let keys: Vec<Vec<u8>> = first
        .entries
        .iter()
        .step_by(1000)
        .map(|(k, _)| k.to_vec())
        .collect();
    let val = |c: usize| Some(format!("c={c} d=1 t=1").into_bytes());
    let huge = |c: usize| Some(format!("c={c} d=1 t=1 {}", "x".repeat(100_000)).into_bytes());
    let mut ops = Vec::new();
    for (i, k) in keys.iter().enumerate() {
        match i % 4 {
            0 => ops.push((k.clone(), None)),
            1 => ops.push((k.clone(), val(7000 + i))),
            2 => ops.extend([(k.clone(), None), (k.clone(), val(8000 + i))]),
            _ => ops.extend([(k.clone(), val(9000 + i)), (k.clone(), None)]),
        }
    }
    ops.push((b"zz big \tw".to_vec(), huge(42)));
    ops.push((b"zz new \tw".to_vec(), val(43)));
    ops.push((b"\x01/tick".to_vec(), Some(b"12345".to_vec())));
    let later = vec![(keys[0].clone(), val(1)), (keys[1].clone(), None)];
    append_log(&log, &[(1 << 40, ops), ((1 << 40) + 100_000, later)]);
    let second = o.check_leveldb();
    assert_eq!(second.meta_value("/tick"), Some("12345"));
    assert_eq!(
        second.entries.get(b"zz big \tw").map(|v| v.commits),
        Some(42)
    );
    assert_eq!(second.entries.get(&keys[0]).map(|v| v.commits), Some(1));
    assert_eq!(second.entries.get(&keys[1]), None);
    assert_eq!(second.entries.get(&keys[4]), None);

    // a writable open turns the log, tombstones included, into a table
    fs::write(o.dir.join("empty.txt"), "").unwrap();
    o.run(&["-i", "t", "empty.txt"]);
    let third = o.check_leveldb();
    assert_eq!(model(&third), model(&second));

    // missing CURRENT and MANIFEST: every table and log is used
    let broken = o.dir.join("broken");
    fs::create_dir_all(&broken).unwrap();
    for entry in fs::read_dir(&db).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "ldb" || e == "log") {
            fs::copy(&path, broken.join(path.file_name().unwrap())).unwrap();
        }
    }
    let (salvaged, report) = read_leveldb_with_report(&broken).unwrap();
    assert!(report.salvaged);
    assert_eq!(model(&salvaged), model(&third));

    // damage must be skipped, never panic
    let victim = fs::read_dir(&broken)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|e| e == "ldb"))
        .unwrap();
    let good = fs::read(&victim).unwrap();
    for step in [1, good.len() / 7 + 1, good.len() / 3 + 1] {
        let mut bad = good.clone();
        for at in (step / 2..bad.len()).step_by(step.max(97)) {
            bad[at] ^= 0x5a;
        }
        bad.truncate(bad.len() - step % 60);
        fs::write(&victim, bad).unwrap();
        let (_, report) = read_leveldb_with_report(&broken).unwrap();
        assert!(report.damaged > 0);
    }
}
