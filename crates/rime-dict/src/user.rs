// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! The user dictionary: what the user has typed, how often and how recently.
//!
//! Same records and arithmetic as librime (dict/user_dictionary, dict/user_db, algo/dynamics),
//! stored differently: an immutable sorted snapshot that is memory-mapped, plus everything
//! that changed since in memory and in an append-only log. The log is a mapped file, so
//! learning a word costs no system call and survives a crash of the process.
use crate::blob::{Blob, BlobWriter, Slice, replace_file};
use crate::entry::DictEntry;
use crate::hash::{FxHashMap, fingerprint};
use crate::table::{Table, check_strings, string_at};
use crate::trie::{NONE, Trie, TrieData};
use compact_str::{CompactString, format_compact};
use rayon::prelude::*;
pub use rime_userdb_io::Value;
use smallvec::SmallVec;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::ops::Bound;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

const SNAPSHOT_MAGIC: &[u8; 8] = b"WRuser01";
const LOG_MAGIC: &[u8; 8] = b"WRulog01";
/// Changes kept in the log before they are folded into a new snapshot at startup.
const COMPACT_AFTER: usize = 5000;
/// librime 1.18 and later hide words whose recent use has decayed below this.
const DISCARD_THRESHOLD: f64 = 1e-200;

// ---- arithmetic (algo/dynamics.h) ----
pub fn formula_d(d: f64, t: f64, da: f64, ta: f64) -> f64 {
    d + da * ((ta - t) / 200.0).exp()
}
/// formula_p with everything that depends only on the present tick computed once.
#[derive(Clone, Copy, Debug, Default)]
pub struct Present {
    pub tick: f64,
    growth: f64,
    km: f64,
    /// growth / tick, and 1 / km
    rate: f64,
    per_km: f64,
}
impl Present {
    pub fn new(tick: u64) -> Present {
        let t = tick as f64;
        let (growth, km) = ((1.0 - (-t / 10000.0).exp()).powf(10.0), 1.0 / (1.0 - (-0.005f64).exp()));
        Present { tick: t, growth, km, rate: growth / t, per_km: 1.0 / km }
    }
    /// The part that depends on the number of commits only.
    #[inline]
    fn base(&self, commits: i32) -> f64 {
        (commits as f64 / self.tick) * self.growth
    }
    #[inline]
    pub fn decayed(&self, v: &Value) -> f64 {
        if (v.tick as f64) < self.tick { formula_d(0.0, self.tick, v.dee, v.tick as f64) } else { v.dee }
    }
    #[inline]
    pub fn probability(&self, commits: i32, dee: f64) -> f64 {
        let m = self.base(commits);
        if dee < 20.0 {
            m + (0.5 - m) * (dee / self.km)
        } else {
            m + (1.0 - m) * (4f64.powf(dee / self.km) - 1.0) / 3.0
        }
    }
    /// `probability` for `dee` < 20, but for the last bits.
    #[inline]
    pub fn estimate(&self, commits: i32, dee: f64) -> f64 {
        let m = commits as f64 * self.rate;
        m + (0.5 - m) * (dee * self.per_km)
    }
    /// No word with at most so many commits and this `dee` weighs more.
    pub fn bound(&self, commits: i32, dee: f64) -> f64 {
        let x = dee / self.km;
        (self.base(commits) + (0.5 * x).max((4f64.powf(x) - 1.0) / 3.0)).max(f64::EPSILON)
    }
    /// By which factor the probability of a word may have grown since `then`, if its `dee` was
    /// less than 20.
    #[inline]
    pub fn growth_since(&self, then: &Present) -> f64 {
        // m (1 - x) + x / 2 with x = dee / km: while m grows by `base`, x shrinks by exp(-age)
        const LARGEST: f64 = 0.0998;
        let base = self.rate * (then.tick / then.growth);
        let age = (self.tick - then.tick) / 200.0;
        let decay = (1.0 - age).max(0.0); // less than that
        (base * (1.0 - decay * LARGEST) / (1.0 - LARGEST)).max(1.0) * (1.0 + 1e-9)
    }
    /// By which factor a commit weighed more at this time than `later`, if it did.
    pub fn weight_of_commits_since(&self, later: &Present) -> f64 {
        (self.rate / later.rate).max(1.0) * (1.0 + 1e-9)
    }
    /// What a word weighs before taking the logarithm: never zero.
    #[inline]
    pub fn likelihood(&self, v: &Value) -> f64 {
        let p = self.probability(v.commits, self.decayed(v));
        if p > 0.0 { p } else { f64::EPSILON }
    }
}

// ---- snapshot ----
/// Records sorted by key. Words with the same code form a group.
#[derive(Clone)]
pub struct UserSnapshot {
    blob: Blob,
    code_at: Slice<u32>,
    codes: Slice<u8>,
    first: Slice<u32>,
    text_at: Slice<u32>,
    texts: Slice<u8>,
    commits: Slice<i32>,
    dee: Slice<f64>,
    tick: Slice<u32>,
    /// Members of each group, best first where that can be known in advance: `warm` of them
    /// are still decaying and have to be weighed at the time of the query; then come words
    /// whose weight depends on the number of commits only; deleted words come last.
    order: Slice<u32>,
    warm: Slice<u32>,
    alive: Slice<u32>,
    meta: Slice<u8>,
}

fn split_key(key: &[u8]) -> Option<(&str, &str)> {
    let i = memchr::memchr(b'\t', key)?;
    Some((std::str::from_utf8(&key[..i]).ok()?, std::str::from_utf8(&key[i + 1..]).ok()?))
}

impl UserSnapshot {
    /// `items` in key order. `tick` is the present tick count.
    pub fn build<'a>(
        items: impl Iterator<Item = (&'a [u8], Value)>,
        meta: &[(String, String)],
        tick: u64,
        discard_aged: bool,
        generation: u64,
    ) -> Vec<u8> {
        let (mut code_at, mut codes, mut first) = (vec![0u32], Vec::<u8>::new(), Vec::<u32>::new());
        let (mut text_at, mut texts) = (vec![0u32], Vec::<u8>::new());
        let (mut commits, mut dee, mut ticks) = (Vec::<i32>::new(), Vec::<f64>::new(), Vec::<u32>::new());
        for (key, v) in items {
            let Some((code, text)) = split_key(key) else { continue };
            let last = code_at.len().checked_sub(2).map(|i| &codes[code_at[i] as usize..]);
            if last != Some(code.as_bytes()) {
                codes.extend_from_slice(code.as_bytes());
                code_at.push(codes.len() as u32);
                first.push(commits.len() as u32);
            }
            texts.extend_from_slice(text.as_bytes());
            text_at.push(texts.len() as u32);
            commits.push(v.commits);
            dee.push(v.dee);
            ticks.push(v.tick.min(u32::MAX as u64) as u32);
        }
        first.push(commits.len() as u32);
        let now = Present::new(tick + 1);
        // 0 deleted, 1 constant weight, 2 still decaying
        let class = |i: u32| -> u8 {
            let i = i as usize;
            let v = Value { commits: commits[i], dee: dee[i], tick: ticks[i] as u64 };
            if v.commits < 0 {
                return 0;
            }
            let d = now.decayed(&v);
            if discard_aged && v.tick != 0 && d <= DISCARD_THRESHOLD {
                return 0;
            }
            // Constant once the decaying part no longer changes the sum. While the tick count is
            // small the base still grows, so be generous.
            let m = now.base(v.commits);
            if discard_aged && v.tick != 0 {
                return 2; // it will disappear one day
            }
            if v.commits == 0 { 1 + (now.probability(0, d) > 0.0) as u8 } else { 1 + (d / now.km > m * 1e-20) as u8 }
        };
        let mut order: Vec<u32> = (0..commits.len() as u32).collect();
        let (mut warm, mut alive) = (Vec::with_capacity(first.len()), Vec::with_capacity(first.len()));
        for w in first.windows(2) {
            let group = &mut order[w[0] as usize..w[1] as usize];
            // stable: equal weights stay in key order
            group.sort_by_key(|&i| {
                let k = class(i);
                (std::cmp::Reverse(k), if k == 1 { std::cmp::Reverse(commits[i as usize]) } else { std::cmp::Reverse(0) })
            });
            warm.push(group.iter().take_while(|&&i| class(i) == 2).count() as u32);
            alive.push(group.iter().take_while(|&&i| class(i) > 0).count() as u32);
        }
        let mut m = Vec::new();
        for (k, v) in meta {
            m.extend_from_slice(format!("{k}\t{v}\n").as_bytes());
        }
        let size = codes.len() + texts.len() + commits.len() * 24 + code_at.len() * 16 + 65536;
        let mut w = BlobWriter::new(SNAPSHOT_MAGIC, [tick, discard_aged as u64, generation, fingerprint(1, &codes)], size);
        w.add(&code_at).add(&codes).add(&first).add(&text_at).add(&texts).add(&commits).add(&dee).add(&ticks);
        w.add(&order).add(&warm).add(&alive).add(&m);
        w.finish()
    }
    pub fn open(path: &Path) -> Option<UserSnapshot> {
        Self::from_blob(Blob::open(path, SNAPSHOT_MAGIC)?)
    }
    pub fn from_bytes(b: &[u8]) -> Option<UserSnapshot> {
        Self::from_blob(Blob::from_bytes(b, SNAPSHOT_MAGIC)?)
    }
    fn from_blob(blob: Blob) -> Option<UserSnapshot> {
        let s = UserSnapshot {
            code_at: blob.section(0)?,
            codes: blob.section(1)?,
            first: blob.section(2)?,
            text_at: blob.section(3)?,
            texts: blob.section(4)?,
            commits: blob.section(5)?,
            dee: blob.section(6)?,
            tick: blob.section(7)?,
            order: blob.section(8)?,
            warm: blob.section(9)?,
            alive: blob.section(10)?,
            meta: blob.section(11)?,
            blob,
        };
        let (n, g) = (s.commits.len(), s.warm.len());
        let ok = s.dee.len() == n
            && s.tick.len() == n
            && s.order.len() == n
            && s.alive.len() == g
            && s.first.len() == g + 1
            && s.code_at.len() == g + 1
            && s.text_at.len() == n + 1
            && s.first[g] as usize == n;
        ok.then_some(s)
    }
    /// A full check of offsets and encodings, for files that may have been damaged.
    pub fn verify(&self) -> bool {
        check_strings(&self.code_at, &self.codes, self.num_groups())
            && check_strings(&self.text_at, &self.texts, self.len())
            && self.first.is_sorted()
            && self.order.iter().all(|&i| (i as usize) < self.len())
    }
    pub fn len(&self) -> usize {
        self.commits.len()
    }
    pub fn is_empty(&self) -> bool {
        self.commits.is_empty()
    }
    pub fn num_groups(&self) -> usize {
        self.warm.len()
    }
    pub fn tick(&self) -> u64 {
        self.blob.tag(0)
    }
    /// Identifies the list of codes, for indexes built over it.
    pub fn codes_fingerprint(&self) -> u64 {
        self.blob.tag(3) ^ self.num_groups() as u64
    }
    /// "ni hao " with the trailing space.
    #[inline]
    pub fn code(&self, group: u32) -> &str {
        string_at(&self.code_at, &self.codes, group)
    }
    #[inline]
    pub fn text(&self, i: u32) -> &str {
        string_at(&self.text_at, &self.texts, i)
    }
    #[inline]
    pub fn value(&self, i: u32) -> Value {
        let i = i as usize;
        Value { commits: self.commits[i], dee: self.dee[i], tick: self.tick[i] as u64 }
    }
    #[inline]
    pub fn commits(&self, i: u32) -> i32 {
        self.commits[i as usize]
    }
    /// Words of a group that are still decaying, and those with a constant weight, best first.
    #[inline]
    pub fn group(&self, g: u32) -> (&[u32], &[u32]) {
        let (lo, g) = (self.first[g as usize] as usize, g as usize);
        let (w, a) = (self.warm[g] as usize, self.alive[g] as usize);
        (&self.order[lo..lo + w], &self.order[lo + w..lo + a])
    }
    pub fn most_commits(&self) -> i32 {
        self.commits.iter().copied().max().unwrap_or(0)
    }
    /// All words that are still decaying.
    pub fn all_warm(&self) -> impl Iterator<Item = u32> + '_ {
        (0..self.num_groups()).filter(|&g| self.warm[g] > 0).flat_map(|g| self.group(g as u32).0.iter().copied())
    }
    pub fn members(&self, g: u32) -> std::ops::Range<u32> {
        self.first[g as usize]..self.first[g as usize + 1]
    }
    pub fn group_of(&self, i: u32) -> u32 {
        self.first.partition_point(|&f| f <= i) as u32 - 1
    }
    /// The first group whose code is not less than `code`.
    pub fn lower_group(&self, code: &str) -> u32 {
        let (mut lo, mut hi) = (0, self.num_groups() as u32);
        while lo < hi {
            let m = lo + (hi - lo) / 2;
            if self.code(m).as_bytes() < code.as_bytes() { lo = m + 1 } else { hi = m }
        }
        lo
    }
    pub fn find(&self, code: &str, text: &str) -> Option<u32> {
        let g = self.lower_group(code);
        if g as usize >= self.num_groups() || self.code(g) != code {
            return None;
        }
        let r = self.members(g);
        let (mut lo, mut hi) = (r.start, r.end);
        while lo < hi {
            let m = lo + (hi - lo) / 2;
            if self.text(m).as_bytes() < text.as_bytes() { lo = m + 1 } else { hi = m }
        }
        (lo < r.end && self.text(lo) == text).then_some(lo)
    }
    /// The first record whose key is not less than `key`.
    fn lower_bound(&self, key: &[u8]) -> u32 {
        let (mut lo, mut hi) = (0, self.len() as u32);
        while lo < hi {
            let m = lo + (hi - lo) / 2;
            let (c, t) = (self.code(self.group_of(m)).as_bytes(), self.text(m).as_bytes());
            let k = c.iter().chain(b"\t").chain(t);
            if k.lt(key.iter()) { lo = m + 1 } else { hi = m }
        }
        lo
    }
    fn meta(&self) -> Vec<(String, String)> {
        String::from_utf8_lossy(&self.meta)
            .lines()
            .filter_map(|l| l.split_once('\t').map(|(k, v)| (k.into(), v.into())))
            .collect()
    }
}

// ---- log ----
/// Record: length of the key (u32, never 0), checksum (u32), value (24 bytes), key.
struct Log {
    path: PathBuf,
    map: Option<memmap2::MmapMut>,
    at: usize,
}
const LOG_CHUNK: u64 = 1 << 20;
impl Log {
    fn record_sum(key: &[u8], v: &Value) -> u32 {
        let mut b = [0u8; 24];
        b[..8].copy_from_slice(&v.tick.to_le_bytes());
        b[8..16].copy_from_slice(&v.dee.to_bits().to_le_bytes());
        b[16..20].copy_from_slice(&v.commits.to_le_bytes());
        fingerprint(fingerprint(3, &b), key) as u32
    }
    fn open(path: PathBuf, mut each: impl FnMut(&[u8], Value)) -> std::io::Result<Log> {
        let mut log = Log { path, map: None, at: 8 };
        let known = std::fs::metadata(&log.path).is_ok_and(|m| m.len() >= 8);
        log.grow(8)?;
        let m = log.map.as_mut().expect("just mapped");
        if !known || &m[..8] != LOG_MAGIC {
            m[..].fill(0);
            m[..8].copy_from_slice(LOG_MAGIC);
            return Ok(log);
        }
        let mut at = 8;
        while let Some(h) = m.get(at..at + 32) {
            let n = u32::from_le_bytes(h[..4].try_into().unwrap()) as usize;
            let Some(key) = m.get(at + 32..at + 32 + n).filter(|_| n > 0) else { break };
            let v = Value {
                tick: u64::from_le_bytes(h[8..16].try_into().unwrap()),
                dee: f64::from_bits(u64::from_le_bytes(h[16..24].try_into().unwrap())),
                commits: i32::from_le_bytes(h[24..28].try_into().unwrap()),
            };
            if u32::from_le_bytes(h[4..8].try_into().unwrap()) != Self::record_sum(key, &v) {
                break; // torn by a power failure: everything before it is good
            }
            each(key, v);
            at = (at + 32 + n).next_multiple_of(8);
        }
        m[at..].fill(0);
        log.at = at;
        Ok(log)
    }
    fn grow(&mut self, need: usize) -> std::io::Result<()> {
        self.map = None;
        let f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&self.path)?;
        let size = f.metadata()?.len().max((need as u64).next_multiple_of(LOG_CHUNK));
        f.set_len(size)?;
        // SAFETY: the file belongs to this dictionary; other processes are kept out by the lock.
        self.map = Some(unsafe { memmap2::MmapMut::map_mut(&f)? });
        Ok(())
    }
    fn append(&mut self, key: &[u8], v: &Value) -> std::io::Result<()> {
        let end = (self.at + 32 + key.len()).next_multiple_of(8);
        if self.map.as_ref().is_none_or(|m| m.len() < end + 32) {
            self.grow(end + 32)?;
        }
        let m = self.map.as_mut().expect("mapped above");
        let r = &mut m[self.at..end];
        r[32..32 + key.len()].copy_from_slice(key);
        r[24..28].copy_from_slice(&v.commits.to_le_bytes());
        r[16..24].copy_from_slice(&v.dee.to_bits().to_le_bytes());
        r[8..16].copy_from_slice(&v.tick.to_le_bytes());
        r[4..8].copy_from_slice(&Self::record_sum(key, v).to_le_bytes());
        // the length makes the record valid, so it is written last
        r[..4].copy_from_slice(&(key.len() as u32).to_le_bytes());
        self.at = end;
        Ok(())
    }
}

// ---- database ----
/// A record that is not (or no longer) as the snapshot has it.
pub struct Changed {
    pub code: CompactString,
    pub text: CompactString,
    pub value: Value,
    /// Position in the snapshot, if it was there.
    pub base: Option<u32>,
    /// Taken back; the slot stays because indexes refer to it.
    pub void: bool,
}

struct Transaction {
    id: u64,
    tick: u64,
    /// (record, value before); `None` for a record created by the transaction.
    undo: Vec<(u32, Option<Value>)>,
}

/// How a database is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbClass {
    /// Snapshot and log in a directory `<name>.userdb`.
    User,
    /// `<name>.txt`: word, code, weight; read-only (custom_phrase.txt).
    Stable,
    /// `<name>.userdb.txt`, rewritten when closed.
    PlainUser,
}

pub struct UserDb {
    pub name: String,
    dir: PathBuf,
    class: DbClass,
    discard_aged: bool,
    snapshot: UserSnapshot,
    log: RefCell<Option<Log>>,
    changed: RefCell<Vec<Changed>>,
    /// "code\ttext" → index in `changed`.
    by_key: RefCell<BTreeMap<Box<[u8]>, u32>>,
    /// Snapshot records that `changed` replaces: one bit each.
    replaced: RefCell<Vec<u64>>,
    tick: Cell<u64>,
    transaction: RefCell<Option<Transaction>>,
    transactions: Cell<u64>,
    attached: RefCell<Vec<Rc<UserIndex>>>,
    /// Counts changes, so that others can tell whether what they derived is still right.
    version: Cell<u64>,
    /// Most commits of a changed record, and the greatest `dee`, as of a time.
    peak: Cell<(i32, f64, u64)>,
    _lock: Option<std::fs::File>,
}

/// Snapshot files are numbered; the highest complete one counts.
fn generation(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_prefix("words-")?.strip_suffix(".bin")?.parse().ok())
        .max()
        .unwrap_or(0)
}
fn words_path(dir: &Path, g: u64) -> PathBuf {
    dir.join(format!("words-{g}.bin"))
}
fn log_path(dir: &Path, g: u64) -> PathBuf {
    dir.join(format!("log-{g}.bin"))
}

impl UserDb {
    /// Opens `<user_dir>/<name>.userdb`, creating it if necessary. A directory left by librime
    /// (LevelDB) is converted; its files stay where they are.
    pub fn open(user_dir: &Path, name: &str, class: DbClass, discard_aged: bool, log: &dyn Fn(String)) -> Result<Rc<UserDb>, String> {
        let dir = user_dir.join(match class {
            DbClass::User => format!("{name}.userdb"),
            DbClass::Stable => format!("{name}.txt"),
            DbClass::PlainUser => format!("{name}.userdb.txt"),
        });
        if class != DbClass::User {
            let source = match class {
                DbClass::Stable => read_stable(&dir),
                _ => rime_userdb_io::read_text(&dir).map_err(|e| e.to_string()),
            };
            if class == DbClass::Stable && source.is_err() {
                return Err(format!("cannot read {}", dir.display()));
            }
            let s = source.unwrap_or_default();
            let b = UserSnapshot::build(s.entries.iter(), &s.meta, s.meta_value("/tick").map_or(0, |_| s.tick()), discard_aged, 0);
            let snapshot = UserSnapshot::from_bytes(&b).ok_or("cannot build user dictionary")?;
            return Ok(Self::assemble(name, dir, class, discard_aged, snapshot, None, None));
        }
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let lock = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("LOCK.rs"))
            .map_err(|e| e.to_string())?;
        lock.try_lock().map_err(|_| format!("user dictionary '{name}' is in use by another process"))?;
        let mut g = generation(&dir);
        if g == 0 {
            // nothing of ours yet: take over what librime left, or start empty
            let old = if dir.join("CURRENT").exists() || has_tables(&dir) {
                let (s, report) = rime_userdb_io::read_leveldb_with_report(&dir).map_err(|e| e.to_string())?;
                log(format!("converted user dictionary '{name}': {} records, {report:?}", s.entries.len()));
                s
            } else {
                Default::default()
            };
            let mut meta = old.meta.clone();
            for (k, v) in [("/db_name", name), ("/db_type", "userdb"), ("/tick", "0")] {
                if old.meta_value(k).is_none() {
                    meta.push((k.into(), v.into()));
                }
            }
            meta.sort();
            let tick = old.meta_value("/tick").map_or(0, |_| old.tick());
            let b = UserSnapshot::build(old.entries.iter(), &meta, tick, discard_aged, 1);
            replace_file(&words_path(&dir, 1), &b).map_err(|e| e.to_string())?;
            g = 1;
        }
        let snapshot = UserSnapshot::open(&words_path(&dir, g))
            .or_else(|| UserSnapshot::open(&words_path(&dir, g - 1)))
            .ok_or_else(|| format!("user dictionary '{name}' is damaged"))?;
        let mut records: Vec<(Box<[u8]>, Value)> = Vec::new();
        let file = Log::open(log_path(&dir, g), |k, v| records.push((k.into(), v))).map_err(|e| e.to_string())?;
        let db = Self::assemble(name, dir.clone(), class, discard_aged, snapshot, Some(file), Some(lock));
        for (k, v) in &records {
            db.replay(k, *v);
        }
        if records.len() >= COMPACT_AFTER || db.snapshot.blob.tag(1) != discard_aged as u64 {
            drop(db);
            Self::compact(&dir, g, discard_aged)?;
            return Self::open_generation(name, dir, g + 1, discard_aged);
        }
        // files of older generations are no longer needed
        for old in 1..g {
            let _ = std::fs::remove_file(words_path(&dir, old));
            let _ = std::fs::remove_file(log_path(&dir, old));
        }
        Ok(db)
    }
    fn open_generation(name: &str, dir: PathBuf, g: u64, discard_aged: bool) -> Result<Rc<UserDb>, String> {
        let lock = std::fs::OpenOptions::new().write(true).open(dir.join("LOCK.rs")).map_err(|e| e.to_string())?;
        lock.try_lock().map_err(|_| format!("user dictionary '{name}' is in use by another process"))?;
        let snapshot = UserSnapshot::open(&words_path(&dir, g)).ok_or("the new snapshot cannot be opened")?;
        let file = Log::open(log_path(&dir, g), |_, _| {}).map_err(|e| e.to_string())?;
        Ok(Self::assemble(name, dir, DbClass::User, discard_aged, snapshot, Some(file), Some(lock)))
    }
    /// Folds the log of generation `g` into a new snapshot.
    fn compact(dir: &Path, g: u64, discard_aged: bool) -> Result<(), String> {
        let snapshot = UserSnapshot::open(&words_path(dir, g)).ok_or("snapshot is unreadable")?;
        let mut newer: BTreeMap<Vec<u8>, Value> = BTreeMap::new();
        Log::open(log_path(dir, g), |k, v| _ = newer.insert(k.to_vec(), v)).map_err(|e| e.to_string())?;
        let tick = newer.values().map(|v| v.tick).max().unwrap_or(0).max(snapshot.tick());
        let mut meta = snapshot.meta();
        set_meta(&mut meta, "/tick", &tick.to_string());
        let mut out = rime_items(&snapshot, &newer);
        let b = UserSnapshot::build(out.iter().map(|(k, v)| (&k[..], *v)), &meta, tick, discard_aged, g + 1);
        out.clear();
        replace_file(&words_path(dir, g + 1), &b).map_err(|e| e.to_string())
    }
    fn assemble(
        name: &str,
        dir: PathBuf,
        class: DbClass,
        discard_aged: bool,
        snapshot: UserSnapshot,
        log: Option<Log>,
        lock: Option<std::fs::File>,
    ) -> Rc<UserDb> {
        Rc::new(UserDb {
            name: name.into(),
            dir,
            class,
            discard_aged,
            tick: Cell::new(snapshot.tick()),
            replaced: RefCell::new(vec![0; snapshot.len().div_ceil(64)]),
            snapshot,
            log: RefCell::new(log),
            changed: Default::default(),
            by_key: Default::default(),
            transaction: Default::default(),
            transactions: Cell::new(0),
            attached: Default::default(),
            version: Cell::new(0),
            peak: Cell::new((0, 0.0, 0)),
            _lock: lock,
        })
    }
}

fn has_tables(dir: &Path) -> bool {
    std::fs::read_dir(dir).into_iter().flatten().flatten().any(|e| {
        let n = e.file_name();
        let n = n.to_string_lossy();
        n.ends_with(".ldb") || n.ends_with(".sst")
    })
}

/// custom_phrase.txt: word, code, weight, in any order (dict/table_db.cc).
fn read_stable(path: &Path) -> Result<rime_userdb_io::Snapshot, String> {
    let list = rime_userdb_io::read_table_export(path).map_err(|e| e.to_string())?;
    // written through the text format, the only way to build a Snapshot from single records
    let mut map: BTreeMap<Vec<u8>, Value> = BTreeMap::new();
    for (k, v) in list {
        map.insert(k, v);
    }
    let tmp = std::env::temp_dir().join(format!("wr-phrase-{}-{:x}.txt", std::process::id(), unix_nanos()));
    rime_userdb_io::write_text(&tmp, &[], map.iter().map(|(k, v)| (&k[..], *v))).map_err(|e| e.to_string())?;
    let s = rime_userdb_io::read_text(&tmp).map_err(|e| e.to_string());
    let _ = std::fs::remove_file(&tmp);
    s
}
fn unix_nanos() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos())
}
fn unix_seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}
fn set_meta(meta: &mut Vec<(String, String)>, key: &str, value: &str) {
    match meta.iter_mut().find(|m| m.0 == key) {
        Some(m) => m.1 = value.into(),
        None => {
            meta.push((key.into(), value.into()));
            meta.sort();
        }
    }
}
fn make_key(code: &str, text: &str) -> Box<[u8]> {
    [code.as_bytes(), b"\t", text.as_bytes()].concat().into()
}
/// Snapshot and newer records merged, in key order.
fn rime_items(s: &UserSnapshot, newer: &BTreeMap<Vec<u8>, Value>) -> Vec<(Vec<u8>, Value)> {
    let mut out = Vec::with_capacity(s.len() + newer.len());
    let mut n = newer.iter().peekable();
    for g in 0..s.num_groups() as u32 {
        for i in s.members(g) {
            let key = make_key(s.code(g), s.text(i)).into_vec();
            while let Some((k, v)) = n.next_if(|x| *x.0 < key) {
                out.push((k.clone(), *v));
            }
            match n.next_if(|x| *x.0 == key) {
                Some((k, v)) => out.push((k.clone(), *v)),
                None => out.push((key, s.value(i))),
            }
        }
    }
    out.extend(n.map(|(k, v)| (k.clone(), *v)));
    out
}

impl UserDb {
    pub fn readonly(&self) -> bool {
        self.class == DbClass::Stable
    }
    pub fn class(&self) -> DbClass {
        self.class
    }
    pub fn snapshot(&self) -> &UserSnapshot {
        &self.snapshot
    }
    pub fn tick(&self) -> u64 {
        self.tick.get()
    }
    pub fn version(&self) -> u64 {
        self.version.get()
    }
    pub fn discard_aged(&self) -> bool {
        self.discard_aged
    }
    /// Has this snapshot record been superseded?
    #[inline]
    pub fn is_replaced(&self, i: u32) -> bool {
        self.replaced.borrow()[i as usize / 64] >> (i % 64) & 1 != 0
    }
    pub fn has_replaced(&self) -> bool {
        !self.changed.borrow().is_empty()
    }
    pub fn with_changed<R>(&self, i: u32, f: impl FnOnce(&Changed) -> R) -> R {
        f(&self.changed.borrow()[i as usize])
    }
    /// No changed record has more commits or a greater `dee` than this.
    pub fn peak(&self, now: &Present) -> (i32, f64) {
        let (commits, dee, tick) = self.peak.get();
        (commits, dee * ((tick as f64 - now.tick) / 200.0).exp() * (1.0 + 1e-9))
    }
    fn raise_peak(&self, v: &Value) {
        let (commits, dee, tick) = self.peak.get();
        let t = tick.max(v.tick);
        let at = |dee: f64, tick: u64| dee * ((tick as f64 - t as f64) / 200.0).exp();
        self.peak.set((commits.max(v.commits), at(dee, tick).max(at(v.dee, v.tick)), t));
    }
    /// Is a record visible in lookups?
    pub fn visible(&self, now: &Present, v: &Value) -> bool {
        v.commits >= 0 && !(self.discard_aged && v.tick != 0 && now.decayed(v) <= DISCARD_THRESHOLD)
    }
    pub fn get(&self, code: &str, text: &str) -> Option<Value> {
        let key = make_key(code, text);
        if let Some(&i) = self.by_key.borrow().get(&key) {
            return Some(self.changed.borrow()[i as usize].value);
        }
        self.snapshot.find(code, text).map(|i| self.snapshot.value(i))
    }
    /// Stores a record without logging it. Returns its index and the value it replaces.
    fn store(&self, code: &str, text: &str, v: Value) -> (u32, Option<Value>) {
        self.version.set(self.version.get() + 1);
        self.raise_peak(&v);
        let key = make_key(code, text);
        if let Some(&i) = self.by_key.borrow().get(&key) {
            let old = std::mem::replace(&mut self.changed.borrow_mut()[i as usize].value, v);
            self.attached.borrow().iter().for_each(|a| a.changed(i));
            return (i, Some(old));
        }
        let base = self.snapshot.find(code, text);
        let i = self.changed.borrow().len() as u32;
        self.changed.borrow_mut().push(Changed { code: code.into(), text: text.into(), value: v, base, void: false });
        self.by_key.borrow_mut().insert(key, i);
        if let Some(b) = base {
            self.replaced.borrow_mut()[b as usize / 64] |= 1 << (b % 64);
        }
        for a in self.attached.borrow().iter() {
            a.add(code, i);
        }
        (i, base.map(|b| self.snapshot.value(b)))
    }
    fn replay(&self, key: &[u8], v: Value) {
        if let Some((code, text)) = split_key(key) {
            self.store(code, text, v);
            self.tick.set(self.tick.get().max(v.tick));
        }
    }
    fn write_log(&self, code: &str, text: &str, v: &Value) {
        if let Some(log) = self.log.borrow_mut().as_mut() {
            // a full disk must not stop the user from typing
            let _ = log.append(&make_key(code, text), v);
        }
    }
    /// Stores a record and advances the tick count to that of the record.
    pub fn put(&self, code: &str, text: &str, v: Value) -> bool {
        if self.readonly() {
            return false;
        }
        let (i, old) = self.store(code, text, v);
        self.tick.set(v.tick);
        match self.transaction.borrow_mut().as_mut() {
            Some(t) => {
                if !t.undo.iter().any(|u| u.0 == i) {
                    t.undo.push((i, old));
                }
            }
            None => self.write_log(code, text, &v),
        }
        true
    }
    pub fn in_transaction(&self) -> bool {
        self.transaction.borrow().is_some()
    }
    pub fn transaction_id(&self) -> Option<u64> {
        self.transaction.borrow().as_ref().map(|t| t.id)
    }
    /// Commits what is open and starts anew; returns the id of the new transaction.
    pub fn begin(&self) -> u64 {
        self.commit();
        let id = self.transactions.get() + 1;
        self.transactions.set(id);
        *self.transaction.borrow_mut() = Some(Transaction { id, tick: self.tick(), undo: Vec::new() });
        id
    }
    pub fn commit(&self) -> bool {
        let Some(t) = self.transaction.borrow_mut().take() else { return false };
        // in the order of their ticks, so that replaying the log restores the tick count
        let changed = self.changed.borrow();
        let mut list: SmallVec<[u32; 16]> = t.undo.iter().map(|u| u.0).collect();
        list.sort_by_key(|&i| changed[i as usize].value.tick);
        for i in list {
            let c = &changed[i as usize];
            self.write_log(&c.code, &c.text, &c.value);
        }
        true
    }
    pub fn abort(&self) -> bool {
        let Some(t) = self.transaction.borrow_mut().take() else { return false };
        self.version.set(self.version.get() + 1);
        for (i, old) in t.undo {
            let mut changed = self.changed.borrow_mut();
            let c = &mut changed[i as usize];
            match old {
                Some(v) => c.value = v,
                None => {
                    c.void = true;
                    c.value.commits = -1;
                    self.by_key.borrow_mut().remove(&make_key(&c.code, &c.text));
                }
            }
            drop(changed);
            self.attached.borrow().iter().for_each(|a| a.changed(i));
        }
        self.tick.set(t.tick);
        true
    }
    /// Calls `f` for records whose key begins with `prefix`, in key order, after `after` if
    /// given, until it returns false.
    pub fn scan(&self, prefix: &str, after: Option<&[u8]>, mut f: impl FnMut(&str, &str, Value) -> bool) {
        let from: &[u8] = after.unwrap_or(prefix.as_bytes()).max(prefix.as_bytes());
        let lower = if after.is_some_and(|a| a >= prefix.as_bytes()) { Bound::Excluded(from) } else { Bound::Included(from) };
        let newer: Vec<u32> = self
            .by_key
            .borrow()
            .range::<[u8], _>((lower, Bound::Unbounded))
            .take_while(|(k, _)| k.starts_with(prefix.as_bytes()))
            .map(|(_, &i)| i)
            .collect();
        let s = &self.snapshot;
        let mut i = s.lower_bound(from);
        let mut g = if (i as usize) < s.len() { s.group_of(i) } else { s.num_groups() as u32 };
        if after.is_some() && (i as usize) < s.len() && *make_key(s.code(g), s.text(i)) == *from {
            i += 1;
            while (g as usize) < s.num_groups() && i >= s.members(g).end {
                g += 1;
            }
        }
        let changed = self.changed.borrow();
        let mut next = newer.into_iter().map(|k| &changed[k as usize]).peekable();
        while (g as usize) < s.num_groups() {
            let code = s.code(g);
            // the prefix may reach into the text
            let inside = code.starts_with(prefix) || (prefix.starts_with(code) && prefix.as_bytes().get(code.len()) == Some(&b'\t'));
            if !inside {
                break;
            }
            for k in i..s.members(g).end {
                let text = s.text(k);
                if code.len() < prefix.len() && !text.starts_with(&prefix[code.len() + 1..]) {
                    continue;
                }
                while let Some(c) = next.next_if(|c| (c.code.as_bytes(), c.text.as_bytes()) < (code.as_bytes(), text.as_bytes())) {
                    if !f(&c.code, &c.text, c.value) {
                        return;
                    }
                }
                if !self.is_replaced(k) && !f(code, text, s.value(k)) {
                    return;
                }
            }
            i = s.members(g).end;
            g += 1;
        }
        for c in next {
            if !f(&c.code, &c.text, c.value) {
                return;
            }
        }
    }
    /// All metadata with the present tick count.
    pub fn meta(&self) -> Vec<(String, String)> {
        let mut m = self.snapshot.meta();
        set_meta(&mut m, "/tick", &self.tick().to_string());
        m
    }
    /// Every record in key order, for backup and export.
    pub fn all(&self) -> Vec<(Vec<u8>, Value)> {
        let mut out = Vec::with_capacity(self.snapshot.len());
        self.scan("", None, |c, t, v| {
            out.push((make_key(c, t).into_vec(), v));
            true
        });
        out
    }
    /// Replaces the contents (restore, synchronization); takes effect when opened again.
    pub fn replace_all(&self, items: &[(Vec<u8>, Value)], meta: &[(String, String)], tick: u64) -> Result<(), String> {
        let g = generation(&self.dir) + 1;
        let b = UserSnapshot::build(items.iter().map(|(k, v)| (&k[..], *v)), meta, tick, self.discard_aged, g);
        replace_file(&words_path(&self.dir, g), &b).map_err(|e| e.to_string())
    }
    /// The index of this dictionary for a set of syllables; built once and kept in a file.
    pub fn attach(&self, table: &Rc<Table>) -> Rc<UserIndex> {
        let print = UserIndex::print(&self.snapshot, table);
        if let Some(a) = self.attached.borrow().iter().find(|a| a.print == print) {
            return a.clone();
        }
        let path = (self.class == DbClass::User).then(|| self.dir.join("syllables.bin"));
        let index = Rc::new(UserIndex::open_or_build(path.as_deref(), &self.snapshot, table, print));
        for (i, c) in self.changed.borrow().iter().enumerate().filter(|(_, c)| !c.void) {
            index.add(&c.code, i as u32);
        }
        self.attached.borrow_mut().push(index.clone());
        index
    }
}
impl Drop for UserDb {
    fn drop(&mut self) {
        self.commit();
        if self.class == DbClass::PlainUser {
            let all = self.all();
            let _ = rime_userdb_io::write_text(&self.dir, &self.meta(), all.iter().map(|(k, v)| (&k[..], *v)));
        }
        if let Some(Log { map: Some(m), .. }) = self.log.borrow().as_ref() {
            let _ = m.flush_async();
        }
    }
}

// ---- index by syllables ----
const INDEX_MAGIC: &[u8; 8] = b"WRuidx01";
/// Trie over the codes of a user dictionary, in terms of a table's syllable ids. Codes with
/// other syllables cannot be typed and are left out.
pub struct UserIndex {
    print: u64,
    pub trie: Trie,
    /// Entry of the trie → group of the snapshot.
    groups: Slice<u32>,
    table: Rc<Table>,
    ids: FxHashMap<CompactString, u32>,
    /// Changed records whose code is new.
    pub added: RefCell<AddedTrie>,
    pub changes: RefCell<Changes>,
}
/// Changed records with a code that is in the trie of the index.
#[derive(Default)]
pub struct Changes {
    /// How many changes there were.
    pub count: u32,
    /// For each node of the trie the number of the last change there; empty before the first one.
    pub last: Vec<u32>,
    /// The records of a node.
    pub at: FxHashMap<u32, SmallVec<[u32; 2]>>,
    /// For each changed record its node, or NONE, and the number of its last change.
    pub records: Vec<(u32, u32)>,
}
impl Changes {
    fn note(&mut self, node: u32, item: u32) {
        self.count += 1;
        self.last[node as usize] = self.count;
        self.records[item as usize] = (node, self.count);
    }
}
/// Changed records with new codes. Node 0 is the root.
pub struct AddedTrie {
    pub nodes: Vec<AddedNode>,
}
#[derive(Default)]
pub struct AddedNode {
    pub children: SmallVec<[(u32, u32); 2]>,
    /// Indexes of changed records.
    pub items: SmallVec<[u32; 2]>,
}
impl AddedTrie {
    #[inline]
    pub fn find(&self, node: u32, syllable: u32) -> u32 {
        let c = &self.nodes[node as usize].children;
        match c.binary_search_by_key(&syllable, |x| x.0) {
            Ok(i) => c[i].1,
            Err(_) => NONE,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.nodes.len() == 1
    }
}
impl UserIndex {
    fn print(s: &UserSnapshot, t: &Table) -> u64 {
        t.syllables().fold(s.codes_fingerprint(), |h, x| fingerprint(h, x.as_bytes()))
    }
    fn open_or_build(path: Option<&Path>, s: &UserSnapshot, table: &Rc<Table>, print: u64) -> UserIndex {
        let ids: FxHashMap<CompactString, u32> = table.syllables().enumerate().map(|(i, n)| (n.into(), i as u32)).collect();
        let open = |b: Blob| Some((Trie::open(&b, 0)?, b.section::<u32>(4)?)).filter(|_| b.tag(0) == print);
        let found = path.and_then(|p| Blob::open(p, INDEX_MAGIC)).and_then(open);
        let (trie, groups) = found.unwrap_or_else(|| {
            let b = Self::build(s, &ids, table.num_syllables(), print);
            if let Some(p) = path {
                let _ = replace_file(p, &b);
            }
            Blob::from_bytes(&b, INDEX_MAGIC).and_then(open).expect("just built")
        });
        let added = RefCell::new(AddedTrie { nodes: vec![AddedNode::default()] });
        UserIndex { print, trie, groups, table: table.clone(), ids, added, changes: RefCell::default() }
    }
    fn build(s: &UserSnapshot, ids: &FxHashMap<CompactString, u32>, num_syllables: usize, print: u64) -> Vec<u8> {
        const STEP: usize = 1 << 14;
        // per piece: (group, length of code), codes one after another
        let parts: Vec<(Vec<(u32, u32)>, Vec<u32>)> = (0..s.num_groups().div_ceil(STEP))
            .into_par_iter()
            .map(|p| {
                let (mut list, mut codes) = (Vec::with_capacity(STEP), Vec::with_capacity(STEP * 3));
                for g in p * STEP..((p + 1) * STEP).min(s.num_groups()) {
                    let at = codes.len();
                    let known = s.code(g as u32).split(' ').filter(|x| !x.is_empty()).all(|x| match ids.get(x) {
                        Some(&i) => {
                            codes.push(i);
                            true
                        }
                        None => false,
                    });
                    if known && codes.len() > at {
                        list.push((g as u32, (codes.len() - at) as u32));
                    } else {
                        codes.truncate(at);
                    }
                }
                (list, codes)
            })
            .collect();
        let mut items: Vec<(u32, u32, u32)> = Vec::with_capacity(s.num_groups());
        let mut codes: Vec<u32> = Vec::new();
        for (list, c) in &parts {
            let mut at = codes.len() as u32;
            for &(g, n) in list {
                items.push((g, at, n));
                at += n;
            }
            codes.extend_from_slice(c);
        }
        let code = |i: &(u32, u32, u32)| &codes[i.1 as usize..(i.1 + i.2) as usize];
        // the order of strings is the order of ids unless a syllable has odd characters
        if !items.is_sorted_by(|a, b| code(a) <= code(b)) {
            items.par_sort_by(|a, b| code(a).cmp(code(b)));
        }
        let mut groups: Vec<u32> = Vec::with_capacity(items.len());
        let trie = TrieData::build(num_syllables, items.len(), |i| code(&items[i]), |i| groups.push(items[i].0));
        let mut w = BlobWriter::new(INDEX_MAGIC, [print, 0, 0, 0], trie.label.len() * 16 + groups.len() * 4 + 65536);
        trie.write(&mut w);
        w.add(&groups);
        w.finish()
    }
    /// Groups of words at a node. More than one only if codes differ in spacing.
    #[inline]
    pub fn groups(&self, node: u32) -> &[u32] {
        let r = self.trie.entries(node);
        &self.groups[r.start as usize..r.end as usize]
    }
    fn add(&self, code: &str, item: u32) {
        let mut ids: SmallVec<[u32; 8]> = SmallVec::new();
        for x in code.split(' ').filter(|x| !x.is_empty()) {
            match self.ids.get(x) {
                Some(&i) => ids.push(i),
                None => return,
            }
        }
        if ids.is_empty() {
            return;
        }
        let known = self.trie.walk(&ids);
        if known != NONE {
            let mut c = self.changes.borrow_mut();
            if c.records.len() <= item as usize {
                c.records.resize(item as usize + 1, (NONE, 0));
            }
            if c.last.is_empty() {
                c.last = vec![0; self.trie.len()];
            }
            c.note(known, item);
            c.at.entry(known).or_default().push(item);
            return;
        }
        let mut t = self.added.borrow_mut();
        let mut n = 0u32;
        for id in ids {
            n = match t.nodes[n as usize].children.binary_search_by_key(&id, |c| c.0) {
                Ok(i) => t.nodes[n as usize].children[i].1,
                Err(i) => {
                    let new = t.nodes.len() as u32;
                    t.nodes.push(AddedNode::default());
                    t.nodes[n as usize].children.insert(i, (id, new));
                    new
                }
            };
        }
        t.nodes[n as usize].items.push(item);
    }
    /// The value of a changed record has changed again.
    fn changed(&self, item: u32) {
        let mut c = self.changes.borrow_mut();
        if let Some(&(n, _)) = c.records.get(item as usize).filter(|r| r.0 != NONE) {
            c.note(n, item);
        }
    }
    pub fn table(&self) -> &Rc<Table> {
        &self.table
    }
}

// ---- dictionary ----
/// One translator's view of a database: port of UserDictionary.
pub struct UserDictionary {
    pub db: Rc<UserDb>,
    pub index: Option<Rc<UserIndex>>,
    transaction: Cell<u64>,
    transaction_time: Cell<u64>,
}
impl UserDictionary {
    /// `table` is the system dictionary whose syllables the codes are made of.
    pub fn new(db: Rc<UserDb>, table: Option<&Rc<Table>>) -> UserDictionary {
        let index = table.map(|t| db.attach(t));
        UserDictionary { db, index, transaction: Cell::new(0), transaction_time: Cell::new(0) }
    }
    pub fn name(&self) -> &str {
        &self.db.name
    }
    pub fn readonly(&self) -> bool {
        self.db.readonly()
    }
    /// "ni hao " for a list of syllable ids.
    pub fn translate_code(&self, code: &[i32]) -> Option<CompactString> {
        let t = self.index.as_ref()?.table();
        let mut s = CompactString::default();
        for &c in code {
            let name = t.syllable(u32::try_from(c).ok()?);
            if name.is_empty() {
                return None;
            }
            s.push_str(name);
            s.push(' ');
        }
        Some(s)
    }
    /// `commits` > 0: typed; 0: part of a phrase that was typed; < 0: delete.
    pub fn update_entry(&self, entry: &DictEntry, commits: i32) -> bool {
        self.update_entry_with_prefix(entry, commits, "")
    }
    /// `new_entry_prefix` is put before the code if the word is not known yet.
    pub fn update_entry_with_prefix(&self, entry: &DictEntry, commits: i32, new_entry_prefix: &str) -> bool {
        let mut code = entry.custom_code.clone();
        if code.is_empty() {
            match self.translate_code(&entry.code) {
                Some(c) => code = c,
                None => return false,
            }
        } else if !code.ends_with(' ') {
            code.push(' ');
        }
        let now = self.db.tick();
        let mut v = Value::default();
        if let Some(old) = self.db.get(&code, &entry.text) {
            v = old;
            v.tick = v.tick.min(now); // fix abnormal timestamp
        } else if !new_entry_prefix.is_empty() {
            code = format_compact!("{new_entry_prefix}{code}");
            // as in the C++, a value found under the prefixed key is not read
        }
        let tick = now + 1;
        let d = |x: f64| formula_d(x, tick as f64, v.dee, v.tick as f64);
        if commits > 0 {
            v.dee = d(commits as f64);
            v.commits = v.commits.wrapping_abs() + commits;
        } else if commits == 0 {
            v.dee = d(0.1);
        } else {
            v.dee = d(0.0);
            v.commits = (-v.commits).min(-1);
        }
        v.tick = tick;
        self.db.put(&code, &entry.text, v.as_stored())
    }
    pub fn new_transaction(&self) -> bool {
        if self.readonly() {
            return false;
        }
        self.transaction.set(self.db.begin());
        self.transaction_time.set(unix_seconds());
        true
    }
    fn owns_transaction(&self) -> bool {
        self.db.transaction_id() == Some(self.transaction.get())
    }
    /// Takes back what the last commit has taught, if that was at most 3 seconds ago.
    pub fn revert_recent_transaction(&self) -> bool {
        self.owns_transaction()
            && unix_seconds().saturating_sub(self.transaction_time.get()) <= 3
            && self.db.abort()
    }
    pub fn commit_pending_transaction(&self) -> bool {
        self.owns_transaction() && self.db.commit()
    }
    /// Appends words whose code begins with `input` to `out`; returns how many. Exact matches
    /// come first and are sorted. `resume` continues where an earlier call has stopped.
    pub fn lookup_words(
        &self,
        out: &mut Vec<DictEntry>,
        input: &str,
        predictive: bool,
        limit: usize,
        resume: Option<&mut Vec<u8>>,
    ) -> usize {
        let start = out.len();
        let now = Present::new(self.db.tick() + 1);
        let (mut count, mut exact) = (0, 0);
        let after = resume.as_ref().filter(|r| !r.is_empty()).map(|r| r.to_vec());
        let mut last: Vec<u8> = after.clone().unwrap_or_default();
        let mut any = false;
        self.db.scan(input, after.as_deref(), |code, text, v| {
            any = true;
            let is_exact = code.as_bytes().get(input.len()) == Some(&b' ');
            if !is_exact && !predictive {
                return false;
            }
            last = make_key(code, text).into_vec();
            if !self.db.visible(&now, &v) {
                return true;
            }
            let full = code.trim_end_matches(' ');
            let mut e = DictEntry {
                text: text.into(),
                custom_code: code.into(),
                commit_count: v.commits,
                weight: now.likelihood(&v).ln() + 1.0,
                quality_len: input.len() as f64,
                ..Default::default()
            };
            if full.len() > input.len() {
                e.comment = format_compact!("~{}", &full[input.len()..]);
                e.remaining_code_length = (full.len() - input.len()) as u32;
            }
            out.push(e);
            count += 1;
            if is_exact {
                exact += 1;
                true
            } else {
                limit == 0 || count < limit
            }
        });
        if exact > 0 {
            out[start..start + exact].sort_by(|a, b| b.weight.partial_cmp(&a.weight).unwrap_or(std::cmp::Ordering::Equal));
        }
        if let Some(r) = resume {
            *r = if any || after.is_some() { last } else { vec![0xff] };
        }
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("wr-userdb-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    fn entry(code: &str, text: &str) -> DictEntry {
        DictEntry { text: text.into(), custom_code: code.into(), ..Default::default() }
    }
    fn open(d: &Path) -> Rc<UserDb> {
        UserDb::open(d, "t", DbClass::User, false, &|m| panic!("{m}")).unwrap()
    }
    #[test]
    fn survives_reopening_and_compaction() {
        let d = temp("reopen");
        let mut seen: BTreeMap<Vec<u8>, Value> = BTreeMap::new();
        for round in 0..4 {
            let db = open(&d);
            let u = UserDictionary::new(db.clone(), None);
            assert_eq!(db.all().into_iter().collect::<BTreeMap<_, _>>(), seen, "round {round}");
            for i in 0..3000u32 {
                let e = entry(&format!("c{} x", i % 700), &format!("w{}", i % 1100 + round * 10));
                u.new_transaction();
                assert!(u.update_entry(&e, (i % 3) as i32));
                if i % 50 == 7 {
                    assert!(u.revert_recent_transaction());
                }
            }
            let tick = db.tick();
            seen = db.all().into_iter().collect();
            drop((u, db));
            assert_eq!(open(&d).tick(), tick);
        }
        assert!(generation(&d.join("t.userdb")) >= 2);
        // a second process must not open it at the same time
        let first = open(&d);
        assert!(UserDb::open(&d, "t", DbClass::User, false, &|_| {}).is_err());
        drop(first);
        std::fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn a_torn_log_loses_only_its_end() {
        let d = temp("torn");
        {
            let db = open(&d);
            for i in 0..10 {
                db.put("a ", &format!("w{i}"), Value { commits: 1, dee: 1.0, tick: i + 1 });
            }
        }
        let p = log_path(&d.join("t.userdb"), 1);
        let mut b = std::fs::read(&p).unwrap();
        let end = b.iter().rposition(|&x| x != 0).unwrap();
        b[end] ^= 0x55;
        std::fs::write(&p, &b).unwrap();
        let db = open(&d);
        assert_eq!((db.all().len(), db.tick()), (9, 9));
        db.put("a ", "again", Value { commits: 1, dee: 1.0, tick: 10 });
        drop(db);
        assert_eq!(open(&d).all().len(), 10);
        std::fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn lookup_like_librime() {
        let d = temp("lookup");
        let u = UserDictionary::new(open(&d), None);
        for (c, t, n) in [("ab", "x", 1), ("ab", "y", 5), ("abc", "z", 1), ("abd", "gone", 1), ("b", "q", 1)] {
            for _ in 0..n {
                assert!(u.update_entry(&entry(c, t), 1));
            }
        }
        u.update_entry(&entry("abd", "gone"), -1);
        let look = |p, limit, r: Option<&mut Vec<u8>>| {
            let mut v = Vec::new();
            let n = u.lookup_words(&mut v, "ab", p, limit, r);
            assert_eq!(n, v.len());
            v.iter().map(|e| format!("{}{}", e.text, e.comment)).collect::<Vec<_>>()
        };
        assert_eq!(look(false, 0, None), ["y", "x"]);
        assert_eq!(look(true, 0, None), ["y", "x", "z~c"]);
        let mut resume = Vec::new();
        assert_eq!(look(false, 0, Some(&mut resume)), ["y", "x"]);
        assert_eq!(look(true, 10, Some(&mut resume)), ["z~c"]);
        assert!(look(true, 10, Some(&mut resume)).is_empty());
        let _ = std::fs::remove_dir_all(&d); // the dictionary is still open
    }
}
