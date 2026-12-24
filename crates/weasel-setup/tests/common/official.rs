// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! A user folder of the official Weasel, made up for the tests, and what is needed to compare
//! folders. All words in here are invented for the purpose.
#![allow(dead_code)]
use rime_config::DistributionInfo;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;
use weasel_setup::migrate::{Job, Official, Outcome, Pause, Report};

/// A folder with everything a test needs, removed at the end.
pub struct Site(pub PathBuf);
impl Site {
    /// Folder names as people have them.
    pub fn new(name: &str) -> Site {
        Self::plain(&format!("{name} 小 狼毫"))
    }
    /// For the original, which can only use the characters of the system's code page.
    pub fn plain(name: &str) -> Site {
        let root = std::env::temp_dir().join(format!("weasel-setup-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Site(root)
    }
    pub fn source(&self) -> PathBuf {
        self.0.join("官方 用户 Rime")
    }
    pub fn target(&self) -> PathBuf {
        self.0.join("我们的 user RimeRS")
    }
    pub fn official(&self) -> Official {
        Official { user_dir: self.source(), program: None }
    }
    /// Without a server to be ended.
    pub fn migrate(&self, again: bool) -> (Outcome, String) {
        self.migrate_with(again, &|_| None)
    }
    pub fn migrate_with(&self, again: bool, pause: &dyn Fn(Option<&Path>) -> Option<Pause>) -> (Outcome, String) {
        self.migrate_to(again, None, pause)
    }
    /// Into an installation that has a schema of its own.
    pub fn migrate_to(&self, again: bool, own_schema: Option<&str>, pause: &dyn Fn(Option<&Path>) -> Option<Pause>) -> (Outcome, String) {
        let lines = Arc::new(Mutex::new(String::new()));
        let log = {
            let lines = lines.clone();
            Arc::new(move |line: &str| lines.lock().unwrap().extend([line, "\n"]))
        };
        let info = DistributionInfo { name: "小狼毫".into(), code_name: "Weasel".into(), version: "0.1.0".into() };
        let job = Job { official: &self.official(), target: &self.target(), again, info, own_schema, pause, log };
        let outcome = job.run();
        let log = lines.lock().unwrap().clone();
        (outcome, log)
    }
    /// No workshop is left.
    pub fn assert_tidy(&self) {
        let names: Vec<_> = std::fs::read_dir(&self.0).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert!(names.iter().all(|n| !n.to_string_lossy().contains("migrating")), "{names:?}");
    }
}
impl Drop for Site {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn done(outcome: Outcome) -> Report {
    match outcome {
        Outcome::Done(report) => report,
        other => panic!("{other:?}"),
    }
}

pub fn write(file: &Path, text: impl AsRef<[u8]>) {
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

/// Every file below a folder with its contents and time.
pub type Tree = BTreeMap<PathBuf, (Vec<u8>, SystemTime)>;
pub fn tree(folder: &Path) -> Tree {
    fn walk(root: &Path, folder: &Path, all: &mut Tree) {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, all);
            } else {
                let time = entry.metadata().unwrap().modified().unwrap();
                all.insert(path.strip_prefix(root).unwrap().into(), (std::fs::read(&path).unwrap_or_default(), time));
            }
        }
    }
    let mut all = Tree::new();
    walk(folder, folder, &mut all);
    all
}
/// Our dictionaries preallocate a log and touch it when they are opened; the words count.
pub fn contents(folder: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    tree(folder).into_iter().map(|(path, (bytes, _))| (path, bytes)).collect()
}

/// A LevelDB as it is after a while of typing: all records are still in the log. `CURRENT`
/// names no manifest, so readers take every log and table there is, like librime's repair.
pub fn database(folder: &Path, tick: u64, records: &[(&str, &str)]) {
    write(&folder.join("CURRENT"), "MANIFEST-000002\n");
    write(&folder.join("LOCK"), "");
    write(&folder.join("LOG"), "what LevelDB says about itself");
    write(&folder.join("000003.log"), log_file(tick, records));
}
pub fn log_file(tick: u64, records: &[(&str, &str)]) -> Vec<u8> {
    let tick = tick.to_string();
    let meta = [("\x01/db_name", "x"), ("\x01/db_type", "userdb"), ("\x01/tick", tick.as_str()), ("\x01/user_id", "old")];
    let mut batch = 1u64.to_le_bytes().to_vec();
    batch.extend(((meta.len() + records.len()) as u32).to_le_bytes());
    for (key, value) in meta.iter().chain(records) {
        batch.push(1);
        for part in [key.as_bytes(), value.as_bytes()] {
            let mut n = part.len();
            while n >= 128 {
                batch.push(n as u8 | 128);
                n >>= 7;
            }
            batch.push(n as u8);
            batch.extend(part);
        }
    }
    // blocks of 32 KB, a record may go on in the next one
    const BLOCK: usize = 32768;
    let (mut out, mut rest, mut first) = (Vec::new(), &batch[..], true);
    loop {
        let room = BLOCK - out.len() % BLOCK - 7;
        let (part, more) = rest.split_at(rest.len().min(room));
        let kind: u8 = match (first, more.is_empty()) {
            (true, true) => 1,
            (true, false) => 2,
            (false, false) => 3,
            (false, true) => 4,
        };
        let sum = crc32c(&[&[kind], part].concat()).rotate_right(15).wrapping_add(0xa282_ead8);
        out.extend(sum.to_le_bytes());
        out.extend((part.len() as u16).to_le_bytes());
        out.push(kind);
        out.extend(part);
        (rest, first) = (more, false);
        if rest.is_empty() {
            return out;
        }
    }
}
fn crc32c(data: &[u8]) -> u32 {
    let step = |crc: u32, _| (crc >> 1) ^ (0x82f6_3b78 & (crc & 1).wrapping_neg());
    !data.iter().fold(!0, |crc, b| (0..8).fold(crc ^ *b as u32, step))
}

pub const WORDS: [(&str, &str); 5] = [
    ("di \t地", "c=3 d=2.5 t=10"),
    ("tian \t天", "c=7 d=4.25 t=12"),
    ("tian di \t天地", "c=1 d=0.5 t=20"),
    ("xin \t新", "c=-2 d=0 t=8"),
    ("xing xing \t星星", "c=2 d=1.125 t=21"),
];
pub const INSTALLATION: &str = "distribution_code_name: Weasel\ndistribution_name: \"小狼毫\"\ndistribution_version: 0.18.0\ninstall_time: \"Mon Jan  5 10:00:00 2026\"\ninstallation_id: \"the-old-one\"\nrime_version: 1.19.0\n";

/// Everything the official folder of an experienced user has.
pub fn fill(folder: &Path) {
    for (file, text) in [
        ("installation.yaml", INSTALLATION),
        ("user.yaml", "var: {previously_selected_schema: mini}\n"),
        ("default.custom.yaml", "patch: {menu/page_size: 7}\n"),
        ("weasel.custom.yaml", "patch: {style/font_point: 21}\n"),
        ("我的方案.schema.yaml", "schema: {schema_id: 我的方案}\n"),
        ("mine.dict.yaml", "---\nname: mine\nversion: '1'\n...\n天\ttian\n"),
        ("custom_phrase.txt", "地址\tdz\t1\n"),
        ("rime.lua", "-- a script"),
        ("lua/date.lua", "return 1"),
        ("lua/深 处/more.lua", "return 2"),
        ("opencc/emoji.json", "{}"),
        ("sync/another-device/luna.userdb.txt", "# Rime user dictionary\n"),
        // stay behind
        ("build/luna.table.bin", "built"),
        ("log/x.txt", "log"),
        ("rime.weasel.INFO.log", "log"),
        ("something.lock", ""),
    ] {
        write(&folder.join(file), text);
    }
    database(&folder.join("luna.userdb"), 21, &WORDS);
    database(&folder.join("双拼 flypy.userdb"), 5, &WORDS[..2]);
}

/// Words, commit counts and the rest of the values in one of our dictionaries.
pub fn words(user: &Path, name: &str) -> Vec<(String, i32)> {
    let db = rime_dict::user::UserDb::open(user, name, rime_dict::user::DbClass::User, false, &|_| {}).unwrap();
    db.all().into_iter().map(|(k, v)| (String::from_utf8(k).unwrap(), v.commits)).collect()
}
pub fn sorted(words: &[(&str, i32)]) -> Vec<(String, i32)> {
    let mut all: Vec<_> = words.iter().map(|(k, c)| (k.to_string(), *c)).collect();
    all.sort();
    all
}
