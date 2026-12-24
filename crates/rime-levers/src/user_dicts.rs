// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! lever/user_dict_manager.{h,cc}
//!
//! librime merges by reading and writing record after record in the database. Here a dictionary is read as a whole,
//! merged with all snapshots in one pass and written as a whole. The records are the same.
use crate::Deployer;
use crate::deployer::Logger;
use rayon::prelude::*;
use rime_config::RIME_VERSION;
use rime_dict::user::{DbClass, UserDb};
use rime_userdb_io::{Entries, Snapshot, Value, import_value, merge_value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const EXTENSION: &str = ".userdb";
const SNAPSHOT_EXTENSION: &str = ".userdb.txt";

pub(crate) type Meta = Vec<(String, String)>;

/// Works on the dictionaries in the user's folder. Nobody else may have them open.
pub struct UserDictManager {
    pub(crate) user_dir: PathBuf,
    sync_dir: PathBuf,
    pub(crate) user_id: String,
    discard_aged: bool,
    logger: Logger,
}

/// An open dictionary, and whether it was there before.
pub(crate) struct Opened {
    pub db: Rc<UserDb>,
    pub existed: bool,
}

impl UserDictManager {
    /// `installation_update` must have run: it knows the folder for synchronization and the name of this device.
    pub fn new(deployer: &Deployer) -> UserDictManager {
        UserDictManager {
            user_dir: deployer.dirs.user.clone(),
            sync_dir: deployer.sync_dir.clone(),
            user_id: deployer.user_id.clone(),
            discard_aged: deployer.discard_aged_words(),
            logger: deployer.logger().clone(),
        }
    }

    pub(crate) fn log(&self, message: impl AsRef<str>) {
        (self.logger)(message.as_ref());
    }

    /// Names of all dictionaries.
    pub fn list(&self) -> Vec<String> {
        let entries = std::fs::read_dir(&self.user_dir).into_iter().flatten().flatten();
        entries.filter_map(|e| Some(e.file_name().to_str()?.strip_suffix(EXTENSION)?.to_string())).collect()
    }

    pub(crate) fn open(&self, name: &str, create: bool) -> Option<Opened> {
        let existed = stored_as(&self.user_dir.join(format!("{name}{EXTENSION}"))).is_some();
        if !existed && !create {
            self.log(format!("Error opening db '{name}' read-only."));
            return None;
        }
        match UserDb::open(&self.user_dir, name, DbClass::User, self.discard_aged, &|m| self.log(m)) {
            Ok(db) => Some(Opened { db, existed }),
            Err(e) => {
                self.log(format!("Error opening db '{name}': {e}"));
                None
            }
        }
    }

    /// Writes `<sync dir>/<installation id>/<dict>.userdb.txt`.
    pub fn backup(&self, dict: &str) -> bool {
        let Some(Opened { db, .. }) = self.open(dict, false) else { return false };
        self.write_snapshot(dict, db.meta(), &Records::from_db(&db))
    }

    fn write_snapshot(&self, dict: &str, mut meta: Meta, records: &Records) -> bool {
        if get(&meta, "/user_id") != Some(&self.user_id) {
            // librime also stores this; nobody can tell, because it is done again whenever the id does not match
            for (key, value) in
                [("/db_name", dict), ("/rime_version", RIME_VERSION), ("/db_type", "userdb"), ("/user_id", &self.user_id)]
            {
                set(&mut meta, key, value);
            }
        }
        let dir = self.sync_dir.join(&self.user_id);
        let file = dir.join(format!("{dict}{SNAPSHOT_EXTENSION}"));
        let written = std::fs::create_dir_all(&dir)
            .and_then(|()| rime_userdb_io::write_text(&file, &meta, records.iter()));
        if let Err(e) = &written {
            self.log(format!("failed to create snapshot file '{}' for db '{dict}': {e}", file.display()));
        }
        written.is_ok()
    }

    /// Merges a snapshot into the dictionary it was made from, which is created if necessary.
    pub fn restore(&self, snapshot_file: &Path) -> bool {
        let Some((name, snapshot)) = self.read_snapshot(snapshot_file) else { return false };
        self.merge(&name, &[snapshot]).is_some()
    }

    /// The snapshot and the name of its dictionary.
    fn read_snapshot(&self, file: &Path) -> Option<(String, Snapshot)> {
        let snapshot = match rime_userdb_io::read_text(file) {
            Ok(s) => s,
            Err(e) => {
                self.log(format!("{}: {e}", file.display()));
                return None;
            }
        };
        if snapshot.meta_value("/db_type").is_some_and(|t| t != "userdb") {
            return None;
        }
        // "luna_pinyin.userdb" in old snapshots
        let mut name = snapshot.meta_value("/db_name")?.to_string();
        name.truncate(name.rfind(EXTENSION).unwrap_or(name.len()));
        (!name.is_empty()).then_some((name, snapshot))
    }

    /// Merges snapshots one after another (UserDbMerger). Returns what the dictionary consists of then.
    fn merge(&self, name: &str, snapshots: &[Snapshot]) -> Option<(Meta, Records)> {
        let Opened { db, existed } = self.open(name, true)?;
        let (mut meta, mut records) = (db.meta(), Records::from_db(&db));
        // a dictionary that has never been used counts from 1
        let mut tick = if existed { db.tick() } else { 1 };
        let mut steps: Vec<Step> = Vec::new();
        for s in snapshots.iter().filter(|s| !s.entries.is_empty()) {
            let theirs = s.meta_value("/tick").map_or(0, |_| s.tick());
            steps.push(Step { entries: &s.entries, our_tick: tick, their_tick: theirs });
            tick = tick.max(theirs);
        }
        if !steps.is_empty() {
            records = records.merge(&steps);
            set(&mut meta, "/tick", &tick.to_string());
            set(&mut meta, "/user_id", &self.user_id);
        }
        if get(&meta, "/rime_version").is_none() {
            set(&mut meta, "/rime_version", RIME_VERSION);
        }
        self.store(&db, &records, &meta, tick).then_some((meta, records))
    }

    pub(crate) fn store(&self, db: &UserDb, records: &Records, meta: &Meta, tick: u64) -> bool {
        let result = db.replace_all(&records.to_vec(), meta, tick);
        if let Err(e) = &result {
            self.log(format!("error writing user dictionary '{}': {e}", db.name));
        }
        result.is_ok()
    }

    /// Writes all words that are not deleted as "word, code, commits". Returns their number.
    pub fn export(&self, dict: &str, text_file: &Path) -> Option<usize> {
        let Opened { db, .. } = self.open(dict, false)?;
        let meta = db.meta();
        if get(&meta, "/db_type") != Some("userdb") {
            return None;
        }
        match rime_userdb_io::write_table_export(text_file, &meta, Records::from_db(&db).iter()) {
            Ok(n) => Some(n),
            Err(e) => {
                self.log(format!("{}: {e}", text_file.display()));
                None
            }
        }
    }

    /// Adds the words of a table "word, code, commits"; a negative number deletes one. Returns the number of lines
    /// that were used.
    pub fn import(&self, dict: &str, text_file: &Path) -> Option<usize> {
        let Opened { db, existed } = self.open(dict, true)?;
        let mut meta = db.meta();
        if get(&meta, "/db_type") != Some("userdb") {
            return None;
        }
        // a file that cannot be read counts as an empty one, as in librime
        let table = rime_userdb_io::read_table_export(text_file).unwrap_or_else(|e| {
            self.log(format!("{}: {e}", text_file.display()));
            Vec::new()
        });
        let lines = table.len();
        if lines > 0 || !existed {
            let records = Records::from_db(&db);
            let mut new: BTreeMap<Vec<u8>, Value> = BTreeMap::new();
            for (key, value) in table {
                let old = new.get(&key).copied().or_else(|| records.get(&key));
                new.insert(key, import_value(old, value));
            }
            if !existed {
                for (key, value) in [("/rime_version", RIME_VERSION), ("/user_id", &self.user_id)] {
                    set(&mut meta, key, value);
                }
            }
            if !self.store(&db, &records.overlay(&new), &meta, db.tick()) {
                return None;
            }
        }
        Some(lines)
    }

    /// Merges the snapshots of all devices, this one included, into a dictionary and writes its own snapshot.
    pub fn synchronize(&self, dict: &str) -> bool {
        if let Err(e) = std::fs::create_dir_all(&self.sync_dir) {
            self.log(format!("error creating directory '{}': {e}", self.sync_dir.display()));
            return false;
        }
        let devices = std::fs::read_dir(&self.sync_dir).into_iter().flatten().flatten().map(|d| d.path());
        let files: Vec<PathBuf> = devices
            .filter(|d| d.is_dir())
            .map(|d| d.join(format!("{dict}{SNAPSHOT_EXTENSION}")))
            .filter(|f| f.exists())
            .collect();
        let read: Vec<_> = files.par_iter().map(|f| self.read_snapshot(f)).collect();
        let mut success = true;
        let mut ours = Vec::new();
        for (file, snapshot) in files.iter().zip(read) {
            let merged = match snapshot {
                Some((name, s)) if name == dict => {
                    ours.push(s);
                    true
                }
                // the name inside the file decides
                Some((name, s)) => self.merge(&name, &[s]).is_some(),
                None => false,
            };
            if !merged {
                self.log(format!("failed to merge snapshot file: {}", file.display()));
                success = false;
            }
        }
        let backed_up = if ours.is_empty() {
            self.backup(dict)
        } else {
            self.merge(dict, &ours).is_some_and(|(meta, records)| self.write_snapshot(dict, meta, &records))
        };
        if !backed_up {
            self.log(format!("error backing up user dict '{dict}'."));
        }
        success && backed_up
    }

    pub fn synchronize_all(&self) -> bool {
        let dicts = self.list();
        let failure = dicts.iter().filter(|d| !self.synchronize(d)).count();
        if failure > 0 {
            self.log(format!("failed synchronizing {failure}/{} user dicts.", dicts.len()));
        }
        failure == 0
    }

    /// Converts a dictionary that librime has left; true if there is nothing to do.
    pub fn upgrade(&self, dict: &str) -> bool {
        stored_as(&self.user_dir.join(format!("{dict}{EXTENSION}"))) != Some(Storage::LevelDb)
            || self.open(dict, false).is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Storage {
    LevelDb,
    Snapshot,
}

/// What a folder `*.userdb` holds, without opening it.
fn stored_as(dir: &Path) -> Option<Storage> {
    let names = || {
        let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
        entries.map(|e| e.file_name().to_string_lossy().into_owned())
    };
    if names().any(|n| n.starts_with("words-") && n.ends_with(".bin")) {
        return Some(Storage::Snapshot);
    }
    names().any(|n| n == "CURRENT" || n.ends_with(".ldb") || n.ends_with(".sst")).then_some(Storage::LevelDb)
}

pub(crate) fn get<'m>(meta: &'m Meta, key: &str) -> Option<&'m str> {
    meta.iter().find(|m| m.0 == key).map(|m| m.1.as_str())
}

/// Keeps the order by key in which librime lists metadata.
pub(crate) fn set(meta: &mut Meta, key: &str, value: &str) {
    match meta.binary_search_by(|m| m.0.as_str().cmp(key)) {
        Ok(i) => meta[i].1 = value.to_string(),
        Err(i) => meta.insert(i, (key.to_string(), value.to_string())),
    }
}

/// One snapshot to be merged, and the tick counts at that moment.
struct Step<'a> {
    entries: &'a Entries,
    our_tick: u64,
    their_tick: u64,
}

/// Records in key order, in three allocations.
#[derive(Default)]
pub(crate) struct Records {
    keys: Vec<u8>,
    ends: Vec<usize>,
    values: Vec<Value>,
}

impl Records {
    pub fn from_db(db: &UserDb) -> Records {
        let mut r = Records::default();
        let n = db.snapshot().len();
        r.ends.reserve(n);
        r.values.reserve(n);
        r.keys.reserve(n * 24);
        db.scan("", None, |code, text, value| {
            for part in [code, "\t", text] {
                r.keys.extend_from_slice(part.as_bytes());
            }
            r.ends.push(r.keys.len());
            r.values.push(value);
            true
        });
        r
    }

    fn push(&mut self, key: &[u8], value: Value) {
        self.keys.extend_from_slice(key);
        self.ends.push(self.keys.len());
        self.values.push(value);
    }

    fn len(&self) -> usize {
        self.values.len()
    }

    fn at(&self, i: usize) -> (&[u8], Value) {
        let from = if i == 0 { 0 } else { self.ends[i - 1] };
        (&self.keys[from..self.ends[i]], self.values[i])
    }

    fn iter(&self) -> impl Iterator<Item = (&[u8], Value)> {
        (0..self.len()).map(|i| self.at(i))
    }

    /// Position of the first key that is not less.
    fn lower_bound(&self, key: &[u8]) -> usize {
        let (mut lo, mut hi) = (0, self.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.at(mid).0 < key { lo = mid + 1 } else { hi = mid }
        }
        lo
    }

    pub fn get(&self, key: &[u8]) -> Option<Value> {
        let i = self.lower_bound(key);
        (i < self.len() && self.at(i).0 == key).then(|| self.values[i])
    }

    fn to_vec(&self) -> Vec<(Vec<u8>, Value)> {
        (0..self.len()).into_par_iter().with_min_len(4096).map(|i| (self.at(i).0.to_vec(), self.values[i])).collect()
    }

    fn concat(parts: &[Records]) -> Records {
        let mut all = Records {
            keys: Vec::with_capacity(parts.iter().map(|p| p.keys.len()).sum()),
            ends: Vec::with_capacity(parts.iter().map(Records::len).sum()),
            values: Vec::with_capacity(parts.iter().map(Records::len).sum()),
        };
        for p in parts {
            let base = all.keys.len();
            all.keys.extend_from_slice(&p.keys);
            all.ends.extend(p.ends.iter().map(|e| base + e));
            all.values.extend_from_slice(&p.values);
        }
        all
    }

    /// `new` replaces records with the same key.
    pub fn overlay(&self, new: &BTreeMap<Vec<u8>, Value>) -> Records {
        let mut out = Records { keys: Vec::with_capacity(self.keys.len()), ..Default::default() };
        let mut new = new.iter().peekable();
        for (key, value) in self.iter() {
            while let Some((k, v)) = new.next_if(|n| n.0.as_slice() < key) {
                out.push(k, *v);
            }
            match new.next_if(|n| n.0.as_slice() == key) {
                Some((_, v)) => out.push(key, *v),
                None => out.push(key, value),
            }
        }
        new.for_each(|(k, v)| out.push(k, *v));
        out
    }

    /// Applies the steps in order; the key space is cut into pieces that are merged side by side.
    fn merge(&self, steps: &[Step]) -> Records {
        // cut where the largest source has equal parts
        let largest = steps.iter().map(|s| s.entries).max_by_key(|e| e.len()).filter(|e| e.len() > self.len());
        let total = largest.map_or(self.len(), Entries::len);
        let pieces = (total / 4096).clamp(1, rayon::current_num_threads() * 4);
        let cut = |i: usize| -> &[u8] {
            let at = i * total / pieces;
            match largest {
                Some(e) => e.at(at).map_or(&[], |r| r.0),
                None => self.at(at).0,
            }
        };
        let parts: Vec<Records> = (0..pieces)
            .into_par_iter()
            .map(|i| {
                let from = |n: usize, len: usize, find: &dyn Fn(&[u8]) -> usize| match n {
                    0 => 0,
                    n if n == pieces => len,
                    n => find(cut(n)),
                };
                let own = from(i, self.len(), &|k| self.lower_bound(k))..from(i + 1, self.len(), &|k| self.lower_bound(k));
                let theirs = steps.iter().map(|s| {
                    let bound = |n| from(n, s.entries.len(), &|k| s.entries.lower_bound(k));
                    bound(i)..bound(i + 1)
                });
                self.merge_piece(steps, own, theirs.collect())
            })
            .collect();
        Records::concat(&parts)
    }

    fn merge_piece(
        &self,
        steps: &[Step],
        mut own: std::ops::Range<usize>,
        mut theirs: Vec<std::ops::Range<usize>>,
    ) -> Records {
        let mut out = Records::default();
        loop {
            let first = own.clone().next().map(|i| self.at(i).0);
            let keys = steps.iter().zip(&theirs).filter_map(|(s, r)| s.entries.at(r.clone().next()?).map(|e| e.0));
            let Some(key) = first.into_iter().chain(keys).min() else { return out };
            let mut value = None;
            if first == Some(key) {
                value = own.next().map(|i| self.values[i]);
            }
            for (step, range) in steps.iter().zip(&mut theirs) {
                if let Some((k, v)) = range.clone().next().and_then(|i| step.entries.at(i))
                    && k == key
                {
                    range.next();
                    value = Some(merge_value(value, v, step.our_tick, step.their_tick));
                }
            }
            if let Some(v) = value {
                out.push(key, v);
            }
        }
    }
}
