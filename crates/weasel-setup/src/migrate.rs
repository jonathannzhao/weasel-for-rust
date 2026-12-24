// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Takes over what the user has in the official Weasel: his settings, his schemas and the words
//! it has learnt from him. The official folder is only read.
//!
//! The first time everything is prepared next to our user folder and then appears there at
//! once, by renaming. A failure or a power cut before that leaves a workshop behind, which the
//! next attempt clears away. In a folder that is in use already, files that are missing are
//! added, and dictionaries are merged by the rule the engine uses between devices: the larger
//! count wins and nothing gets lost. Doing that twice changes nothing.
use crate::schema_list;
use rime_config::{Config, DistributionInfo};
use rime_dict::user::{DbClass, UserDb};
use rime_levers::{Deployer, Logger, Traits, UserDictManager};
use rime_userdb_io::{Error, Snapshot, Value, read_leveldb_with_report, write_text};
use std::any::Any;
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

type Result<T = ()> = std::result::Result<T, String>;

/// Where the official version keeps things, according to the registry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Official {
    pub user_dir: PathBuf,
    /// Its program folder. Without one there is no server that could be running.
    pub program: Option<PathBuf>,
}

/// Numbers of records only: the words are nobody's business.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dictionary {
    pub name: String,
    /// In the official folder.
    pub theirs: usize,
    /// In ours, before and after.
    pub before: usize,
    pub after: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub files: usize,
    pub bytes: u64,
    pub dictionaries: Vec<Dictionary>,
    /// Files that both have, with different contents. Ours stay as they are.
    pub kept: Vec<PathBuf>,
    /// Dictionaries that cannot be read, or not completely.
    pub damaged: Vec<String>,
    /// The official server could not be ended, which has the latest words to itself.
    pub recent_may_be_missing: bool,
}
impl Report {
    pub fn is_complete(&self) -> bool {
        self.damaged.is_empty() && !self.recent_may_be_missing
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// There is no official user folder, or it is empty.
    NothingThere,
    /// Ours has data already, and nobody has asked to do it again.
    HasData,
    Done(Report),
    /// Says why. Our folder is as it was before.
    Failed(String),
}

/// The official server, asked to end.
pub struct Pause {
    pub ended: bool,
    /// Starts it again when dropped.
    pub resume: Box<dyn Any>,
}

pub struct Job<'a> {
    pub official: &'a Official,
    pub target: &'a Path,
    /// Also into a folder that has data already.
    pub again: bool,
    pub info: DistributionInfo,
    /// A schema that only we have, if it is installed. In settings that are copied it comes first.
    pub own_schema: Option<&'a str>,
    /// Ends the official server, whose program folder this is; `None` when it is not running.
    pub pause: &'a dyn Fn(Option<&Path>) -> Option<Pause>,
    pub log: Logger,
}

const DATABASE: &str = ".userdb";
const INSTALLATION: &str = "installation.yaml";
/// His changes to the settings of the program.
const CUSTOM: &str = "default.custom.yaml";
/// A program that looks into a folder keeps it from being renamed, but not for long.
const PATIENCE: Duration = Duration::from_secs(5);

fn at(path: &Path) -> impl Fn(std::io::Error) -> String {
    let path = path.display().to_string();
    move |e| format!("{path}: {e}")
}
fn lower(name: &std::ffi::OsStr) -> String {
    name.to_string_lossy().to_lowercase()
}
fn is_database(path: &Path) -> bool {
    path.file_name().is_some_and(|n| lower(n).ends_with(DATABASE))
}
/// Below or the same, whatever the letter case and the direction of the slashes.
fn is_within(path: &Path, folder: &Path) -> bool {
    let plain = |p: &Path| {
        let p = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
        PathBuf::from(p.to_string_lossy().replace('/', "\\").to_lowercase())
    };
    plain(path).starts_with(plain(folder))
}
fn has_files(folder: &Path) -> bool {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries.into_iter().any(|e| e.file_type().is_ok_and(|t| !t.is_dir()) || has_files(&e.path()))
}
/// Removes a folder in which there are only folders.
fn remove_empty(folder: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        remove_empty(&entry?.path())?;
    }
    std::fs::remove_dir(folder)
}
fn rename(from: &Path, to: &Path) -> Result {
    let deadline = Instant::now() + PATIENCE;
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == ErrorKind::NotFound || Instant::now() > deadline => return Err(at(to)(e)),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}
fn remove_tree(folder: &Path) -> Result {
    if !folder.exists() {
        return Ok(());
    }
    std::fs::remove_dir_all(folder).map_err(at(folder))
}

/// Everything is prepared here, on the same volume as the user folder.
pub fn workshop(target: &Path) -> Result<PathBuf> {
    let name = target.file_name().ok_or_else(|| format!("{}: not a folder of its own", target.display()))?;
    let mut name = name.to_owned();
    name.push(".migrating");
    Ok(target.with_file_name(name))
}

/// What an interrupted attempt has left. A dictionary of ours is in there and not in its place
/// if that attempt was putting it back, or if somebody has removed our folder since. Either way
/// the copy is the last one there is, so it goes to its place now.
fn clear_up(work: &Path, target: &Path, log: &Logger) -> Result {
    if !work.exists() {
        return Ok(());
    }
    log(&format!("an earlier attempt was interrupted: clearing up {}", work.display()));
    for saved in std::fs::read_dir(work.join("undo")).into_iter().flatten().flatten() {
        let place = target.join(saved.file_name());
        if !place.exists() {
            log(&format!("putting back {}", place.display()));
            std::fs::create_dir_all(target).map_err(at(target))?;
            rename(&saved.path(), &place)?;
        }
    }
    dismantle(work)
}
/// Removes the workshop. The safety copies lose their name first: should this be interrupted,
/// half of one must not look like a dictionary to put back.
fn dismantle(work: &Path) -> Result {
    let (undo, over) = (work.join("undo"), work.join("over"));
    if undo.exists() {
        remove_tree(&over)?;
        rename(&undo, &over)?;
    }
    remove_tree(work)
}

/// Neither built files, which are made anew, nor logs and locks.
fn stays_behind(relative: &Path, is_dir: bool) -> bool {
    let name = relative.file_name().map(lower).unwrap_or_default();
    let top = relative.components().count() == 1;
    if is_dir {
        return top && ["build", "log", "logs"].contains(&name.as_str());
    }
    if relative.parent().is_some_and(is_database) {
        // LevelDB: LOG is a log, but 000003.log are the latest records
        return ["lock", "lock.rs", "log", "log.old"].contains(&name.as_str());
    }
    name == "lock" || name.ends_with(".lock") || name.ends_with(".log")
}

struct Copy<'a> {
    log: &'a Logger,
    report: &'a mut Report,
    /// Files that are in this folder already are not copied.
    present: Option<&'a Path>,
    own_schema: Option<&'a str>,
    /// Folders being copied, by their real names: a link may lead back into one of them.
    open: Vec<PathBuf>,
}

impl Copy<'_> {
    fn folder(&mut self, from: &Path, to: &Path, relative: &Path) -> Result {
        let real = from.canonicalize().map_err(at(from))?;
        if self.open.contains(&real) {
            (self.log)(&format!("{} leads back to {}: left out", from.display(), real.display()));
            return Ok(());
        }
        self.open.push(real);
        std::fs::create_dir_all(to).map_err(at(to))?;
        for entry in std::fs::read_dir(from).map_err(at(from))? {
            let entry = entry.map_err(at(from))?;
            let (path, relative) = (entry.path(), relative.join(entry.file_name()));
            // follows links, so that ours does not depend on anything outside
            let Ok(meta) = std::fs::metadata(&path) else {
                (self.log)(&format!("{} leads nowhere: left out", path.display()));
                continue;
            };
            let to = to.join(entry.file_name());
            if stays_behind(&relative, meta.is_dir()) {
                continue;
            }
            if !meta.is_dir() {
                if relative != Path::new(INSTALLATION) {
                    self.file(&path, &to, &relative)?;
                }
            } else if !is_database(&path) {
                self.folder(&path, &to, &relative)?;
            } else {
                // also one that we have: its original may be out of reach
                let new = !self.present.is_some_and(|p| has_files(&p.join(&relative)));
                self.database(&path, &to, new)?;
            }
        }
        self.open.pop();
        // nothing new in there
        if self.present.is_some() && !relative.as_os_str().is_empty() {
            let _ = std::fs::remove_dir(to);
        }
        Ok(())
    }

    fn file(&mut self, from: &Path, to: &Path, relative: &Path) -> Result {
        if let Some(ours) = self.present.map(|p| p.join(relative)).filter(|p| p.exists()) {
            let same = matches!((std::fs::read(&ours), std::fs::read(from)), (Ok(a), Ok(b)) if a == b);
            // what we have added to the copy ourselves is no difference worth telling
            let added = |schema| relative == Path::new(CUSTOM) && schema_list::is_with_first(&ours, from, Some("patch"), schema);
            let same = same || self.own_schema.is_some_and(added);
            if !same && relative != Path::new("user.yaml") {
                self.report.kept.push(relative.to_path_buf());
            }
            return Ok(());
        }
        self.report.bytes += copy_file(from, to).map_err(at(from))?;
        self.report.files += 1;
        Ok(())
    }

    /// The files of one dictionary. While its server runs, LevelDB replaces some of them and
    /// lets nobody read the latest.
    fn database(&mut self, from: &Path, to: &Path, new: bool) -> Result {
        let mut attempts = 0;
        loop {
            attempts += 1;
            remove_tree(to)?;
            match self.database_once(from, to, new) {
                Err(e) if e.kind() == ErrorKind::NotFound && attempts < 5 => continue,
                done => return done.map_err(at(from)),
            }
        }
    }
    fn database_once(&mut self, from: &Path, to: &Path, new: bool) -> std::io::Result<()> {
        const SHARING_VIOLATION: i32 = 32;
        std::fs::create_dir_all(to)?;
        let (mut files, mut bytes) = (0, 0);
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            let relative = Path::new(DATABASE).join(entry.file_name());
            if stays_behind(&relative, false) || entry.metadata()?.is_dir() {
                continue;
            }
            match copy_file(&entry.path(), &to.join(entry.file_name())) {
                Ok(n) => (files, bytes) = (files + 1, bytes + n),
                Err(e) if e.raw_os_error() == Some(SHARING_VIOLATION) => {
                    (self.log)(&format!("{} is in use: left out", entry.path().display()));
                    self.report.recent_may_be_missing = true;
                    let _ = std::fs::remove_file(to.join(entry.file_name()));
                }
                Err(e) => return Err(e),
            }
        }
        if new {
            self.report.files += files;
            self.report.bytes += bytes;
        }
        Ok(())
    }
}

/// Keeps the time, which tells whether something has to be built anew, but no write protection.
fn copy_file(from: &Path, to: &Path) -> std::io::Result<u64> {
    std::fs::copy(from, to)?;
    let copied = std::fs::metadata(to)?;
    let mut rights = copied.permissions();
    if rights.readonly() {
        #[allow(clippy::permissions_set_readonly_false)] // Windows has only this one
        rights.set_readonly(false);
        std::fs::set_permissions(to, rights)?;
    }
    Ok(copied.len())
}

/// Windows may write a renamed folder down before the contents of its files. After this a power
/// cut finds both.
fn flush(folder: &Path) -> Result {
    fn list(folder: &Path, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
        for entry in std::fs::read_dir(folder)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() { list(&entry.path(), files)? } else { files.push(entry.path()) }
        }
        Ok(())
    }
    let mut files = Vec::new();
    list(folder, &mut files).map_err(at(folder))?;
    let each = files.len().div_ceil(8).max(1);
    std::thread::scope(|s| {
        let threads: Vec<_> = files
            .chunks(each)
            .map(|files| {
                s.spawn(|| {
                    files.iter().try_for_each(|f| {
                        std::fs::File::options().write(true).open(f).and_then(|f| f.sync_all()).map_err(at(f))
                    })
                })
            })
            .collect();
        threads.into_iter().try_for_each(|t| t.join().unwrap_or_else(|_| Err("cannot flush files".into())))
    })
}

/// Names of the dictionaries in a user folder.
fn databases(folder: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten().filter(|e| e.path().is_dir());
    let names = entries.filter_map(|e| Some(e.file_name().to_str()?.strip_suffix(DATABASE)?.to_string()));
    let mut names: Vec<String> = names.collect();
    names.sort();
    names
}
fn folder_of(user: &Path, name: &str) -> PathBuf {
    user.join(format!("{name}{DATABASE}"))
}

/// What our engine can store: a code, a tab and a word. Nobody can look up anything else.
fn records(s: &Snapshot) -> impl Iterator<Item = (&[u8], Value)> {
    s.entries.iter().filter(|(k, _)| k.contains(&b'\t') && std::str::from_utf8(k).is_ok())
}
/// What snapshots carry from one device to another, under the keys they give it: codes end
/// with a space, which an old version of librime forgot.
fn portable(s: &Snapshot) -> BTreeMap<Vec<u8>, Value> {
    let mut all = BTreeMap::new();
    for (key, value) in records(s) {
        let mut parts = key.split(|&b| b == b'\t');
        if let (Some(code), Some(word), None) = (parts.next(), parts.next(), parts.next())
            && !code.is_empty()
            && !word.is_empty()
        {
            let space: &[u8] = if code.ends_with(b" ") { b"" } else { b" " };
            all.insert([code, space, b"\t", word].concat(), value);
        }
    }
    all
}

/// The settings of the installation without its identity: with the same one both programs would
/// write the same snapshots when synchronizing.
fn write_installation(source: &Path, to: &Path) -> Result {
    const IDENTITY: [&str; 7] = [
        "installation_id",
        "install_time",
        "update_time",
        "distribution_name",
        "distribution_code_name",
        "distribution_version",
        "rime_version",
    ];
    // librime starts anew, too, when it cannot read this file
    let Ok(old) = Config::load(&source.join(INSTALLATION)) else { return Ok(()) };
    let mut new = Config::new();
    for (key, value) in old.get_map("").iter().flatten() {
        // librime notes the default folder as well, and that is inside the official one
        let default_folder =
            || key == "sync_dir" && old.get_string(key).is_some_and(|dir| is_within(Path::new(&dir), source));
        if !IDENTITY.contains(&key) && !default_folder() {
            new.set_item(key, value.clone());
        }
    }
    if new.get_map("").is_none_or(|m| m.iter().next().is_none()) || new.save_to(to) {
        Ok(())
    } else {
        Err(format!("cannot write {}", to.display()))
    }
}

impl Job<'_> {
    pub fn run(&self) -> Outcome {
        self.say(format!("official user folder {}, ours {}", self.official.user_dir.display(), self.target.display()));
        let outcome = self.attempt().unwrap_or_else(Outcome::Failed);
        match &outcome {
            Outcome::NothingThere => self.say("there is nothing to take over"),
            Outcome::HasData => self.say("skipped: our user folder has data already (/migrate merges)"),
            Outcome::Failed(e) => self.say(format!("FAILED, our user folder is as before: {e}")),
            Outcome::Done(r) => {
                for d in &r.dictionaries {
                    let Dictionary { name, theirs, before, after } = d;
                    self.say(format!("dictionary '{name}': {theirs} records in the official folder; ours had {before}, has {after}"));
                }
                for f in &r.kept {
                    self.say(format!("{} is different in both: kept ours", f.display()));
                }
                if r.recent_may_be_missing {
                    self.say("the official server did not let go of its files: the latest records may be missing");
                }
                let complete = if r.is_complete() { "complete" } else { "INCOMPLETE" };
                self.say(format!("{} files with {} bytes taken over, {complete}", r.files, r.bytes));
            }
        }
        outcome
    }

    fn say(&self, line: impl AsRef<str>) {
        (self.log)(line.as_ref());
    }

    fn attempt(&self) -> Result<Outcome> {
        let (source, target) = (&self.official.user_dir, self.target);
        let work = workshop(target)?;
        clear_up(&work, target, &self.log)?;
        if !has_files(source) {
            return Ok(Outcome::NothingThere);
        }
        let first = !has_files(target);
        if !first && !self.again {
            return Ok(Outcome::HasData);
        }
        if is_within(target, source) || is_within(source, target) {
            return Err(format!("{} and {} are not apart", source.display(), target.display()));
        }
        std::fs::create_dir_all(&work).map_err(at(&work))?;
        let done = if first { self.first_time(source, target, &work) } else { self.add_to(source, target, &work) };
        // a dictionary that could not be put back is in there; the next attempt tries again
        let needed = done.is_err() && has_files(&work.join("undo"));
        if !needed && let Err(e) = dismantle(&work) {
            self.say(format!("could not clear up: {e}"));
        }
        done.map(Outcome::Done)
    }

    /// Copies the files and reads the dictionaries. Only as long as this takes is the official
    /// server away.
    fn fetch(&self, source: &Path, to: &Path, ours: Option<&Path>, report: &mut Report) -> Result<Vec<(String, Snapshot)>> {
        let begin = Instant::now();
        let pause = (self.pause)(self.official.program.as_deref());
        match &pause {
            None => self.say("the official server is not running"),
            Some(p) if p.ended => self.say(format!("the official server ended within {} ms", begin.elapsed().as_millis())),
            Some(_) => {
                self.say("the official server does not end");
                report.recent_may_be_missing = true;
            }
        }
        Copy { log: &self.log, report, present: ours, own_schema: self.own_schema, open: Vec::new() }.folder(source, to, Path::new(""))?;
        let mut found = Vec::new();
        for name in databases(source) {
            // while the server is at work, what we have copied is all there is
            let original = folder_of(source, &name);
            let copied = folder_of(to, &name);
            let quiet = pause.as_ref().is_none_or(|p| p.ended);
            let read = match read_leveldb_with_report(&original) {
                Err(Error::Io(_)) if !quiet && copied.exists() => read_leveldb_with_report(&copied),
                read => read,
            };
            match read {
                Ok((snapshot, r)) => {
                    if r.damaged > 0 {
                        self.say(format!("dictionary '{name}': {} damaged parts skipped", r.damaged));
                        report.damaged.push(name.clone());
                    }
                    let useless = snapshot.entries.len() - records(&snapshot).count();
                    if useless > 0 {
                        self.say(format!("dictionary '{name}': {useless} records without a readable code left out"));
                    }
                    found.push((name, snapshot));
                }
                // an empty folder is no dictionary, and no loss
                Err(_) if !has_files(&copied) && !has_files(&original) => {}
                Err(e) => {
                    self.say(format!("dictionary '{name}' cannot be read: {e}"));
                    report.damaged.push(name);
                    remove_tree(&copied)?;
                }
            }
        }
        if pause.is_some() {
            drop(pause);
            self.say(format!("the official server is started again after {} ms", begin.elapsed().as_millis()));
        }
        Ok(found)
    }

    fn first_time(&self, source: &Path, target: &Path, work: &Path) -> Result<Report> {
        let mut report = Report::default();
        let user = work.join("user");
        let theirs = self.fetch(source, &user, None, &mut report)?;
        write_installation(source, &user.join(INSTALLATION))?;
        self.begin_with_ours(&user)?;
        for (name, snapshot) in &theirs {
            report.dictionaries.push(self.convert(&user, name, snapshot)?);
        }
        flush(&user)?;
        if target.exists() {
            remove_empty(target).map_err(at(target))?;
        }
        rename(&user, target)?;
        self.deployer(target); // gives it an identity of its own
        Ok(report)
    }

    /// Settings that have just been copied know nothing of the schema that only we have. It gets
    /// the first place in his list, and typing begins with it. All others stay in the list. What
    /// is in our folder already is never changed: it says what he wants.
    fn begin_with_ours(&self, copied: &Path) -> Result {
        let Some(schema) = self.own_schema else { return Ok(()) };
        // the second one is there only if he has a list of the program of his own
        for (name, below) in [(CUSTOM, Some("patch")), ("default.yaml", None)] {
            let file = copied.join(name);
            if file.is_file() && schema_list::put_first(&file, below, schema)? {
                self.say(format!("{name}: '{schema}' is the first schema in the list now"));
            }
        }
        let (file, key) = (copied.join("user.yaml"), "var/previously_selected_schema");
        let mut state = Config::open(&file);
        if let Some(old) = state.get_string(key).filter(|old| old != schema) {
            state.set_string(key, schema);
            if !state.save_to(&file) {
                return Err(format!("{} cannot be written", file.display()));
            }
            self.say(format!("typing begins with '{schema}' instead of '{old}'"));
        }
        Ok(())
    }

    /// Opening a dictionary of librime converts it. Every record has to be there afterwards.
    fn convert(&self, user: &Path, name: &str, theirs: &Snapshot) -> Result<Dictionary> {
        let ours = self.open(user, name)?.all();
        let stored = |v: Value| (v.commits, v.dee.to_bits(), v.tick.min(u32::MAX as u64));
        let same = ours.iter().map(|(k, v)| (k.as_slice(), stored(*v))).eq(records(theirs).map(|(k, v)| (k, stored(v))));
        let d = Dictionary { name: name.into(), theirs: records(theirs).count(), before: 0, after: ours.len() };
        if same { Ok(d) } else { Err(format!("dictionary '{name}': {} records became {}", d.theirs, d.after)) }
    }

    fn open(&self, user: &Path, name: &str) -> Result<std::rc::Rc<UserDb>> {
        // the setting the engine will use, or it would have to write the file once more
        let dirs = rime_config::DataDirs { user: user.into(), staging: user.join("build"), ..Default::default() };
        let default = rime_config::load_deployed(&dirs, "default").unwrap_or_default();
        let discard_aged = default.get_bool("user_dict/discard_aged").unwrap_or(false);
        let db = UserDb::open(user, name, DbClass::User, discard_aged, &|m| self.say(m));
        db.map_err(|e| format!("dictionary '{name}': {e}"))
    }

    /// The part of the engine that knows whose folder this is. Makes `installation.yaml` if
    /// there is none.
    fn deployer(&self, user: &Path) -> Deployer {
        let traits = Traits { user_data_dir: user.into(), distribution: self.info.clone(), ..Default::default() };
        let log = self.log.clone();
        let mut deployer = Deployer::new(traits).with_logger(move |line| log(line));
        deployer.installation_update();
        deployer
    }

    fn add_to(&self, source: &Path, target: &Path, work: &Path) -> Result<Report> {
        let mut report = Report::default();
        let new = work.join("new");
        let theirs = self.fetch(source, &new, Some(target), &mut report)?;
        let mut undo = Undo { target, saved: work.join("undo"), merged: Vec::new(), added: Vec::new() };
        match self.add(&theirs, &new, target, work, &mut undo, &mut report) {
            Ok(()) => Ok(report),
            Err(e) => Err(match undo.take_back() {
                Ok(()) => e,
                Err(more) => format!("{e}\nnot taken back: {more}"),
            }),
        }
    }

    fn add(
        &self,
        theirs: &[(String, Snapshot)],
        new: &Path,
        target: &Path,
        work: &Path,
        undo: &mut Undo,
        report: &mut Report,
    ) -> Result {
        let installation = target.join(INSTALLATION);
        if !installation.exists() {
            undo.added.push(installation);
        }
        let deployer = self.deployer(target);
        let manager = UserDictManager::new(&deployer);
        for (name, snapshot) in theirs {
            let place = folder_of(target, name);
            if !has_files(&place) {
                report.dictionaries.push(self.convert(new, name, snapshot)?);
                continue; // moved below, with the other new files
            }
            // fails when somebody uses it; then there is nothing to take back either
            let before = self.open(target, name)?.all();
            undo.save(&place)?;
            // the same way as a snapshot of another device
            let mut meta: BTreeMap<String, String> = snapshot.meta.iter().cloned().collect();
            meta.insert("/db_name".into(), name.clone());
            meta.insert("/db_type".into(), "userdb".into());
            let meta: Vec<_> = meta.into_iter().collect();
            let file = work.join(format!("{name}.userdb.txt"));
            write_text(&file, &meta, records(snapshot)).map_err(at(&file))?;
            if !manager.restore(&file) {
                return Err(format!("dictionary '{name}' could not be merged"));
            }
            let after = self.open(target, name)?.all();
            check_merged(name, &before, snapshot, &after)?;
            remove_tree(&folder_of(new, name))?;
            let theirs = portable(snapshot).len();
            report.dictionaries.push(Dictionary { name: name.clone(), theirs, before: before.len(), after: after.len() });
        }
        // only what our folder does not have yet is in there
        self.begin_with_ours(new)?;
        flush(new)?;
        undo.move_in(new, target)
    }
}

/// Every word of both is there, and none is known less well than before.
fn check_merged(name: &str, before: &[(Vec<u8>, Value)], theirs: &Snapshot, after: &[(Vec<u8>, Value)]) -> Result {
    let theirs = portable(theirs);
    let mut least: BTreeMap<&[u8], u32> = before.iter().map(|(k, v)| (k.as_slice(), v.commits.unsigned_abs())).collect();
    for (key, value) in &theirs {
        let commits = least.entry(key).or_default();
        *commits = value.commits.unsigned_abs().max(*commits);
    }
    let same = after.iter().map(|(k, v)| (k.as_slice(), v.commits.unsigned_abs())).eq(least.iter().map(|(k, n)| (*k, *n)));
    if same {
        return Ok(());
    }
    Err(format!("dictionary '{name}': {} records expected after merging, {} found", least.len(), after.len()))
}

/// How a folder that is in use gets back to what it was.
struct Undo<'a> {
    target: &'a Path,
    /// Copies of the dictionaries that are being changed.
    saved: PathBuf,
    merged: Vec<PathBuf>,
    /// Files and folders that were not there before.
    added: Vec<PathBuf>,
}
impl Undo<'_> {
    fn save(&mut self, place: &Path) -> Result {
        let name = place.file_name().ok_or("no name")?;
        // it gets its place in `saved` when it is complete
        let copy = self.saved.with_file_name("saving").join(name);
        std::fs::create_dir_all(&copy).map_err(at(&copy))?;
        std::fs::create_dir_all(&self.saved).map_err(at(&self.saved))?;
        for entry in std::fs::read_dir(place).map_err(at(place))? {
            let entry = entry.map_err(at(place))?;
            let to = copy.join(entry.file_name());
            // there is nothing in the lock file, and it may be locked
            let copied = if entry.file_name() == "LOCK.rs" { std::fs::write(&to, "") } else { copy_file(&entry.path(), &to).map(|_| ()) };
            copied.map_err(at(&entry.path()))?;
        }
        flush(&copy)?;
        rename(&copy, &self.saved.join(name))?;
        self.merged.push(place.to_path_buf());
        Ok(())
    }

    /// Moves everything in `from` to where nothing is yet.
    fn move_in(&mut self, from: &Path, to: &Path) -> Result {
        for entry in std::fs::read_dir(from).map_err(at(from))? {
            let entry = entry.map_err(at(from))?;
            let (path, place) = (entry.path(), to.join(entry.file_name()));
            if place.is_dir() && !is_database(&place) {
                self.move_in(&path, &place)?;
            } else {
                if place.is_dir() {
                    remove_empty(&place).map_err(at(&place))?;
                }
                rename(&path, &place)?;
                self.added.push(place);
            }
        }
        Ok(())
    }

    fn take_back(self) -> Result {
        let mut failures = Vec::new();
        for path in self.added.iter().rev().filter(|p| p.exists()) {
            let removed = if path.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
            failures.extend(removed.map_err(at(path)).err());
        }
        // First the changed one goes, then the copy takes its name. In between only the copy is
        // there, and `clear_up` knows it.
        let broken = self.saved.with_file_name("broken");
        failures.extend(std::fs::create_dir_all(&broken).map_err(at(&broken)).err());
        for place in &self.merged {
            let Some(name) = place.file_name() else { continue };
            let back = rename(place, &broken.join(name)).and_then(|()| rename(&self.saved.join(name), place));
            failures.extend(back.err());
        }
        if failures.is_empty() { Ok(()) } else { Err(format!("{}: {}", self.target.display(), failures.join("; "))) }
    }
}
