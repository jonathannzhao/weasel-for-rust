// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Runs librime's `rime_dict_manager` and ours side by side on made-up data and compares every file they write.
//! Skipped when the official binaries are not there.
#![cfg(windows)]

use rime_levers::{Deployer, Traits, UserDictManager};
use std::fmt::Write as _;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const HEAD: &str = "# Rime user dictionary\r\n#@/db_name\tt.userdb\r\n#@/db_type\tuserdb\r\n";

/// The same user folder twice: one for librime, one for us.
struct Pair {
    dist: PathBuf,
    official: PathBuf,
    mine: PathBuf,
}

impl Pair {
    fn new(name: &str) -> Option<Pair> {
        let dist = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().map(|p| p.join("oracle/librime-1.19.0-x64/dist"));
        let Some(dist) = dist.into_iter().find(|p| p.is_dir()) else {
            eprintln!("official binaries not found; skipped");
            return None;
        };
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("user_dicts").join(name);
        let _ = fs::remove_dir_all(&dir);
        let pair = Pair { dist, official: dir.join("official"), mine: dir.join("mine") };
        pair.write("installation.yaml", "installation_id: test-device\n");
        Some(pair)
    }

    /// The same file in both folders.
    fn write(&self, name: &str, text: &str) {
        for dir in [&self.official, &self.mine] {
            let path = dir.join(name);
            fs::create_dir_all(path.parent().expect("a file in a folder")).expect("creates the folder");
            fs::write(path, text).expect("writes");
        }
    }

    fn librime(&self, args: &[&str]) -> (bool, String) {
        self.librime_in(&self.official, args)
    }

    fn librime_in(&self, dir: &Path, args: &[&str]) -> (bool, String) {
        let mut path = vec![self.dist.join("lib")];
        path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()));
        let out = Command::new(self.dist.join("bin/rime_dict_manager.exe"))
            .args(args)
            .current_dir(dir)
            .env("PATH", std::env::join_paths(path).expect("a path"))
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .expect("rime_dict_manager runs");
        (out.status.success(), String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    fn manager(&self) -> UserDictManager {
        manager_in(&self.mine)
    }

    /// Runs both and compares the outcome.
    fn both(&self, args: &[&str]) -> bool {
        let (ok, said) = self.librime(args);
        let m = self.manager();
        let file = |f: &str| self.mine.join(f);
        let mine = match *args {
            ["-l"] => (true, m.list().join("\r\n")),
            ["-s"] => (m.synchronize_all(), said.clone()),
            ["-b", dict] => (m.backup(dict), String::new()),
            ["-r", f] => (m.restore(&file(f)), String::new()),
            ["-e", dict, f] => match m.export(dict, &file(f)) {
                Some(n) => (true, format!("exported {n} entries.")),
                None => (false, String::new()),
            },
            ["-i", dict, f] => match m.import(dict, &file(f)) {
                Some(n) => (true, format!("imported {n} entries.")),
                None => (false, String::new()),
            },
            _ => panic!("{args:?}"),
        };
        assert_eq!(mine, (ok, said), "{args:?}");
        ok
    }

    fn same(&self, file: &str) {
        let read = |dir: &Path| fs::read(dir.join(file)).unwrap_or_else(|e| panic!("{}: {e}", dir.join(file).display()));
        let (mine, official) = (read(&self.mine), read(&self.official));
        let lines = |b: &[u8]| b.split(|&c| c == b'\n').map(|l| String::from_utf8_lossy(l).into_owned()).collect::<Vec<_>>();
        for (i, (a, b)) in lines(&mine).iter().zip(&lines(&official)).enumerate() {
            assert_eq!(a, b, "{file}, line {}", i + 1);
        }
        assert!(mine == official, "{file}: {} bytes here, {} there", mine.len(), official.len());
    }

    fn backup_is_same(&self, dict: &str) {
        assert!(self.both(&["-b", dict]));
        self.same(&format!("sync/test-device/{dict}.userdb.txt"));
        assert!(self.both(&["-e", dict, "export.txt"]));
        self.same("export.txt");
    }
}

fn manager_in(dir: &Path) -> UserDictManager {
    let traits = Traits { shared_data_dir: dir.join("shared"), user_data_dir: dir.into(), ..Default::default() };
    let mut d = Deployer::new(traits).with_logger(|m| eprintln!("{m}"));
    d.user_id = "test-device".to_string();
    UserDictManager::new(&d)
}

/// `n` words with pseudo-random values; neighbours of `offset` overlap.
fn snapshot(name: &str, user: &str, tick: u64, offset: usize, n: usize) -> String {
    let mut s = format!(
        "# Rime user dictionary\r\n#@/db_name\t{name}\r\n#@/db_type\tuserdb\r\n#@/rime_version\t1.13.1\r\n\
         #@/tick\t{tick}\r\n#@/user_id\t{user}\r\n"
    );
    let mut seed = tick;
    for i in offset..offset + n {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        let d = (seed >> 40) as f64 * 10f64.powi((seed % 17) as i32 - 14);
        let c = (seed >> 8) as i32 % 40 - 6;
        let code = i.wrapping_mul(2_654_435_761) % 5003;
        writeln!(s, "ab cd{code:x} \t\u{8bcd}{i}\tc={c} d={d} t={}\r", seed % tick).expect("writes");
    }
    s
}

#[test]
fn restore_import_export_backup() {
    let Some(p) = Pair::new("steps") else { return };
    p.write("a.userdb.txt", &snapshot("t.userdb", "someone", 500, 0, 3000));
    p.write("b.userdb.txt", &snapshot("t", "test-device", 900, 1500, 9000));
    // values as they may look after years, a missing tick, comments
    let mut odd = format!("{HEAD}#@bad line\r\n# comment\r\n\r\n");
    for (i, v) in ["c=1 d=0.5 t=9", "c=3 d=1e400 t=4", "c=6 d=nan t=4", "c=x d=1 t=4", "d=7", "", "c=-4 d=2 t=2"].iter().enumerate() {
        writeln!(odd, "k{i:02} \tw\t{v}\r").expect("writes");
    }
    odd.push_str("nospace\tw\tc=1 d=1 t=1\textra\r\ndup \tw\tc=9 d=9 t=1\r\ndup \tw\tc=2 d=2 t=2\r\n\tempty\tc=1\r\n");
    p.write("odd.userdb.txt", &odd);

    assert!(p.both(&["-r", "odd.userdb.txt"]), "a new dictionary from a snapshot without a tick count");
    p.backup_is_same("t");
    assert!(p.both(&["-r", "a.userdb.txt"]));
    p.backup_is_same("t");
    assert!(p.both(&["-r", "b.userdb.txt"]));
    assert!(p.both(&["-r", "a.userdb.txt"]), "an old one after a newer one");
    p.backup_is_same("t");

    let mut table = String::from("# Rime user dictionary export\n#@/tick\t5\n");
    for i in 0..4000 {
        writeln!(table, "\u{8bcd}{i}\tab cd{:x}\t{}", i * 2_654_435_761usize % 5003, (i as i32 * 7) % 90 - 20).expect("writes");
    }
    table.push_str("w\t fresh one \t12abc\nw\tfresh two\nw\tthree\tx\nw\tdup\t-1\nw\tdup\t5\nw\tk00\t-3\n\tbad\t1\nbad\n");
    p.write("table.txt", &table);
    assert!(p.both(&["-i", "t", "table.txt"]));
    p.backup_is_same("t");
    assert!(p.both(&["-l"]));
}

#[test]
fn synchronize_with_several_devices() {
    let Some(p) = Pair::new("sync") else { return };
    p.write("a.userdb.txt", &snapshot("t", "someone", 400, 0, 5000));
    p.write("u.userdb.txt", &snapshot("u", "someone", 50, 0, 70));
    assert!(p.both(&["-r", "a.userdb.txt"]) && p.both(&["-r", "u.userdb.txt"]));
    // three other devices, one of them with an old name in the file, one empty, one that knows only one dictionary
    p.write("sync/alpha/t.userdb.txt", &snapshot("t.userdb", "alpha", 1000, 2000, 6000));
    p.write("sync/beta/t.userdb.txt", &snapshot("t", "beta", 700, 7000, 2500));
    p.write("sync/beta/u.userdb.txt", &snapshot("u", "beta", 60, 30, 70));
    p.write("sync/gamma/t.userdb.txt", HEAD);
    p.write("sync/a file.txt", "");
    for _ in 0..3 {
        // from the second time on our own snapshot is merged as well
        assert!(p.both(&["-s"]));
        for dict in ["t", "u"] {
            p.same(&format!("sync/test-device/{dict}.userdb.txt"));
        }
    }
    // a snapshot for another dictionary than its name says, and one that cannot be used
    p.write("sync/delta/t.userdb.txt", &snapshot("u", "delta", 80, 10, 90));
    assert!(p.both(&["-s"]));
    p.write("sync/epsilon/t.userdb.txt", "# Rime user dictionary\r\n#@/db_type\ttabledb\r\na \tb\tc=1 d=1 t=1\r\n");
    assert!(!p.both(&["-s"]));
    for dict in ["t", "u"] {
        p.backup_is_same(dict);
    }
}

#[test]
fn failures() {
    let Some(p) = Pair::new("failures") else { return };
    p.write("empty.userdb.txt", "");
    p.write("no name.userdb.txt", "#@/db_type\tuserdb\r\na \tb\tc=1 d=1 t=1\r\n");
    p.write("empty name.userdb.txt", "#@/db_name\t.userdb\r\n#@/db_type\tuserdb\r\na \tb\tc=1 d=1 t=1\r\n");
    p.write("other type.userdb.txt", "#@/db_name\tx\r\n#@/db_type\ttabledb\r\na \tb\tc=1 d=1 t=1\r\n");
    for bad in ["missing.userdb.txt", "empty.userdb.txt", "no name.userdb.txt", "empty name.userdb.txt", "other type.userdb.txt"] {
        assert!(!p.both(&["-r", bad]), "{bad}");
    }
    assert!(p.both(&["-l"]), "failures leave nothing behind");
    assert!(!p.both(&["-b", "nobody"]));
    assert!(!p.both(&["-e", "nobody", "out.txt"]));
}

#[test]
fn takes_over_what_librime_has_left() {
    let Some(p) = Pair::new("leveldb") else { return };
    p.write("a.userdb.txt", &snapshot("t", "someone", 400, 0, 20_000));
    p.write("b.userdb.txt", &snapshot("t", "someone", 800, 9000, 20_000));
    for f in ["a.userdb.txt", "b.userdb.txt"] {
        assert!(p.librime(&["-r", f]).0);
    }
    let (from, to) = (p.official.join("t.userdb"), p.mine.join("t.userdb"));
    fs::create_dir_all(&to).expect("creates the folder");
    for f in fs::read_dir(from).expect("a database").flatten().filter(|f| f.file_name() != "LOCK") {
        fs::copy(f.path(), to.join(f.file_name())).expect("copies");
    }
    p.backup_is_same("t");
    p.write("sync/alpha/t.userdb.txt", &snapshot("t", "alpha", 1000, 2000, 6000));
    assert!(p.both(&["-s"]));
    p.backup_is_same("t");

    // and back: librime reads what we have written
    let back = p.mine.with_file_name("back");
    fs::create_dir_all(&back).expect("creates the folder");
    fs::write(back.join("installation.yaml"), "installation_id: test-device\n").expect("writes");
    fs::copy(p.mine.join("sync/test-device/t.userdb.txt"), back.join("t.userdb.txt")).expect("copies");
    assert!(p.librime_in(&back, &["-r", "t.userdb.txt"]).0);
    assert_eq!(p.librime_in(&back, &["-e", "t", "export.txt"]), p.librime(&["-e", "t", "export.txt"]));
    let words = |dir: &Path| {
        let text = fs::read_to_string(dir.join("export.txt")).expect("reads");
        text.lines().filter(|l| !l.starts_with('#')).map(str::to_string).collect::<Vec<_>>()
    };
    assert_eq!(words(&back), words(&p.official));
}
