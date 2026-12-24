// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Who takes the exam: the engine with a certain set of files, a schema, settings and a user dictionary.
use rime_config::{Config, DataDirs, Item, Map};
use rime_core::env::Env;
use rime_core::session::Session;
use rime_levers::{Deployer, Traits, UserDictManager};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use word_choice::Habits;

/// What the user dictionary has in it at the beginning.
#[derive(Clone, Debug, PartialEq)]
pub enum Words {
    Kept,
    None,
    /// A `*.userdb.txt` that somebody else or an earlier day has left.
    Snapshot(PathBuf),
}

#[derive(Clone, Debug)]
pub struct Contestant {
    pub name: String,
    pub title: String,
    pub shared: PathBuf,
    pub user: PathBuf,
    pub schema: String,
    pub words: Words,
    /// Patches: file ("default", "luna_pinyin_simp", ...) → key → value.
    patches: Map,
    options: Vec<(String, bool)>,
    /// Belong into the user's folder as well, like a language model.
    pub files: Vec<PathBuf>,
}

impl Contestant {
    /// The dictionary belongs to a person, so what is in it must not be shown.
    pub fn private(&self) -> bool {
        self.words != Words::None
    }
}

/// The file is described in contestants.yaml. Paths are relative to the present folder; `~/` is the home folder.
/// Contestants whose files are not there are left out.
pub fn read(path: &Path) -> Result<Vec<Contestant>, String> {
    let c = Config::load(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let all = c.get_map("contestants").ok_or("no contestants")?;
    let one = |(name, item): (&str, &Item)| -> Result<Contestant, String> {
        let text = |key: &str| item.get(key).as_str().map(str::to_string);
        let need = |key: &str| text(key).ok_or(format!("contestant '{name}': no {key}"));
        Ok(Contestant {
            name: name.into(),
            title: text("title").unwrap_or_else(|| name.into()),
            shared: absolute(&need("shared")?)?,
            user: absolute(&need("user")?)?,
            schema: need("schema")?,
            words: match need("words")?.as_str() {
                "kept" => Words::Kept,
                "none" => Words::None,
                file => Words::Snapshot(absolute(file)?),
            },
            patches: item.get("patch").as_map().cloned().unwrap_or_default(),
            files: item.get("files").as_list().into_iter().flatten().filter_map(|f| f.as_str()).map(files).collect::<Result<Vec<_>, _>>()?.concat(),
            options: item.get("options").as_map().into_iter().flatten().map(|(k, v)| (k.into(), v.as_bool() == Some(true))).collect(),
        })
    };
    let there = all.iter().filter_map(|c| one(c).map_err(|e| eprintln!("[{}] left out: {e}", c.0)).ok());
    Ok(there.collect())
}

fn absolute(p: &str) -> Result<PathBuf, String> {
    let home = p.strip_prefix("~/").and_then(|rest| Some(PathBuf::from(std::env::var_os("HOME")?).join(rest)));
    let p = std::path::absolute(home.unwrap_or_else(|| p.into())).map_err(|e| format!("{p}: {e}"))?;
    if p.exists() { Ok(p) } else { Err(format!("{} does not exist", p.display())) }
}
/// A folder stands for all files in it.
fn files(p: &str) -> Result<Vec<PathBuf>, String> {
    let p = absolute(p)?;
    if !p.is_dir() {
        return Ok(vec![p]);
    }
    let all = std::fs::read_dir(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(all.flatten().map(|f| f.path()).filter(|f| f.is_file()).collect())
}

/// For large files that nobody writes to: a second name if possible, else a copy. What a contestant goes on writing is
/// always copied.
fn link(file: &Path, dir: &Path) -> std::io::Result<()> {
    let target = dir.join(file.file_name().unwrap_or_default());
    if target.exists() {
        std::fs::remove_file(&target)?;
    }
    if file.extension().is_some_and(|e| e == HABITS) {
        return std::fs::copy(file, &target).map(|_| ());
    }
    // the link itself would be linked, not what it points to
    let file = std::fs::canonicalize(file)?;
    std::fs::hard_link(&file, &target).or_else(|_| std::fs::copy(&file, &target).map(|_| ()))
}
fn copy_files(from: &Path, to: &Path, wanted: impl Fn(&str) -> bool) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for f in std::fs::read_dir(from)? {
        let f = f?;
        if f.file_type()?.is_file() && f.file_name().to_str().is_some_and(&wanted) {
            // a snapshot of the dictionary is never written to, only replaced
            if f.file_name().to_string_lossy().starts_with("words-") {
                link(&f.path(), to)?;
            } else {
                std::fs::copy(f.path(), to.join(f.file_name()))?;
            }
        }
    }
    Ok(())
}
/// Files with what the new way of choosing has learned beside the dictionary.
const HABITS: &str = "habits";
/// Settings of the user, but not where he synchronizes to.
fn is_setting(name: &str) -> bool {
    (name.ends_with(".yaml") && name != "installation.yaml") || name == "custom_phrase.txt"
}

/// A folder in which everything is compiled. Each run starts from a copy of it.
pub struct Base {
    pub contestant: Contestant,
    dirs: DataDirs,
}

/// Nothing that a contestant complains about is worth stopping for, but it should be seen.
fn report(name: &str, message: &str) {
    if !message.contains("custom_phrase") && !message.contains("error creating") {
        eprintln!("[{name}] {message}");
    }
}

impl Base {
    /// `dir` is made anew.
    pub fn build(c: &Contestant, dir: &Path) -> Result<Base, String> {
        let io = |e: std::io::Error| format!("{}: {e}", dir.display());
        if dir.exists() {
            std::fs::remove_dir_all(dir).map_err(io)?;
        }
        copy_files(&c.user, dir, is_setting).map_err(io)?;
        if c.user.join("texts").is_dir() {
            copy_files(&c.user.join("texts"), &dir.join("texts"), |_| true).map_err(io)?;
        }
        c.files.iter().try_for_each(|f| link(f, dir)).map_err(io)?;
        if c.words == Words::Kept {
            for d in std::fs::read_dir(&c.user).map_err(io)?.flatten() {
                let name = d.file_name();
                if name.to_string_lossy().ends_with(".userdb") {
                    copy_files(&d.path(), &dir.join(name), |f| f != "LOCK").map_err(io)?;
                }
            }
        }
        for (file, patch) in &c.patches {
            let path = dir.join(format!("{file}.custom.yaml"));
            let mut custom = Config::open(&path);
            let mut all = custom.get_map("patch").unwrap_or_default();
            for (k, v) in patch.as_map().into_iter().flatten() {
                all.set(k, v.clone());
            }
            custom.set_item("patch", all.into());
            if !custom.save_to(&path) {
                return Err(format!("cannot write {}", path.display()));
            }
        }
        let name = c.name.clone();
        let traits = Traits { shared_data_dir: c.shared.clone(), user_data_dir: dir.into(), ..Default::default() };
        let mut d = Deployer::new(traits).with_logger(move |m| report(&name, m));
        if !d.deploy_workspace() {
            return Err(format!("contestant '{}': deployment failed", c.name));
        }
        if let Words::Snapshot(file) = &c.words
            && !UserDictManager::new(&d).restore(file)
        {
            return Err(format!("contestant '{}': the snapshot cannot be read", c.name));
        }
        let base = Base { contestant: c.clone(), dirs: d.dirs.clone() };
        drop(base.session(&base.dirs)); // converts the dictionary
        Ok(base)
    }
    fn session(&self, dirs: &DataDirs) -> Session {
        let name = self.contestant.name.clone();
        let env = Env::new(dirs.clone(), move |m| report(&name, m));
        let s = Session::new(&env, Rc::new(|_, _| {}));
        s.select_schema(&self.contestant.schema);
        for (option, value) in &self.contestant.options {
            s.engine.set_option(option, *value);
        }
        s
    }
    /// The dictionary of the schema.
    pub fn table(&self) -> rime_dict::table::Table {
        let schema = rime_config::load_deployed(&self.dirs, &format!("{}.schema", self.contestant.schema)).unwrap_or_default();
        let name = schema.get_string("translator/dictionary").unwrap_or_default();
        let file = self.dirs.staging.join(format!("{name}.table.bin"));
        rime_dict::table::Table::open(&file).unwrap_or_else(|| panic!("{} cannot be read", file.display()))
    }
    /// A session of its own that begins with the same dictionary and learns into `dir`, and how long it took to open it
    /// (without the copying).
    pub fn start(&self, dir: &Path) -> Result<(Session, std::time::Duration), String> {
        self.start_with(dir, None)
    }
    /// The same after the user has given a text to learn from.
    pub fn start_with(&self, dir: &Path, text: Option<&str>) -> Result<(Session, std::time::Duration), String> {
        let io = |e: std::io::Error| format!("{}: {e}", dir.display());
        if dir.exists() {
            std::fs::remove_dir_all(dir).map_err(io)?;
        }
        copy_files(&self.dirs.user, dir, is_setting).map_err(io)?;
        self.contestant.files.iter().try_for_each(|f| link(f, dir)).map_err(io)?;
        for d in std::fs::read_dir(&self.dirs.user).map_err(io)?.flatten() {
            let name = d.file_name();
            if name.to_string_lossy().ends_with(".userdb") {
                // ours only: the files of librime were converted
                let ours = |f: &str| f.starts_with("words-") || f.starts_with("log-") || f == "syllables.bin";
                copy_files(&d.path(), &dir.join(name), ours).map_err(io)?;
            }
        }
        let mut dirs = DataDirs { user: dir.into(), ..self.dirs.clone() };
        if let Some(text) = text {
            std::fs::create_dir_all(dir.join("texts")).and_then(|_| std::fs::write(dir.join("texts/a.txt"), text)).map_err(io)?;
            // what is made of it belongs to this one alone
            dirs.staging = dir.join("build");
            std::fs::create_dir_all(&dirs.staging).map_err(io)?;
            for f in std::fs::read_dir(&self.dirs.staging).map_err(io)?.flatten() {
                // settings are written again in place, dictionaries are replaced
                let (from, to) = (f.path(), dirs.staging.join(f.file_name()));
                let small = from.extension().is_some_and(|e| e == "yaml");
                if small { std::fs::copy(from, to).map(|_| ()) } else { std::fs::hard_link(from, to) }.map_err(io)?;
            }
            let name = self.contestant.name.clone();
            // as it is after the first deployment
            let traits = Traits { shared_data_dir: dirs.shared.clone(), user_data_dir: dir.into(), ..Default::default() };
            if !Deployer::new(traits).with_logger(move |m| report(&name, m)).learn_texts() {
                return Err(format!("contestant '{}': the text cannot be learned", self.contestant.name));
            }
        }
        let begin = std::time::Instant::now();
        let session = self.session(&dirs);
        Ok((session, begin.elapsed()))
    }
    /// Takes what was learned in `dir`, after its session is gone, to `out`, ready to be installed: each dictionary as a
    /// snapshot and as a folder, and the habits.
    pub fn export(&self, dir: &Path, out: &Path) -> Result<(), String> {
        let io = |e: std::io::Error| format!("{}: {e}", out.display());
        // this opens the dictionaries, which folds their logs into them
        let names = back_up(dir, &self.contestant.name)?;
        for f in std::fs::read_dir(dir).map_err(io)?.flatten().map(|f| f.path()) {
            if f.extension().is_some_and(|e| e == HABITS) {
                tidy(&f).map_err(io)?;
            }
        }
        // a session makes the index for what is new, and deletes what is old
        drop(self.session(&DataDirs { user: dir.into(), ..self.dirs.clone() }));
        copy_files(&dir.join(BACKUP), out, |f| f.ends_with(SNAPSHOT)).map_err(io)?;
        copy_files(dir, out, |f| f.ends_with(&format!(".{HABITS}"))).map_err(io)?;
        for name in names {
            let folder = format!("{name}.userdb");
            let to = out.join(&folder);
            if to.exists() {
                std::fs::remove_dir_all(&to).map_err(io)?;
            }
            copy_files(&dir.join(&folder), &to, |f| f != "LOCK.rs").map_err(io)?;
        }
        Ok(())
    }
}

const SNAPSHOT: &str = ".userdb.txt";
/// Where snapshots go, below the folder of the dictionaries.
const BACKUP: &str = "backup";

/// Writes a snapshot of each dictionary in `dir`. Returns their names.
fn back_up(dir: &Path, who: &str) -> Result<Vec<String>, String> {
    let who = who.to_string();
    let traits = Traits { user_data_dir: dir.into(), shared_data_dir: dir.into(), ..Default::default() };
    let mut d = Deployer::new(traits).with_logger(move |m| report(&who, m));
    (d.sync_dir, d.user_id) = (dir.into(), BACKUP.into());
    let dictionaries = UserDictManager::new(&d);
    let names = dictionaries.list();
    match names.iter().find(|n| !dictionaries.backup(n)) {
        Some(n) => Err(format!("the dictionary '{n}' cannot be written")),
        None => Ok(names),
    }
}

/// Lets the engine write a habits file anew by its own rule: each weight once, and only the strongest ones if there are
/// too many. It does that when it finds half a record at the end, as after a crash, and has something to add.
fn tidy(file: &Path) -> std::io::Result<()> {
    std::fs::File::options().append(true).open(file)?.write_all(&[0])?;
    let mut habits = Habits::open(file);
    // a word that does not exist, and never mind
    habits.reject(0);
    habits.undo();
    habits.save()
}

/// Looks at what is to be installed: does the folder of each dictionary hold the same as its snapshot? Works with a
/// copy in `temp`, because opening a dictionary writes to its folder.
pub fn check(dir: &Path, temp: &Path) -> Result<Vec<String>, String> {
    let io = |e: std::io::Error| format!("{}: {e}", dir.display());
    let mut found = Vec::new();
    for f in std::fs::read_dir(dir).map_err(io)?.flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        if f.path().is_dir() && name.ends_with(".userdb") {
            copy_files(&f.path(), &temp.join(name), |_| true).map_err(io)?;
        } else if name.ends_with(&format!(".{HABITS}")) {
            found.push(format!("{name}: {} weights", Habits::open(&f.path()).len()));
        }
    }
    for name in back_up(temp, "check")? {
        let file = format!("{name}{SNAPSHOT}");
        let records = |file: PathBuf| {
            let s = rime_userdb_io::read_text(&file).map_err(|e| format!("{}: {e}", file.display()))?;
            Ok::<_, String>((s.tick(), s.entries.iter().map(|(k, v)| (k.to_vec(), v)).collect::<Vec<_>>()))
        };
        let (folder, snapshot) = (records(temp.join(BACKUP).join(&file))?, records(dir.join(&file))?);
        if folder != snapshot {
            return Err(format!("{name}: {} records in the folder and {} in the snapshot, not the same", folder.1.len(), snapshot.1.len()));
        }
        let chosen = snapshot.1.iter().filter(|(_, v)| v.commits > 0).count();
        found.push(format!("{name}: {} records, {chosen} of them chosen, tick {}; the folder and the snapshot hold the same", snapshot.1.len(), snapshot.0));
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use word_choice::Place;

    /// The engine does not promise this, so it has to be noticed if it changes.
    #[test]
    fn habits_are_written_anew_by_the_engine() {
        let file = std::env::temp_dir().join(format!("typing-exam-{}.{HABITS}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let place = Place::after("在");
        let mut habits = Habits::open(&file);
        for i in 0..200 {
            habits.learn(place, &[(11, -1.0), (12, -2.0)], i % 2, 2);
            habits.save().unwrap();
        }
        let expected = [11, 12].map(|w| habits.bias(place, w));
        drop(habits);
        let size = || std::fs::metadata(&file).unwrap().len() as usize;
        let before = size();
        tidy(&file).unwrap();
        let habits = Habits::open(&file);
        for (w, e) in [11, 12].into_iter().zip(expected) {
            // it counts as one more choice, after which every weight is a little weaker
            let one_later = e * 0.5f32.powf(1.0 / habits.rates.half_life);
            let read = habits.bias(place, w);
            assert!((read - one_later).abs() < 1e-4, "{w}: {e}, one choice later {one_later}, but {read}");
        }
        // each weight once: 8 bytes at the beginning, 16 for each
        assert_eq!(size(), 8 + 16 * habits.len());
        assert!(size() < before / 10, "{before}");
        std::fs::remove_file(&file).unwrap();
    }
}
